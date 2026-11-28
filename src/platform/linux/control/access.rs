//! Checked write-only admission. Reuse the observer's identity checks without its read/event APIs.
use super::super::{indicators, ownership::OwnerGuard};
use crate::{
    application::control::{Error, Kind, Result},
    indicators::{AccessError, ErrorKind},
    model::input::InputEndpoint,
};
use nix::{
    fcntl::{OFlag, open},
    sys::stat::Mode,
};
use std::{os::fd::OwnedFd, sync::Arc};

pub(super) struct Writer {
    // Close the control endpoint before releasing its ownership reference.
    pub(super) fd: OwnedFd,
    pub(super) endpoint: InputEndpoint,
    _owner: Arc<OwnerGuard>,
}
impl Writer {
    pub(super) fn open(endpoint: InputEndpoint, owner: Arc<OwnerGuard>) -> Result<Self> {
        let path = endpoint.descriptor.devnode.known().ok_or_else(|| {
            Error::new(
                Kind::Unsupported,
                "resolve event node",
                endpoint.descriptor.key.0.display().to_string(),
                "discovery has no usable event-node locator",
            )
        })?;
        let incarnation = endpoint.descriptor.incarnation.as_ref().ok_or_else(|| {
            Error::new(
                Kind::BindingChanged,
                "establish input incarnation",
                path.display().to_string(),
                "no current sysfs binding evidence",
            )
        })?;
        indicators::check_incarnation(&endpoint.descriptor.key.0, incarnation).map_err(convert)?;
        let fd = open(
            path,
            OFlag::O_WRONLY
                | OFlag::O_NONBLOCK
                | OFlag::O_CLOEXEC
                | OFlag::O_NOFOLLOW
                | OFlag::O_NOCTTY,
            Mode::empty(),
        )
        .map_err(|e| {
            Error::io(
                "open write-only control endpoint",
                path.display().to_string(),
                e.into(),
            )
        })?;
        indicators::check_binding(&fd, &endpoint).map_err(convert)?;
        let writer = Self {
            fd,
            endpoint,
            _owner: owner,
        };
        writer.validate()?;
        Ok(writer)
    }
    pub(super) fn validate(&self) -> Result<()> {
        let expected = self
            .endpoint
            .descriptor
            .incarnation
            .as_ref()
            .expect("admission required incarnation");
        indicators::check_incarnation(&self.endpoint.descriptor.key.0, expected)
            .map_err(convert)?;
        indicators::check_binding(&self.fd, &self.endpoint).map_err(convert)
    }
}
fn convert(error: AccessError) -> Error {
    let kind = match error.kind {
        ErrorKind::Permission => Kind::PermissionDenied,
        ErrorKind::Unsupported => Kind::Unsupported,
        ErrorKind::Binding => Kind::BindingChanged,
        _ => Kind::Device,
    };
    let mut result = Error::new(
        kind,
        error.operation,
        error.path.display().to_string(),
        error.to_string(),
    );
    result.source = error.source;
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        model::input::{DiscoveryKey, Incarnation, Metadata},
        test_support::input::scan,
    };
    use std::{
        fs,
        os::unix::fs::{MetadataExt, PermissionsExt},
    };
    #[test]
    fn a_regular_file_cannot_be_admitted_as_an_input_writer_or_modified_by_control() {
        let root = tempfile::tempdir().unwrap();
        fs::set_permissions(root.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let node = root.path().join("event");
        fs::write(&node, "unchanged").unwrap();
        let owner = Arc::new(OwnerGuard::for_test(root.path()).unwrap());
        let mut endpoint = crate::model::input::InputEndpoint {
            id: crate::model::identity::InputEndpointId::new().unwrap(),
            device: crate::model::identity::InputDeviceId::new().unwrap(),
            descriptor: scan().endpoints.remove(0),
        };
        let m = fs::metadata(&node).unwrap();
        endpoint.descriptor.key = DiscoveryKey(node.clone());
        endpoint.descriptor.devnode = Metadata::Known(node.clone());
        endpoint.descriptor.incarnation = Some(Incarnation {
            device: m.dev(),
            inode: m.ino(),
        });
        assert_eq!(
            Writer::open(endpoint, owner).err().unwrap().kind,
            Kind::BindingChanged
        );
        assert_eq!(fs::read_to_string(node).unwrap(), "unchanged");
    }

    #[test]
    fn a_control_lease_holds_ownership_until_its_fd_is_closed() {
        use std::os::fd::AsRawFd;
        let root = tempfile::tempdir().unwrap();
        fs::set_permissions(root.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let owner = Arc::new(OwnerGuard::for_test(root.path()).unwrap());
        let file = fs::File::create(root.path().join("ordinary-fixture-fd")).unwrap();
        let raw = file.as_raw_fd();
        // Bypass admission only inside this lifecycle test; no physical input node is opened.
        let writer = Writer {
            fd: file.into(),
            endpoint: crate::model::input::InputEndpoint {
                id: crate::model::identity::InputEndpointId::new().unwrap(),
                device: crate::model::identity::InputDeviceId::new().unwrap(),
                descriptor: scan().endpoints.remove(0),
            },
            _owner: owner.clone(),
        };
        drop(owner);
        assert!(OwnerGuard::for_test(root.path()).is_err());
        drop(writer);
        // SAFETY: F_GETFD accepts an integer, including a closed descriptor; it accesses no Rust memory.
        assert_eq!(unsafe { nix::libc::fcntl(raw, nix::libc::F_GETFD) }, -1);
        assert_eq!(nix::errno::Errno::last(), nix::errno::Errno::EBADF);
        assert!(OwnerGuard::for_test(root.path()).is_ok());
    }
}
