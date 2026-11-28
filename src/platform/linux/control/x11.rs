//! XKB locked modifiers on one X server, never indicator-output setters or XTEST key injection.
use super::super::ownership::OwnerGuard;
use crate::{
    application::control::{
        Context, Controller, Environment, Error, Kind, Request, Result, Scope, Submission,
        Verification,
    },
    model::observation::HostLock,
};
use nix::poll::{PollFd, PollFlags, poll};
use std::{
    cell::Cell,
    io::{self, IoSlice},
    os::fd::AsFd,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use x11rb::{
    errors::{ConnectError, ConnectionError, ReplyError},
    protocol::{
        xkb,
        xproto::{self, ModMask},
    },
    reexports::x11rb_protocol::{parse_display::parse_display, xauth::get_auth},
    rust_connection::{DefaultStream, PollMode, RustConnection, Stream},
    utils::RawFdContainer,
};

struct BoundedStream {
    inner: DefaultStream,
    deadline: Cell<Instant>,
    cancelled: Arc<AtomicBool>,
}
impl BoundedStream {
    fn begin(&self) {
        self.deadline.set(Instant::now() + Duration::from_secs(2));
    }
}
impl Stream for BoundedStream {
    fn poll(&self, mode: PollMode) -> io::Result<()> {
        loop {
            if self.cancelled.load(Ordering::Relaxed) {
                return Err(io::Error::new(
                    io::ErrorKind::ConnectionAborted,
                    "control cancellation requested",
                ));
            }
            if Instant::now() >= self.deadline.get() {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "X11 reply deadline exceeded",
                ));
            }
            let flags = (if mode.readable() {
                PollFlags::POLLIN
            } else {
                PollFlags::empty()
            }) | (if mode.writable() {
                PollFlags::POLLOUT
            } else {
                PollFlags::empty()
            });
            let mut fds = [PollFd::new(self.inner.as_fd(), flags)];
            match poll(&mut fds, 20u16) {
                Ok(n) if n > 0 => return Ok(()),
                Ok(_) | Err(nix::errno::Errno::EINTR) => {}
                Err(e) => return Err(e.into()),
            }
        }
    }
    fn read(&self, bytes: &mut [u8], fds: &mut Vec<RawFdContainer>) -> io::Result<usize> {
        self.inner.read(bytes, fds)
    }
    fn write(&self, bytes: &[u8], fds: &mut Vec<RawFdContainer>) -> io::Result<usize> {
        self.inner.write(bytes, fds)
    }
    fn write_vectored(
        &self,
        bytes: &[IoSlice<'_>],
        fds: &mut Vec<RawFdContainer>,
    ) -> io::Result<usize> {
        self.inner.write_vectored(bytes, fds)
    }
}
type Masks = [Option<u8>; 3];
trait Io {
    fn masks(&mut self) -> Result<Masks>;
    fn locked(&mut self) -> Result<u8>;
    fn set(&mut self, mask: u8, enabled: bool) -> Result<()>;
}
struct Native {
    connection: RustConnection<BoundedStream>,
    device: Option<u8>,
    display: String,
    cancelled: Arc<AtomicBool>,
    _owner: Arc<OwnerGuard>,
}
fn failure(
    error: impl std::error::Error + 'static,
    display: &str,
    cancelled: &AtomicBool,
) -> Error {
    let kind = if cancelled.load(Ordering::Relaxed) {
        Kind::Cancelled
    } else {
        failure_kind(&error)
    };
    Error::new(kind, "access XKB authority", display, error.to_string())
}
fn failure_kind(error: &(dyn std::error::Error + 'static)) -> Kind {
    // x11rb's error wrappers do not expose their nested errors through Error::source.
    if let Some(ReplyError::ConnectionError(inner)) = error.downcast_ref::<ReplyError>() {
        return failure_kind(inner);
    }
    if matches!(error.downcast_ref::<ReplyError>(), Some(ReplyError::X11Error(e)) if e.error_kind == x11rb::protocol::ErrorKind::Access)
    {
        return Kind::PermissionDenied;
    }
    if let Some(ConnectionError::IoError(inner)) = error.downcast_ref::<ConnectionError>() {
        return failure_kind(inner);
    }
    if matches!(
        error.downcast_ref::<ConnectionError>(),
        Some(ConnectionError::UnsupportedExtension)
    ) {
        return Kind::Unsupported;
    }
    if let Some(ConnectError::IoError(inner)) = error.downcast_ref::<ConnectError>() {
        return failure_kind(inner);
    }
    if matches!(
        error.downcast_ref::<ConnectError>(),
        Some(ConnectError::SetupAuthenticate(_) | ConnectError::SetupFailed(_))
    ) {
        return Kind::PermissionDenied;
    }
    if error
        .downcast_ref::<io::Error>()
        .is_some_and(|e| e.kind() == io::ErrorKind::PermissionDenied)
    {
        return Kind::PermissionDenied;
    }
    Kind::Device
}
impl Native {
    fn error(&self, e: impl std::error::Error + 'static) -> Error {
        failure(e, &self.display, &self.cancelled)
    }
    fn validate_device(&mut self, device: u8) -> Result<()> {
        if self.device.is_some_and(|old| old != device) {
            return Err(Error::new(
                Kind::BindingChanged,
                "pin XKB core keyboard",
                &self.display,
                "core keyboard authority changed",
            ));
        }
        self.device = Some(device);
        Ok(())
    }
}
impl Io for Native {
    fn masks(&mut self) -> Result<Masks> {
        self.connection.stream().begin();
        let core = u16::from(xkb::ID::USE_CORE_KBD);
        let names = xkb::get_names(&self.connection, core, xkb::NameDetail::VIRTUAL_MOD_NAMES)
            .map_err(|e| self.error(e))?
            .reply()
            .map_err(|e| self.error(e))?;
        self.validate_device(names.device_id)?;
        // Request virtual-modifier bindings only; no unrelated keymap or live key-state query is needed.
        let map = xkb::get_map(
            &self.connection,
            core,
            xkb::MapPart::VIRTUAL_MODS,
            xkb::MapPart::default(),
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            xkb::VMod::from(u16::MAX),
            0,
            0,
            0,
            0,
            0,
            0,
        )
        .map_err(|e| self.error(e))?
        .reply()
        .map_err(|e| self.error(e))?;
        self.validate_device(map.device_id)?;
        let mut bindings = [0u8; 16];
        let values = map.map.vmods_rtrn.unwrap_or_default();
        let mut values = values.into_iter();
        for (index, binding) in bindings.iter_mut().enumerate() {
            if u16::from(map.virtual_mods) & (1 << index) != 0 {
                *binding = u8::try_from(u16::from(values.next().ok_or_else(|| {
                    Error::new(
                        Kind::Device,
                        "decode virtual modifiers",
                        &self.display,
                        "short virtual modifier binding array",
                    )
                })?))
                .map_err(|_| {
                    Error::new(
                        Kind::Device,
                        "decode virtual modifiers",
                        &self.display,
                        "binding exceeds real modifier bits",
                    )
                })?;
            }
        }
        if values.next().is_some() {
            return Err(Error::new(
                Kind::Device,
                "decode virtual modifiers",
                &self.display,
                "extra virtual bindings",
            ));
        }
        let mut atoms = names
            .value_list
            .virtual_mod_names
            .unwrap_or_default()
            .into_iter();
        let mut virtuals = vec![];
        for (index, binding) in bindings.into_iter().enumerate() {
            if u16::from(names.virtual_mods) & (1 << index) != 0 {
                let atom = atoms.next().ok_or_else(|| {
                    Error::new(
                        Kind::Device,
                        "decode XKB names",
                        &self.display,
                        "short virtual modifier name array",
                    )
                })?;
                if atom != 0 {
                    let name = xproto::get_atom_name(&self.connection, atom)
                        .map_err(|e| self.error(e))?
                        .reply()
                        .map_err(|e| self.error(e))?
                        .name;
                    virtuals.push((name, binding));
                }
            }
        }
        if atoms.next().is_some() {
            return Err(Error::new(
                Kind::Device,
                "decode XKB names",
                &self.display,
                "extra virtual names",
            ));
        }
        let caps_atom = xproto::intern_atom(&self.connection, true, b"Caps Lock")
            .map_err(|e| self.error(e))?
            .reply()
            .map_err(|e| self.error(e))?
            .atom;
        let caps = if caps_atom == 0 {
            None
        } else {
            let reply = xkb::get_named_indicator(
                &self.connection,
                core,
                xkb::LedClass::DFLT_XI_CLASS,
                u16::from(xkb::ID::DFLT_XI_ID),
                caps_atom,
            )
            .map_err(|e| self.error(e))?
            .reply()
            .map_err(|e| self.error(e))?;
            self.validate_device(reply.device_id)?;
            reply.found.then_some(xkb::IndicatorMap {
                flags: reply.map_flags,
                which_groups: reply.map_which_groups,
                groups: xkb::SetOfGroup::from(u8::from(reply.map_groups)),
                which_mods: reply.map_which_mods,
                mods: reply.map_mods,
                real_mods: reply.map_real_mods,
                vmods: reply.map_vmod,
                ctrls: reply.map_ctrls,
            })
        };
        Ok(resolve_masks(caps, &virtuals))
    }
    fn locked(&mut self) -> Result<u8> {
        self.connection.stream().begin();
        let state = xkb::get_state(&self.connection, u16::from(xkb::ID::USE_CORE_KBD))
            .map_err(|e| self.error(e))?
            .reply()
            .map_err(|e| self.error(e))?;
        self.validate_device(state.device_id)?;
        u8::try_from(u16::from(state.locked_mods)).map_err(|_| {
            Error::new(
                Kind::Device,
                "decode locked modifiers",
                &self.display,
                "invalid real modifier bits",
            )
        })
    }
    fn set(&mut self, mask: u8, enabled: bool) -> Result<()> {
        self.connection.stream().begin();
        xkb::latch_lock_state(
            &self.connection,
            u16::from(xkb::ID::USE_CORE_KBD),
            ModMask::from(mask),
            ModMask::from(if enabled { mask } else { 0 }),
            false,
            xkb::Group::from(0),
            ModMask::default(),
            false,
            0,
        )
        .map_err(|e| self.error(e))?
        .check()
        .map_err(|e| self.error(e))
    }
}
fn resolve_masks(caps: Option<xkb::IndicatorMap>, virtuals: &[(Vec<u8>, u8)]) -> Masks {
    let caps = caps
        .filter(|map| {
            u8::from(map.which_mods) == u8::from(xkb::IMModsWhich::USE_LOCKED)
                && u8::from(map.groups) == 0
                && u32::from(map.ctrls) == 0
                && u16::from(map.mods) == u16::from(ModMask::LOCK)
                && !virtuals.iter().any(|(name, mask)| {
                    ![b"CapsLock".as_slice(), b"Lock".as_slice()].contains(&name.as_slice())
                        && mask & 2 != 0
                })
        })
        .map(|map| u16::from(map.mods) as u8);
    let named = |name: &[u8]| {
        let matches: Vec<_> = virtuals
            .iter()
            .filter(|(n, _)| n == name)
            .map(|(_, m)| *m)
            .collect();
        if matches.len() == 1
            && matches[0].count_ones() == 1
            // A virtual lock cannot steal the core Shift/Lock/Control meanings without changing unrelated state.
            && matches[0] & 0b111 == 0
            && !virtuals
                .iter()
                .any(|(n, m)| n != name && m & matches[0] != 0)
        {
            Some(matches[0])
        } else {
            None
        }
    };
    let mut masks = [caps, named(b"NumLock"), named(b"ScrollLock")];
    let original = masks;
    for (index, mask) in masks.iter_mut().enumerate() {
        if original[index].is_some_and(|value| {
            original
                .iter()
                .enumerate()
                .any(|(other, m)| other != index && *m == Some(value))
        }) {
            *mask = None;
        }
    }
    masks
}
pub(super) fn open(
    request: &Request,
    env: &Environment,
    owner: Arc<OwnerGuard>,
    cancelled: Arc<AtomicBool>,
) -> Result<Box<dyn Controller>> {
    let display = env.display.as_deref().ok_or_else(|| {
        Error::new(
            Kind::Unsupported,
            "select X11 authority",
            "DISPLAY",
            "no X11 display is configured",
        )
    })?;
    let parsed = parse_display(Some(display))
        .map_err(|e| failure(ConnectError::from(e), display, &cancelled))?;
    let mut connected = None;
    let mut last_error = None;
    for address in parsed.connect_instruction() {
        match DefaultStream::connect(&address) {
            Ok((stream, (family, address))) => {
                let (name, data) = match get_auth(family, &address, parsed.display) {
                    Ok(info) => info.unwrap_or_default(),
                    // Missing cookies may be valid for a server authorizing local peers; the server still decides access.
                    Err(error) if error.kind() == io::ErrorKind::NotFound => (vec![], vec![]),
                    Err(error) => return Err(Error::io("read X11 authentication", display, error)),
                };
                let stream = BoundedStream {
                    inner: stream,
                    deadline: Cell::new(Instant::now() + Duration::from_secs(2)),
                    cancelled: cancelled.clone(),
                };
                connected = Some(
                    RustConnection::connect_to_stream_with_auth_info(
                        stream,
                        parsed.screen as usize,
                        name,
                        data,
                    )
                    .map_err(|e| failure(e, display, &cancelled))?,
                );
                break;
            }
            Err(error) => last_error = Some(error),
        }
    }
    let connection = connected.ok_or_else(|| {
        Error::io(
            "connect to X11 authority",
            display,
            last_error.unwrap_or_else(|| {
                io::Error::new(io::ErrorKind::NotFound, "no X11 transport available")
            }),
        )
    })?;
    let extension = xkb::use_extension(&connection, 1, 0)
        .map_err(|e| failure(e, display, &cancelled))?
        .reply()
        .map_err(|e| failure(e, display, &cancelled))?;
    if !extension.supported {
        return Err(Error::new(
            Kind::Unsupported,
            "negotiate XKB",
            display,
            "server does not support XKB 1.0",
        ));
    }
    let mut io = Native {
        connection,
        device: None,
        display: display.into(),
        cancelled,
        _owner: owner,
    };
    let masks = io.masks()?;
    let index = match request.lock {
        HostLock::Caps => 0,
        HostLock::Num => 1,
        HostLock::Scroll => 2,
    };
    let mask = masks[index].ok_or_else(|| {
        Error::new(
            Kind::Unsupported,
            "resolve logical lock modifier",
            display,
            "requested lock has no unambiguous supported XKB binding",
        )
    })?;
    let scope = Scope {
        context: Context::X11,
        authority: format!("X11 {display} core logical keyboard"),
        verification: Verification::XkbLockedModifiers,
        device: None,
        endpoint: None,
        seat: None,
        logical_seat: None,
        feedback: vec![],
    };
    Ok(Box::new(Keyboard {
        io,
        masks,
        mask,
        scope,
    }))
}
struct Keyboard<I: Io> {
    io: I,
    masks: Masks,
    mask: u8,
    scope: Scope,
}
impl<I: Io> Keyboard<I> {
    fn validate(&mut self) -> Result<()> {
        if self.io.masks()? != self.masks {
            return Err(Error::new(
                Kind::BindingChanged,
                "revalidate XKB mapping",
                &self.scope.authority,
                "logical modifier mapping changed",
            ));
        }
        Ok(())
    }
}
impl<I: Io> Controller for Keyboard<I> {
    fn scope(&self) -> &Scope {
        &self.scope
    }
    fn read(&mut self) -> Result<bool> {
        self.validate()?;
        Ok(self.io.locked()? & self.mask != 0)
    }
    fn apply(&mut self, enabled: bool) -> Result<Submission> {
        self.validate()?;
        if (self.io.locked()? & self.mask != 0) == enabled {
            return Ok(Submission::NotSent);
        }
        self.io.set(self.mask, enabled).map_err(|mut error| {
            if error.kind != Kind::PermissionDenied {
                error.mutation = Submission::Possible;
            }
            error
        })?;
        Ok(Submission::Submitted)
    }
}

#[cfg(test)]
mod tests;
