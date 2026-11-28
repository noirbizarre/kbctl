use super::*;
use std::collections::VecDeque;
#[derive(Default)]
struct Fake {
    writes: Vec<Vec<(u16, u16, i32)>>,
    results: VecDeque<io::Result<usize>>,
    held: bool,
}
impl EventWriter for Fake {
    fn write(&mut self, events: &[nix::libc::input_event]) -> io::Result<usize> {
        self.writes
            .push(events.iter().map(|e| (e.type_, e.code, e.value)).collect());
        self.results
            .pop_front()
            .unwrap_or(Ok(std::mem::size_of_val(events)))
    }
}
impl KeyboardIo for Fake {
    fn validate(&mut self) -> Result<()> {
        Ok(())
    }
    fn held(&mut self, _: HostLock) -> Result<bool> {
        Ok(self.held)
    }
}
struct FeedbackValue(bool);
impl FeedbackReader for FeedbackValue {
    fn fresh(&self) -> Result<bool> {
        Ok(self.0)
    }
}
fn scope() -> Scope {
    Scope {
        context: Context::Wayland,
        authority: "synthetic input".into(),
        verification: Verification::KernelLedFeedback,
        device: Some("fixture-keyboard".into()),
        endpoint: Some("/dev/input/synthetic".into()),
        seat: Some("seat0".into()),
        logical_seat: Some("default".into()),
        feedback: vec![],
    }
}

#[test]
fn each_native_toggle_is_exactly_one_down_report_up_report_batch() {
    for lock in [HostLock::Caps, HostLock::Num, HostLock::Scroll] {
        let mut io = Fake::default();
        assert_eq!(tap(&mut io, lock).unwrap(), Submission::Submitted);
        assert_eq!(
            io.writes,
            [vec![
                (1, key_code(lock), 1),
                (0, 0, 0),
                (1, key_code(lock), 0),
                (0, 0, 0)
            ]]
        );
    }
}
#[test]
fn partial_or_ambiguous_submission_completes_only_the_release_and_never_replays_a_press() {
    let size = std::mem::size_of::<nix::libc::input_event>();
    for written in [size, size * 2, size * 3, 1] {
        let mut io = Fake::default();
        io.results.push_back(Ok(written));
        let error = tap(&mut io, HostLock::Caps).unwrap_err();
        assert_eq!(error.mutation, Submission::Possible);
        assert!(error.release_attempted);
        assert!(!error.release_failed);
        assert_eq!(io.writes.len(), 2);
        assert!(
            io.writes[1]
                .iter()
                .all(|&(kind, _, value)| kind != 1 || value == 0)
        );
    }
    let mut io = Fake::default();
    io.results = [
        Err(io::Error::from(io::ErrorKind::BrokenPipe)),
        Err(io::Error::from(io::ErrorKind::BrokenPipe)),
    ]
    .into();
    let error = tap(&mut io, HostLock::Num).unwrap_err();
    assert!(error.release_attempted && error.release_failed);
    assert_eq!(io.writes.len(), 2);
}
#[test]
fn permission_denial_and_zero_submission_do_not_synthesize_cleanup_keypresses() {
    for result in [Err(io::Error::from(io::ErrorKind::PermissionDenied)), Ok(0)] {
        let mut io = Fake::default();
        io.results.push_back(result);
        let error = tap(&mut io, HostLock::Caps).unwrap_err();
        assert_eq!(error.mutation, Submission::NotSent);
        assert!(!error.release_attempted);
        assert_eq!(io.writes.len(), 1);
    }
}
#[test]
fn held_target_keys_are_not_released_and_external_feedback_convergence_emits_nothing() {
    let mut keyboard = Keyboard {
        io: Fake {
            held: true,
            ..Fake::default()
        },
        feedback: FeedbackValue(false),
        lock: HostLock::Caps,
        scope: scope(),
    };
    assert_eq!(keyboard.apply(true).unwrap_err().kind, Kind::TargetKeyHeld);
    assert!(keyboard.io.writes.is_empty());
    keyboard.io.held = false;
    keyboard.feedback.0 = true;
    assert_eq!(keyboard.apply(true).unwrap(), Submission::NotSent);
    assert!(keyboard.io.writes.is_empty());
}
#[test]
fn only_a_minimum_native_word_prefix_and_target_boolean_leave_the_key_snapshot_parser() {
    for lock in [HostLock::Caps, HostLock::Num, HostLock::Scroll] {
        let code = key_code(lock) as usize;
        let width = nix::libc::c_ulong::BITS as usize;
        let value = read_bit(code, "synthetic", |bits| {
            assert_eq!(bits.len(), code / width + 1);
            bits.fill(nix::libc::c_ulong::MAX);
            Ok(std::mem::size_of_val(bits) as i32)
        })
        .unwrap();
        assert!(value);
        assert_eq!(
            read_bit(code, "synthetic", |_| Ok(0)).unwrap_err().kind,
            Kind::Device
        );
    }
}
#[test]
fn seat_selection_uses_explicit_association_and_rejects_unresolved_multiple_seats() {
    assert_eq!(
        choose_seat(None, ["seat0", "seat0"].into_iter()).unwrap(),
        "seat0"
    );
    assert_eq!(
        choose_seat(None, ["seat0", "seat1"].into_iter())
            .unwrap_err()
            .kind,
        Kind::AmbiguousTarget
    );
    assert_eq!(
        choose_seat(Some("seat1"), ["seat0", "seat1"].into_iter()).unwrap(),
        "seat1"
    );
    assert!(choose_seat(Some("missing"), ["seat0"].into_iter()).is_err());
}

