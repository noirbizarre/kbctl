//! One existing keyboard's input stream; never direct LED writes or a newly created virtual device.
use super::{
    super::{indicators::LinuxOpener, input::LinuxSource, ownership::OwnerGuard},
    access::Writer,
    feedback::{Set, SystemFiles},
};
use crate::{
    application::{
        Application, Operation,
        control::{
            Context, Controller, Environment, Error, Kind, Request, Result, Scope, Submission,
            Verification,
        },
        devices::Catalog,
    },
    input::classification::{self, Admission, CollectionScope},
    model::{input::*, observation::HostLock, time::SystemClock},
    registry,
};
use std::{collections::BTreeSet, io, os::fd::AsRawFd, path::Path, sync::Arc};

nix::ioctl_read_buf!(key_bits, b'E', 0x20 + 1, nix::libc::c_ulong);
nix::ioctl_read_buf!(held_bits, b'E', 0x18, nix::libc::c_ulong);
nix::ioctl_read_buf!(event_types, b'E', 0x20, nix::libc::c_ulong);
pub(super) fn key_code(lock: HostLock) -> u16 {
    match lock {
        HostLock::Caps => 58,
        HostLock::Num => 69,
        HostLock::Scroll => 70,
    }
}

pub(super) fn open(
    request: &Request,
    env: &Environment,
    owner: Arc<OwnerGuard>,
) -> Result<Box<dyn Controller>> {
    let mut application = Application::new(
        LinuxSource::new(),
        None::<LinuxOpener>,
        registry::builtin::registry().map_err(discovery_error)?,
        Arc::new(SystemClock),
    )
    .map_err(discovery_error)?;
    application
        .initialize(&Operation::AllDevices)
        .map_err(discovery_error)?;
    let catalog = Catalog::new(
        &application
            .runtime
            .reader()
            .snapshot()
            .map_err(discovery_error)?,
    );
    let Prepared {
        endpoint,
        feedback,
        scope,
        seat_paths,
    } = prepare(
        request,
        env,
        &catalog,
        SystemFiles,
        Path::new("/sys/class/leds"),
        seats,
    )?;
    let writer = Writer::open(endpoint, owner)?;
    let mut io = Native {
        writer,
        seat_paths,
        physical_seat: scope.seat.clone().expect("prepared seat"),
        logical_seat: scope.logical_seat.clone().expect("prepared logical seat"),
    };
    if !io.native_bit(event_types, 1)? {
        return Err(Error::new(
            Kind::Unsupported,
            "confirm EV_KEY support",
            &scope.authority,
            "opened device no longer supports keyboard events",
        ));
    }
    if !io.bitmap(key_bits, request.lock)? {
        return Err(Error::new(
            Kind::Unsupported,
            "confirm current lock-key support",
            scope.authority.clone(),
            "opened input device does not advertise the target key",
        ));
    }
    io.validate()?;
    Ok(Box::new(Keyboard {
        io,
        feedback,
        lock: request.lock,
        scope,
    }))
}
struct Prepared<F: super::feedback::Files> {
    endpoint: InputEndpoint,
    feedback: Set<F>,
    scope: Scope,
    seat_paths: Vec<std::path::PathBuf>,
}
fn prepare<F: super::feedback::Files>(
    request: &Request,
    env: &Environment,
    catalog: &Catalog,
    files: F,
    root: &Path,
    seat_lookup: impl Fn(&Path) -> Result<(String, String)>,
) -> Result<Prepared<F>> {
    let selected = request
        .device
        .as_ref()
        .map(|q| catalog.resolve(Path::new(q), false))
        .transpose()
        .map_err(target_error)?;
    let by_endpoint = request
        .endpoint
        .as_ref()
        .map(|q| catalog.resolve(q, true))
        .transpose()
        .map_err(target_error)?;
    if by_endpoint.as_ref().is_some_and(|s| s.endpoint.is_none()) {
        return Err(Error::new(
            Kind::Target,
            "select endpoint",
            "--endpoint",
            "use an exact discovered event-node or endpoint sysfs path, not a group path",
        ));
    }
    if let (Some(a), Some(b)) = (&selected, &by_endpoint)
        && a.device.group.id != b.device.group.id
    {
        return Err(Error::new(
            Kind::Target,
            "select endpoint",
            "--device/--endpoint",
            "endpoint does not belong to the selected group",
        ));
    }
    let group = selected
        .as_ref()
        .or(by_endpoint.as_ref())
        .map(|s| s.device.group.id);
    let endpoint_id = by_endpoint.as_ref().and_then(|s| s.endpoint);
    let all: Vec<_> = catalog
        .devices
        .iter()
        .flat_map(|d| d.endpoints.iter().map(|e| &e.endpoint))
        .collect();
    let normal = classification::admissions(all.iter().copied(), CollectionScope::Keyboards);
    let scoped =
        group.map(|g| classification::admissions(all.iter().copied(), CollectionScope::Device(g)));
    let mut endpoints = vec![];
    for device in &catalog.devices {
        if device.class != InputClass::Keyboard
            && !(group == Some(device.group.id) && device.class == InputClass::Partial)
        {
            continue;
        }
        for e in &device.endpoints {
            let id = e.endpoint.id;
            if normal[&id] != Admission::Deny
                || scoped.as_ref().is_some_and(|s| s[&id] != Admission::Deny)
            {
                let seat = seat_lookup(&e.endpoint.descriptor.key.0)?;
                endpoints.push((e.endpoint.clone(), seat));
            }
        }
    }
    let seat = choose_seat(
        request.seat.as_deref().or(env.seat.as_deref()),
        endpoints.iter().map(|(_, s)| s.0.as_str()),
    )?;
    if group.is_some_and(|group| {
        endpoints.iter().any(|(e, _)| e.device == group)
            && !endpoints
                .iter()
                .any(|(e, association)| e.device == group && association.0 == seat)
    }) {
        return Err(Error::new(
            Kind::Target,
            "associate selected origin with seat",
            &seat,
            "selected device is associated with another physical seat; choose its explicit --seat rather than using this session's seat",
        ));
    }
    endpoints.retain(|(_, s)| s.0 == seat);
    let logical: BTreeSet<_> = endpoints.iter().map(|(_, s)| s.1.clone()).collect();
    if logical.len() != 1 {
        return Err(Error::new(
            Kind::AmbiguousTarget,
            "resolve logical seat metadata",
            &seat,
            "expected one logical seat association",
        ));
    }
    let raw: Vec<_> = endpoints.iter().map(|(e, _)| e.clone()).collect();
    let feedback = Set::discover(files, root, &raw, request.lock)?;
    let candidates: Vec<_> = endpoints
        .iter()
        .filter(|(e, _)| {
            group.is_none_or(|g| e.device == g)
                && endpoint_id.is_none_or(|id| e.id == id)
                && feedback.contains(e)
                && e.descriptor
                    .capabilities
                    .codes
                    .get(&1)
                    .and_then(Metadata::known)
                    .is_some_and(|keys| keys.contains(&key_code(request.lock)))
                && scoped.as_ref().map_or(normal[&e.id], |s| s[&e.id]) == Admission::Allow
        })
        .collect();
    if candidates.len() != 1 {
        let detail = candidates
            .iter()
            .map(|(e, _)| {
                let device = catalog
                    .devices
                    .iter()
                    .find(|d| d.group.id == e.device)
                    .expect("catalog member");
                format!(
                    "{}: {}",
                    device.user_selector.id,
                    e.descriptor.key.0.display()
                )
            })
            .collect::<Vec<_>>()
            .join("; ");
        return Err(Error::new(
            if candidates.is_empty() {
                Kind::Unsupported
            } else {
                Kind::AmbiguousTarget
            },
            "select one control endpoint",
            &seat,
            format!(
                "found {} key/feedback-capable endpoints; {detail}",
                candidates.len()
            ),
        ));
    }
    let endpoint = &candidates[0].0;
    let device = catalog
        .devices
        .iter()
        .find(|d| d.group.id == endpoint.device)
        .expect("catalog member");
    let scope = Scope {
        context: Context::Wayland,
        authority: format!(
            "existing keyboard {} input on {seat}",
            device.user_selector.id
        ),
        verification: Verification::KernelLedFeedback,
        device: Some(device.user_selector.id.clone()),
        endpoint: endpoint.descriptor.devnode.known().cloned(),
        seat: Some(seat),
        logical_seat: logical.into_iter().next(),
        feedback: feedback.info(),
    };
    Ok(Prepared {
        endpoint: endpoint.clone(),
        feedback,
        scope,
        seat_paths: endpoints
            .iter()
            .map(|(endpoint, _)| endpoint.descriptor.key.0.clone())
            .collect(),
    })
}
fn target_error(error: crate::error::Error) -> Error {
    let kind = if matches!(&error, crate::error::Error::Selection { matches, .. } if *matches > 1) {
        Kind::AmbiguousTarget
    } else {
        Kind::Target
    };
    Error::new(
        kind,
        "resolve input target",
        "device catalog",
        error.to_string(),
    )
}
fn discovery_error(error: impl std::fmt::Display) -> Error {
    Error::new(
        Kind::Device,
        "discover control target",
        "input metadata",
        error.to_string(),
    )
}
fn seats(path: &Path) -> Result<(String, String)> {
    let device = udev::Device::from_syspath(path)
        .map_err(|e| Error::io("read seat association", path.display().to_string(), e))?;
    let value = |key, fallback: &str| match device.property_value(key) {
        None => Ok(fallback.to_owned()),
        Some(value) => value
            .to_str()
            .filter(|s| {
                !s.is_empty()
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
            })
            .map(str::to_owned)
            .ok_or_else(|| {
                Error::new(
                    Kind::Unknown,
                    "decode seat metadata",
                    path.display().to_string(),
                    "malformed seat property",
                )
            }),
    };
    Ok((value("ID_SEAT", "seat0")?, value("WL_SEAT", "default")?))
}
pub(super) fn choose_seat<'a>(
    requested: Option<&str>,
    candidates: impl Iterator<Item = &'a str>,
) -> Result<String> {
    let seats: BTreeSet<_> = candidates.collect();
    if let Some(seat) = requested {
        if seats.contains(seat) {
            return Ok(seat.into());
        }
        return Err(Error::new(
            Kind::Target,
            "select physical seat",
            seat,
            "no eligible discovered feedback is associated with this seat",
        ));
    }
    if seats.len() == 1 {
        Ok((*seats.first().unwrap()).into())
    } else {
        Err(Error::new(
            if seats.is_empty() {
                Kind::Unsupported
            } else {
                Kind::AmbiguousTarget
            },
            "select physical seat",
            "input metadata",
            format!("expected one seat, found {seats:?}; specify --seat"),
        ))
    }
}

