use super::*;
fn caps() -> xkb::IndicatorMap {
    xkb::IndicatorMap {
        which_mods: xkb::IMModsWhich::USE_LOCKED,
        mods: ModMask::LOCK,
        ..xkb::IndicatorMap::default()
    }
}
#[test]
fn lock_masks_follow_actual_virtual_bindings_instead_of_assuming_mod2_or_mod3() {
    assert_eq!(
        resolve_masks(
            Some(caps()),
            &[(b"NumLock".to_vec(), 128), (b"ScrollLock".to_vec(), 32)]
        ),
        [Some(2), Some(128), Some(32)]
    );
    assert_eq!(
        resolve_masks(
            Some(caps()),
            &[(b"NumLock".to_vec(), 0), (b"ScrollLock".to_vec(), 0)]
        ),
        [Some(2), None, None]
    );
}
#[test]
fn shared_multibit_and_repurposed_indicator_mappings_are_unsupported() {
    assert_eq!(
        resolve_masks(Some(caps()), &[(b"Alt".to_vec(), 2)]),
        [None, None, None]
    );
    assert_eq!(
        resolve_masks(Some(caps()), &[(b"NumLock".to_vec(), 2)]),
        [None, None, None]
    );
    assert_eq!(
        resolve_masks(None, &[(b"NumLock".to_vec(), 12)]),
        [None, None, None]
    );
    let mut repurposed = caps();
    repurposed.mods = ModMask::SHIFT;
    assert_eq!(resolve_masks(Some(repurposed), &[]), [None, None, None]);
    let mut effective = caps();
    effective.which_mods = xkb::IMModsWhich::USE_EFFECTIVE;
    assert_eq!(resolve_masks(Some(effective), &[]), [None, None, None]);
    assert_eq!(
        resolve_masks(None, &[(b"NumLock".to_vec(), 16), (b"Super".to_vec(), 16)]),
        [None, None, None]
    );
}
struct Fake {
    masks: Masks,
    locked: u8,
    writes: Vec<(u8, bool)>,
}
impl Io for Fake {
    fn masks(&mut self) -> Result<Masks> {
        Ok(self.masks)
    }
    fn locked(&mut self) -> Result<u8> {
        Ok(self.locked)
    }
    fn set(&mut self, mask: u8, on: bool) -> Result<()> {
        self.writes.push((mask, on));
        self.locked = if on {
            self.locked | mask
        } else {
            self.locked & !mask
        };
        Ok(())
    }
}
#[test]
fn xkb_sets_only_the_target_lock_and_rejects_a_changed_keymap() {
    let masks = [Some(2), Some(128), None];
    let mut keyboard = Keyboard {
        io: Fake {
            masks,
            locked: 64,
            writes: vec![],
        },
        masks,
        mask: 128,
        scope: Scope {
            context: Context::X11,
            authority: "fixture X server".into(),
            verification: Verification::XkbLockedModifiers,
            device: None,
            endpoint: None,
            seat: None,
            logical_seat: None,
            feedback: vec![],
        },
    };
    keyboard.apply(true).unwrap();
    assert!(keyboard.read().unwrap());
    assert_eq!(keyboard.io.locked, 192);
    keyboard.apply(true).unwrap();
    assert_eq!(keyboard.io.writes, [(128, true)]);
    keyboard.apply(false).unwrap();
    assert_eq!(keyboard.io.locked, 64);
    keyboard.io.masks[1] = Some(16);
    let count = keyboard.io.writes.len();
    assert_eq!(keyboard.apply(true).unwrap_err().kind, Kind::BindingChanged);
    assert_eq!(keyboard.io.writes.len(), count);
}

#[test]
fn x11_error_wrappers_preserve_permission_unsupported_and_device_failure_classes() {
    assert_eq!(
        failure_kind(&ReplyError::ConnectionError(
            ConnectionError::UnsupportedExtension
        )),
        Kind::Unsupported
    );
    assert_eq!(
        failure_kind(&ReplyError::ConnectionError(ConnectionError::IoError(
            io::Error::from(io::ErrorKind::PermissionDenied)
        ))),
        Kind::PermissionDenied
    );
    assert_eq!(
        failure_kind(&ReplyError::ConnectionError(ConnectionError::IoError(
            io::Error::from(io::ErrorKind::BrokenPipe)
        ))),
        Kind::Device
    );
}
