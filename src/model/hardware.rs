//! Raw USB/HID hardware, separate from keyboards: most discovered devices are not one.

use super::{
    connection::TransportKind,
    identity::{DeviceMode, HardwareDeviceId, Identification, PhysicalDeviceId},
    input::{DiscoveryKey, Incarnation, Metadata, Problem},
    topology::{HidMetadata, UsbIds},
};
use std::path::{Path, PathBuf};

/// A permission check at scan time, made without opening the node. It is advisory:
/// access can change before a backend opens the channel, so the open must check again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ChannelAccess {
    Accessible,
    Denied,
    /// The kernel advertises a node that does not exist, for example inside a container.
    NodeMissing,
    Unknown {
        os_code: Option<i32>,
    },
}
impl ChannelAccess {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Accessible => "accessible",
            Self::Denied => "denied",
            Self::NodeMissing => "node_missing",
            Self::Unknown { .. } => "unknown",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, miette::Diagnostic)]
#[error("the current user cannot read and write {}", .path.display())]
#[diagnostic(
    code(kbctl::hardware::access_denied),
    help(
        "The device is still listed; only keyboard management needs this access. Ask an administrator for a udev rule that matches the vendor and product IDs of this device and grants access to the active user (`uaccess`) or to a dedicated group, then reconnect the device. Do not run kbctl as root or make the node world-writable."
    )
)]
pub(crate) struct AccessDenied {
    pub(crate) path: PathBuf,
}

/// A registry role that this channel's metadata satisfies, never permission to use it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RoleCandidate {
    pub(crate) protocol: String,
    pub(crate) role: String,
    pub(crate) enabled: bool,
}

/// One device node: a hidraw node or a USB serial port.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ChannelDescriptor {
    pub(crate) key: DiscoveryKey,
    pub(crate) incarnation: Option<Incarnation>,
    pub(crate) transport: TransportKind,
    pub(crate) devnode: Metadata<PathBuf>,
    /// Top-level collections in descriptor order; Missing for serial ports.
    pub(crate) collections: Metadata<Vec<HidMetadata>>,
    pub(crate) access: ChannelAccess,
    pub(crate) candidates: Vec<RoleCandidate>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct InterfaceDescriptor {
    pub(crate) key: DiscoveryKey,
    pub(crate) number: Metadata<u8>,
    pub(crate) class: Metadata<u8>,
    pub(crate) name: Metadata<String>,
    pub(crate) channels: Vec<ChannelDescriptor>,
}

/// Identifiers reported by the HID bus. For Bluetooth or I2C devices these are not USB IDs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct HidIdentity {
    pub(crate) bus: u16,
    pub(crate) vendor: u32,
    pub(crate) product: u32,
    pub(crate) name: Option<String>,
}

/// Why the registry recognized a model, with the limits of that evidence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DefinitionEvidence {
    pub(crate) definition: String,
    pub(crate) basis: &'static str,
    pub(crate) sources: Vec<String>,
    pub(crate) limitations: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct HardwareDescriptor {
    pub(crate) key: DiscoveryKey,
    pub(crate) incarnation: Option<Incarnation>,
    pub(crate) usb: Metadata<UsbIds>,
    pub(crate) class: Metadata<u8>,
    /// Present only for HID devices without a USB parent, such as Bluetooth or I2C.
    pub(crate) hid: Option<HidIdentity>,
    pub(crate) manufacturer: Metadata<String>,
    pub(crate) product: Metadata<String>,
    pub(crate) serial: Metadata<String>,
    pub(crate) interfaces: Vec<InterfaceDescriptor>,
    pub(crate) identification: Identification,
    pub(crate) model_label: Option<String>,
    pub(crate) mode: Option<DeviceMode>,
    pub(crate) evidence: Vec<DefinitionEvidence>,
}
impl HardwareDescriptor {
    pub(crate) fn channels(&self) -> impl Iterator<Item = &ChannelDescriptor> {
        self.interfaces
            .iter()
            .flat_map(|interface| &interface.channels)
    }
    /// USB class 9. Hubs are enumerated, but never useful in a list of devices to manage.
    pub(crate) fn is_hub(&self) -> bool {
        self.class.known() == Some(&9)
    }
    /// An ambiguous match or a bootloader must not become a keyboard that users can address.
    pub(crate) fn is_runtime_keyboard(&self) -> bool {
        matches!(self.identification, Identification::Identified(_))
            && self.mode == Some(DeviceMode::Runtime)
    }
    pub(crate) fn located_at(&self, path: &Path) -> bool {
        self.key.0 == path
            || self
                .interfaces
                .iter()
                .any(|interface| interface.key.0 == path)
            || self.channels().any(|channel| {
                channel.key.0 == path || channel.devnode.known().is_some_and(|node| node == path)
            })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct HardwareDevice {
    pub(crate) id: HardwareDeviceId,
    pub(crate) descriptor: HardwareDescriptor,
    /// Set only while this device is admitted to the keyboard topology.
    pub(crate) physical: Option<PhysicalDeviceId>,
}

/// Membership completeness is separate from the readability of each metadata field.
#[derive(Debug, Clone)]
pub(crate) struct Scan {
    pub(crate) devices: Vec<HardwareDescriptor>,
    pub(crate) complete: bool,
    pub(crate) problems: Vec<Problem>,
}