fn targets() -> (tempfile::TempDir, Catalog) {
    use crate::{
        model::{identity::Identification, time::SystemClock, topology::Topology},
        runtime::Runtime,
        test_support::input::scan,
    };
    use std::{fs, os::unix::fs::symlink};
    let root = tempfile::tempdir().unwrap();
    let class = root.path().join("leds");
    fs::create_dir(&class).unwrap();
    let template = scan();
    let mut scan = Scan {
        groups: vec![],
        endpoints: vec![],
        complete: true,
        problems: vec![],
    };
    for index in 0..2 {
        let input = root.path().join(format!("input{index}"));
        let led = input.join(format!("input{index}::capslock"));
        fs::create_dir_all(&led).unwrap();
        fs::write(led.join("brightness"), "0\n").unwrap();
        fs::write(led.join("max_brightness"), "1\n").unwrap();
        symlink(&led, class.join(format!("input{index}::capslock"))).unwrap();
        let mut group = template.groups[0].clone();
        group.key = DiscoveryKey(root.path().join(format!("keyboard{index}")));
        group.identification = Identification::Unknown;
        let mut endpoint = template.endpoints[0].clone();
        endpoint.group = group.key.clone();
        endpoint.key = DiscoveryKey(input.join(format!("event{index}")));
        endpoint.devnode = Metadata::Known(format!("/dev/input/synthetic{index}").into());
        if let Metadata::Known(keys) = endpoint.capabilities.codes.get_mut(&1).unwrap() {
            keys.insert(58);
        }
        scan.groups.push(group);
        scan.endpoints.push(endpoint);
    }
    let mut runtime = Runtime::new(Topology::default(), Arc::new(SystemClock)).unwrap();
    runtime
        .apply_input_scan(scan, MonitorStatus::Watching, runtime.now())
        .unwrap();
    let catalog = Catalog::new(&runtime.reader().snapshot().unwrap());
    (root, catalog)
}
fn request() -> Request {
    Request {
        lock: HostLock::Caps,
        enabled: true,
        context: Context::Wayland,
        device: None,
        seat: None,
        endpoint: None,
    }
}
fn seat0(_: &Path) -> Result<(String, String)> {
    Ok(("seat0".into(), "default".into()))
}

#[test]
fn native_target_preparation_requires_one_origin_and_binds_feedback_without_opening_input_nodes() {
    let (root, catalog) = targets();
    let env = Environment::default();
    let mut request = request();
    assert_eq!(
        prepare(
            &request,
            &env,
            &catalog,
            SystemFiles,
            &root.path().join("leds"),
            seat0
        )
        .err()
        .unwrap()
        .kind,
        Kind::AmbiguousTarget
    );
    request.device = Some(catalog.devices[0].user_selector.id.clone());
    let prepared = prepare(
        &request,
        &env,
        &catalog,
        SystemFiles,
        &root.path().join("leds"),
        seat0,
    )
    .unwrap();
    assert_eq!(prepared.endpoint.device, catalog.devices[0].group.id);
    assert_eq!(prepared.scope.feedback.len(), 2); // Selecting an origin does not hide disagreement on the same seat.
    assert!(!prepared.feedback.read().unwrap());
    request.endpoint = catalog.devices[1].endpoints[0]
        .endpoint
        .descriptor
        .devnode
        .known()
        .cloned();
    assert_eq!(
        prepare(
            &request,
            &env,
            &catalog,
            SystemFiles,
            &root.path().join("leds"),
            seat0
        )
        .err()
        .unwrap()
        .kind,
        Kind::Target
    );
    request.device = None;
    let prepared = prepare(
        &request,
        &env,
        &catalog,
        SystemFiles,
        &root.path().join("leds"),
        seat0,
    )
    .unwrap();
    assert_eq!(
        prepared.endpoint.id,
        catalog.devices[1].endpoints[0].endpoint.id
    );
}

