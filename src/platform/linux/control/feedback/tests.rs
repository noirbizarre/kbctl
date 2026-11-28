use super::*;
use crate::{
    model::identity::{InputDeviceId, InputEndpointId},
    test_support::input::scan,
};
use std::os::unix::fs::symlink;

fn add(root: &Path, index: usize, value: &str) -> InputEndpoint {
    let parent = root.join(format!("devices/input{index}"));
    let led = parent.join(format!("input{index}::capslock"));
    let class = root.join("class/leds");
    fs::create_dir_all(&led).unwrap();
    fs::create_dir_all(&class).unwrap();
    fs::write(led.join("brightness"), value).unwrap();
    fs::write(led.join("max_brightness"), "1\n").unwrap();
    symlink(&led, class.join(format!("input{index}::capslock"))).unwrap();
    let mut descriptor = scan().endpoints.remove(0);
    descriptor.key.0 = parent.join(format!("event{index}"));
    InputEndpoint {
        id: InputEndpointId::new().unwrap(),
        device: InputDeviceId::new().unwrap(),
        descriptor,
    }
}
fn brightness(root: &Path, index: usize) -> PathBuf {
    root.join(format!(
        "devices/input{index}/input{index}::capslock/brightness"
    ))
}

#[test]
fn feedback_reads_are_fresh_and_disagreement_is_never_a_boolean() {
    let root = tempfile::tempdir().unwrap();
    let endpoints = [add(root.path(), 0, "0\n"), add(root.path(), 1, "0\n")];
    let feedback = Set::discover(
        SystemFiles,
        &root.path().join("class/leds"),
        &endpoints,
        HostLock::Caps,
    )
    .unwrap();
    assert!(!feedback.read().unwrap());
    assert_eq!(feedback.info().len(), 2);
    fs::write(brightness(root.path(), 1), "1\n").unwrap();
    assert_eq!(feedback.read().unwrap_err().kind, Kind::Disagreement);
    fs::write(brightness(root.path(), 0), "1\n").unwrap();
    assert!(feedback.read().unwrap());
}
#[test]
fn missing_malformed_nonbinary_and_replaced_feedback_is_explicit() {
    for value in ["not-a-number\n", "2\n", "0", ""] {
        let root = tempfile::tempdir().unwrap();
        let endpoint = add(root.path(), 0, value);
        let feedback = Set::discover(
            SystemFiles,
            &root.path().join("class/leds"),
            &[endpoint],
            HostLock::Caps,
        )
        .unwrap();
        assert_eq!(feedback.read().unwrap_err().kind, Kind::Unknown);
    }
    let root = tempfile::tempdir().unwrap();
    let endpoint = add(root.path(), 0, "0\n");
    let feedback = Set::discover(
        SystemFiles,
        &root.path().join("class/leds"),
        &[endpoint],
        HostLock::Caps,
    )
    .unwrap();
    fs::remove_file(root.path().join("class/leds/input0::capslock")).unwrap();
    assert_eq!(feedback.read().unwrap_err().kind, Kind::BindingChanged);
}
#[test]
fn matching_names_do_not_override_exact_input_parent_association() {
    let root = tempfile::tempdir().unwrap();
    let one = add(root.path(), 0, "0\n");
    add(root.path(), 1, "0\n");
    let entry = root.path().join("class/leds/input0::capslock");
    fs::remove_file(&entry).unwrap();
    symlink(root.path().join("devices/input1/input1::capslock"), &entry).unwrap();
    assert_eq!(
        Set::discover(
            SystemFiles,
            &root.path().join("class/leds"),
            &[one],
            HostLock::Caps
        )
        .err()
        .unwrap()
        .kind,
        Kind::BindingChanged
    );
}
#[test]
fn a_replacement_at_the_same_path_does_not_reuse_the_old_feedback_binding() {
    let root = tempfile::tempdir().unwrap();
    let endpoint = add(root.path(), 0, "0\n");
    let feedback = Set::discover(
        SystemFiles,
        &root.path().join("class/leds"),
        &[endpoint],
        HostLock::Caps,
    )
    .unwrap();
    let old = root.path().join("devices/input0");
    fs::rename(&old, root.path().join("devices/retired-input0")).unwrap();
    fs::create_dir_all(old.join("input0::capslock")).unwrap();
    fs::write(old.join("input0::capslock/brightness"), "1\n").unwrap();
    assert_eq!(feedback.read().unwrap_err().kind, Kind::BindingChanged);
}
struct Denied;
impl Files for Denied {
    fn entries(&self, root: &Path) -> io::Result<Vec<PathBuf>> {
        SystemFiles.entries(root)
    }
    fn canonicalize(&self, path: &Path) -> io::Result<PathBuf> {
        SystemFiles.canonicalize(path)
    }
    fn identity(&self, path: &Path) -> io::Result<Incarnation> {
        SystemFiles.identity(path)
    }
    fn read(&self, path: &Path) -> io::Result<Vec<u8>> {
        if path.ends_with("brightness") {
            Err(io::Error::from(io::ErrorKind::PermissionDenied))
        } else {
            SystemFiles.read(path)
        }
    }
}
#[test]
fn feedback_permission_failures_cannot_be_treated_as_an_off_value() {
    let root = tempfile::tempdir().unwrap();
    let endpoint = add(root.path(), 0, "0\n");
    let feedback = Set::discover(
        Denied,
        &root.path().join("class/leds"),
        &[endpoint],
        HostLock::Caps,
    )
    .unwrap();
    assert_eq!(feedback.read().unwrap_err().kind, Kind::PermissionDenied);
}
