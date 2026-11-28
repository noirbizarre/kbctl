use super::*;
struct Fake {
    flags: u8,
    writes: Vec<u8>,
    active: u16,
    fail: bool,
}
impl Io for Fake {
    fn validate(&mut self) -> Result<u16> {
        Ok(self.active)
    }
    fn flags(&mut self) -> Result<u8> {
        Ok(self.flags)
    }
    fn set_flags(&mut self, flags: u8) -> Result<()> {
        self.writes.push(flags);
        if self.fail {
            return Err(Error::new(
                Kind::PermissionDenied,
                "set flags",
                "fixture VT",
                "denied",
            ));
        }
        self.flags = flags;
        Ok(())
    }
}
fn console(bit: u8) -> Console<Fake> {
    Console {
        io: Fake {
            flags: 0x73,
            writes: vec![],
            active: 1,
            fail: false,
        },
        number: 1,
        bit,
        scope: Scope {
            context: Context::Console,
            authority: "fixture VT1".into(),
            verification: Verification::ConsoleKeyboardFlags,
            device: None,
            endpoint: None,
            seat: None,
            logical_seat: None,
            feedback: vec![],
        },
        preserve: None,
    }
}
#[test]
fn console_updates_preserve_other_current_and_all_default_flags() {
    for bit in [2, 4] {
        for enabled in [false, true] {
            let mut console = console(bit);
            let before = console.io.flags;
            console.apply(enabled).unwrap();
            assert_eq!(console.read().unwrap(), enabled);
            assert_eq!(console.io.flags & !bit, before & !bit);
            let count = console.io.writes.len();
            console.apply(enabled).unwrap();
            assert_eq!(console.io.writes.len(), count);
        }
    }
}
#[test]
fn ptys_inactive_graphical_raw_and_off_consoles_are_not_logical_console_authorities() {
    assert_eq!(validate_modes(4, 1, 1, 0, 1).unwrap(), 1);
    assert_eq!(validate_modes(4, 1, 1, 0, 3).unwrap(), 1);
    for (major, minor, active, display, mode) in [
        (136, 0, 1, 0, 1),
        (4, 1, 2, 0, 1),
        (4, 1, 1, 1, 1),
        (4, 1, 1, 0, 0),
        (4, 1, 1, 0, 2),
        (4, 1, 1, 0, 4),
    ] {
        assert_eq!(
            validate_modes(major, minor, active, display, mode)
                .unwrap_err()
                .kind,
            Kind::Unsupported
        );
    }
}
#[test]
fn console_permission_and_identity_failures_do_not_assume_success() {
    let mut console = console(4);
    console.io.fail = true;
    assert_eq!(
        console.apply(true).unwrap_err().kind,
        Kind::PermissionDenied
    );
    console.io.active = 2;
    let before = console.io.writes.len();
    assert_eq!(console.apply(true).unwrap_err().kind, Kind::BindingChanged);
    assert_eq!(console.io.writes.len(), before);
}