#[test]
fn explicit_seat_binding_and_seat_permission_failures_are_not_guessed_or_defaulted() {
    let (root, catalog) = targets();
    let env = Environment::default();
    let mut request = request();
    let lookup = |path: &Path| {
        Ok((
            if path.ends_with("event0") {
                "seat0"
            } else {
                "seat1"
            }
            .into(),
            "default".into(),
        ))
    };
    assert_eq!(
        prepare(
            &request,
            &env,
            &catalog,
            SystemFiles,
            &root.path().join("leds"),
            lookup
        )
        .err()
        .unwrap()
        .kind,
        Kind::AmbiguousTarget
    );
    request.seat = Some("seat1".into());
    let prepared = prepare(
        &request,
        &env,
        &catalog,
        SystemFiles,
        &root.path().join("leds"),
        lookup,
    )
    .unwrap();
    assert_eq!(prepared.scope.seat.as_deref(), Some("seat1"));
    assert_eq!(prepared.scope.feedback.len(), 1);
    assert_eq!(
        prepare(
            &request,
            &env,
            &catalog,
            SystemFiles,
            &root.path().join("leds"),
            |path| Err(Error::io(
                "read seat",
                path.display().to_string(),
                io::Error::from(io::ErrorKind::PermissionDenied)
            ))
        )
        .err()
        .unwrap()
        .kind,
        Kind::PermissionDenied
    );
}

#[test]
fn bare_device_ambiguity_remains_an_actionable_control_target_error() {
    let (root, catalog) = targets();
    let mut request = request();
    request.device = Some("synthetic-keyboard".into());
    let error = prepare(
        &request,
        &Environment::default(),
        &catalog,
        SystemFiles,
        &root.path().join("leds"),
        seat0,
    )
    .err()
    .unwrap();
    assert_eq!(error.kind, Kind::AmbiguousTarget);
    for device in &catalog.devices {
        assert!(error.detail.contains(&device.user_selector.qualified));
    }
}

#[test]
fn a_partial_keyboard_requires_explicit_selection_and_the_requested_control_key() {
    use std::{fs, os::unix::fs::symlink};
    let (root, mut catalog) = targets();
    let device = &mut catalog.devices[1];
    let endpoint = &mut device.endpoints[0].endpoint;
    endpoint
        .descriptor
        .capabilities
        .codes
        .insert(1, Metadata::Known([69, 71, 72].into()));
    endpoint
        .descriptor
        .capabilities
        .codes
        .insert(17, Metadata::Known([0].into()));
    endpoint.descriptor.classification = classification::classify(
        &endpoint.descriptor.input_properties,
        &endpoint.descriptor.capabilities,
    );
    device.class = InputClass::Partial;
    let parent = endpoint.descriptor.key.0.parent().unwrap();
    let name = format!("{}::numlock", parent.file_name().unwrap().to_str().unwrap());
    let led = parent.join(&name);
    fs::create_dir(&led).unwrap();
    fs::write(led.join("brightness"), "0\n").unwrap();
    fs::write(led.join("max_brightness"), "1\n").unwrap();
    symlink(&led, root.path().join("leds").join(name)).unwrap();
    let selected = device.user_selector.id.clone();
    let expected = endpoint.id;
    let env = Environment::default();
    let mut request = request();
    request.lock = HostLock::Num;
    assert_eq!(
        prepare(
            &request,
            &env,
            &catalog,
            SystemFiles,
            &root.path().join("leds"),
            seat0
        )
        .err()
        .unwrap()
        .kind,
        Kind::Unsupported
    );
    request.device = Some(selected);
    let prepared = prepare(
        &request,
        &env,
        &catalog,
        SystemFiles,
        &root.path().join("leds"),
        seat0,
    )
    .unwrap();
    assert_eq!(prepared.endpoint.id, expected);
    assert_eq!(prepared.scope.feedback.len(), 1);
    catalog.devices[1].endpoints[0]
        .endpoint
        .descriptor
        .capabilities
        .codes
        .insert(1, Metadata::Known([71, 72].into()));
    assert_eq!(
        prepare(
            &request,
            &env,
            &catalog,
            SystemFiles,
            &root.path().join("leds"),
            seat0
        )
        .err()
        .unwrap()
        .kind,
        Kind::Unsupported
    );
}
