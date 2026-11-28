//! The caller's active translated text console; never the graphical session sitting on a VT.
use super::super::ownership::OwnerGuard;
use crate::{
    application::control::{
        Context, Controller, Error, Kind, Request, Result, Scope, Submission, Verification,
    },
    model::observation::HostLock,
};
use nix::{
    fcntl::{OFlag, open as open_fd},
    sys::stat::{Mode, SFlag, fstat, major, minor},
};
use std::{
    os::fd::{AsRawFd, OwnedFd},
    sync::Arc,
};

#[repr(C)]
#[derive(Default)]
struct VtState {
    active: u16,
    signal: u16,
    state: u16,
}
nix::ioctl_read!(tty_device, b'T', 0x32, u32);
nix::ioctl_read_bad!(vt_state, 0x5603, VtState);
nix::ioctl_read_bad!(display_mode, 0x4b3b, nix::libc::c_int);
nix::ioctl_read_bad!(keyboard_mode, 0x4b44, nix::libc::c_int);
nix::ioctl_read_bad!(keyboard_flags, 0x4b64, u8);

trait Io {
    fn validate(&mut self) -> Result<u16>;
    fn flags(&mut self) -> Result<u8>;
    fn set_flags(&mut self, flags: u8) -> Result<()>;
}
struct Native {
    fd: OwnedFd,
    _owner: Arc<OwnerGuard>,
}
impl Io for Native {
    fn validate(&mut self) -> Result<u16> {
        let mut device = 0u32;
        let mut state = VtState::default();
        let mut display = 0;
        let mut keyboard = 0;
        let fd = self.fd.as_raw_fd();
        // SAFETY: each legacy ioctl writes its documented initialized output type on this held controlling-TTY FD.
        unsafe {
            tty_device(fd, &mut device)
                .and_then(|_| vt_state(fd, &mut state))
                .and_then(|_| display_mode(fd, &mut display))
                .and_then(|_| keyboard_mode(fd, &mut keyboard))
        }
        .map_err(|e| Error::io("validate active text console", "/dev/tty", e.into()))?;
        validate_modes(
            major(u64::from(device)),
            minor(u64::from(device)),
            state.active,
            display,
            keyboard,
        )
    }
    fn flags(&mut self) -> Result<u8> {
        let mut flags = 0u8;
        // SAFETY: KDGKBLED returns one byte of current/default flags, not a physical LED query.
        unsafe { keyboard_flags(self.fd.as_raw_fd(), &mut flags) }
            .map_err(|e| Error::io("read logical console flags", "/dev/tty", e.into()))?;
        Ok(flags)
    }
    fn set_flags(&mut self, flags: u8) -> Result<()> {
        // SAFETY: KDSKBLED takes an integer argument (not a pointer); the caller preserves all representable default bits.
        let result = unsafe {
            nix::libc::ioctl(self.fd.as_raw_fd(), 0x4b65, nix::libc::c_ulong::from(flags))
        };
        nix::errno::Errno::result(result)
            .map(|_| ())
            .map_err(|e| Error::io("set logical console flags", "/dev/tty", e.into()))
    }
}
fn validate_modes(major: u64, minor: u64, active: u16, display: i32, keyboard: i32) -> Result<u16> {
    if major != 4
        || !(1..=63).contains(&minor)
        || minor != u64::from(active)
        || display != 0
        || ![1, 3].contains(&keyboard)
    {
        return Err(Error::new(
            Kind::Unsupported,
            "select active translated text VT",
            "/dev/tty",
            "requires the active controlling Linux VT in KD_TEXT and K_XLATE/K_UNICODE; PTYs and graphical/raw/off contexts are not console authority",
        ));
    }
    Ok(active)
}
pub(super) fn open(request: &Request, owner: Arc<OwnerGuard>) -> Result<Box<dyn Controller>> {
    if request.lock == HostLock::Scroll {
        return Err(Error::new(
            Kind::Unsupported,
            "set console Scroll Lock",
            "/dev/tty",
            "Scroll flag control does not pause/resume the console",
        ));
    }
    let fd = open_fd(
        "/dev/tty",
        OFlag::O_RDWR | OFlag::O_NOCTTY | OFlag::O_CLOEXEC | OFlag::O_NOFOLLOW,
        Mode::empty(),
    )
    .map_err(|e| {
        let mut error = Error::io("open controlling console", "/dev/tty", e.into());
        if e == nix::errno::Errno::ENXIO {
            error.kind = Kind::Unsupported;
        }
        error
    })?;
    let stat =
        fstat(&fd).map_err(|e| Error::io("inspect controlling console", "/dev/tty", e.into()))?;
    if SFlag::from_bits_truncate(stat.st_mode) != SFlag::S_IFCHR {
        return Err(Error::new(
            Kind::Unsupported,
            "validate console",
            "/dev/tty",
            "not a character device",
        ));
    }
    let mut io = Native { fd, _owner: owner };
    let number = io.validate()?;
    let scope = Scope {
        context: Context::Console,
        authority: format!("active controlling /dev/tty{number}"),
        verification: Verification::ConsoleKeyboardFlags,
        device: None,
        endpoint: Some(format!("/dev/tty{number}").into()),
        seat: None,
        logical_seat: None,
        feedback: vec![],
    };
    Ok(Box::new(Console {
        io,
        number,
        bit: if request.lock == HostLock::Caps { 4 } else { 2 },
        scope,
        preserve: None,
    }))
}
struct Console<I: Io> {
    io: I,
    number: u16,
    bit: u8,
    scope: Scope,
    preserve: Option<u8>,
}
impl<I: Io> Console<I> {
    fn fresh(&mut self) -> Result<u8> {
        let number = self.io.validate().map_err(|mut error| {
            if error.kind == Kind::Unsupported {
                error.kind = Kind::BindingChanged;
            }
            error
        })?;
        if number != self.number {
            return Err(Error::new(
                Kind::BindingChanged,
                "pin controlling console",
                &self.scope.authority,
                "console identity changed",
            ));
        }
        let flags = self.io.flags()?;
        if flags & !0x77 != 0 {
            return Err(Error::new(
                Kind::Unsupported,
                "preserve console flags",
                &self.scope.authority,
                "flags cannot be represented without losing unrelated state",
            ));
        }
        Ok(flags)
    }
}
impl<I: Io> Controller for Console<I> {
    fn scope(&self) -> &Scope {
        &self.scope
    }
    fn read(&mut self) -> Result<bool> {
        let flags = self.fresh()?;
        if let Some(other) = self.preserve.take()
            && flags & !self.bit != other
        {
            return Err(Error::new(
                Kind::Verification,
                "verify unrelated/default flags",
                &self.scope.authority,
                "console flags changed concurrently; no rollback is attempted",
            ));
        }
        Ok(flags & self.bit != 0)
    }
    fn apply(&mut self, enabled: bool) -> Result<Submission> {
        let before = self.fresh()?;
        if (before & self.bit != 0) == enabled {
            return Ok(Submission::NotSent);
        }
        let next = if enabled {
            before | self.bit
        } else {
            before & !self.bit
        };
        self.io.set_flags(next).map_err(|mut error| {
            if error.kind != Kind::PermissionDenied {
                error.mutation = Submission::Possible;
            }
            error
        })?;
        self.preserve = Some(before & !self.bit);
        Ok(Submission::Submitted)
    }
}

#[cfg(test)]
mod tests;