trait EventWriter {
    fn write(&mut self, events: &[nix::libc::input_event]) -> io::Result<usize>;
}
trait KeyboardIo: EventWriter {
    fn validate(&mut self) -> Result<()>;
    fn held(&mut self, lock: HostLock) -> Result<bool>;
}
trait FeedbackReader {
    fn fresh(&self) -> Result<bool>;
}
impl<F: super::feedback::Files> FeedbackReader for Set<F> {
    fn fresh(&self) -> Result<bool> {
        self.read()
    }
}
struct Native {
    writer: Writer,
    seat_paths: Vec<std::path::PathBuf>,
    physical_seat: String,
    logical_seat: String,
}
impl Native {
    fn bitmap(
        &mut self,
        query: unsafe fn(i32, &mut [nix::libc::c_ulong]) -> nix::Result<i32>,
        lock: HostLock,
    ) -> Result<bool> {
        self.native_bit(query, usize::from(key_code(lock)))
    }
    fn native_bit(
        &mut self,
        query: unsafe fn(i32, &mut [nix::libc::c_ulong]) -> nix::Result<i32>,
        code: usize,
    ) -> Result<bool> {
        let path = self.writer.endpoint.descriptor.key.0.display().to_string();
        read_bit(code, &path, |bits| {
            // SAFETY: the wrapper encodes the exact initialized native-word prefix length; no event stream is read.
            unsafe { query(self.writer.fd.as_raw_fd(), bits) }
                .map_err(|e| Error::io("query native input bitmap", &path, e.into()))
        })
    }
}
fn read_bit(
    code: usize,
    target: &str,
    query: impl FnOnce(&mut [nix::libc::c_ulong]) -> Result<i32>,
) -> Result<bool> {
    let width = nix::libc::c_ulong::BITS as usize;
    let mut bits = vec![0 as nix::libc::c_ulong; code / width + 1];
    let result = query(&mut bits);
    let value = bits[code / width] & ((1 as nix::libc::c_ulong) << (code % width)) != 0;
    bits.fill(0); // Only the target Boolean leaves this temporary buffer; other live-state bits are not retained.
    let count = result?;
    if count as usize != std::mem::size_of_val(bits.as_slice()) {
        return Err(Error::new(
            Kind::Device,
            "decode complete target-key prefix",
            target,
            "short native bitmap response",
        ));
    }
    Ok(value)
}
impl KeyboardIo for Native {
    fn validate(&mut self) -> Result<()> {
        self.writer.validate()?;
        for path in &self.seat_paths {
            let (physical, logical) = seats(path)?;
            if physical != self.physical_seat || logical != self.logical_seat {
                return Err(Error::new(
                    Kind::BindingChanged,
                    "revalidate seat association",
                    path.display().to_string(),
                    "input seat metadata changed during the operation",
                ));
            }
        }
        Ok(())
    }
    fn held(&mut self, lock: HostLock) -> Result<bool> {
        self.bitmap(held_bits, lock)
    }
}
impl EventWriter for Native {
    fn write(&mut self, events: &[nix::libc::input_event]) -> io::Result<usize> {
        // SAFETY: input_event consists of initialized integer fields; expose its ABI-sized storage only for this syscall.
        let bytes = unsafe {
            std::slice::from_raw_parts(events.as_ptr().cast::<u8>(), std::mem::size_of_val(events))
        };
        nix::unistd::write(&self.writer.fd, bytes).map_err(Into::into)
    }
}
struct Keyboard<I: KeyboardIo, F: FeedbackReader> {
    io: I,
    feedback: F,
    lock: HostLock,
    scope: Scope,
}
impl<I: KeyboardIo, F: FeedbackReader> Controller for Keyboard<I, F> {
    fn scope(&self) -> &Scope {
        &self.scope
    }
    fn read(&mut self) -> Result<bool> {
        self.io.validate()?;
        self.feedback.fresh()
    }
    fn apply(&mut self, enabled: bool) -> Result<Submission> {
        self.io.validate()?;
        if self.io.held(self.lock)? {
            return Err(Error::new(
                Kind::TargetKeyHeld,
                "inject a lock-key pair",
                &self.scope.authority,
                "target lock key is currently down",
            ));
        }
        if self.feedback.fresh()? == enabled {
            return Ok(Submission::NotSent);
        }
        tap(&mut self.io, self.lock).map_err(|mut error| {
            error.target = self
                .scope
                .endpoint
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| self.scope.authority.clone());
            error
        })
    }
}
fn event(kind: u16, code: u16, value: i32) -> nix::libc::input_event {
    // SAFETY: zero is valid for every native input_event integer field, including ABI-specific timestamps.
    let mut event: nix::libc::input_event = unsafe { std::mem::zeroed() };
    event.type_ = kind;
    event.code = code;
    event.value = value;
    event
}
fn tap(writer: &mut impl EventWriter, lock: HostLock) -> Result<Submission> {
    let code = key_code(lock);
    let events = [
        event(1, code, 1),
        event(0, 0, 0),
        event(1, code, 0),
        event(0, 0, 0),
    ];
    let expected = std::mem::size_of_val(&events);
    let result = writer.write(&events);
    if matches!(result, Ok(size) if size == expected) {
        return Ok(Submission::Submitted);
    }
    let mut error = match &result {
        Ok(size) => Error::new(
            Kind::Submission,
            "submit complete lock-key pair",
            "input control",
            format!("submitted {size} of {expected} bytes"),
        ),
        Err(source) => Error::io(
            "submit lock-key pair",
            "input control",
            io::Error::new(source.kind(), source.to_string()),
        ),
    };
    let none = matches!(result, Ok(0)) || error.kind == Kind::PermissionDenied;
    if !none {
        error.mutation = Submission::Possible;
        error.release_attempted = true;
        let release = [event(1, code, 0), event(0, 0, 0)];
        // Finishing a release is not a second toggle. Never replay the initial press after partial/unknown submission.
        let completion = if matches!(result, Ok(n) if n == 3 * std::mem::size_of::<nix::libc::input_event>())
        {
            &release[1..]
        } else {
            &release[..]
        };
        error.release_failed =
            !matches!(writer.write(completion), Ok(n) if n == std::mem::size_of_val(completion));
    }
    Err(error)
}

#[cfg(test)]
mod tests;
