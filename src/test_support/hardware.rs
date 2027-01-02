//! Synthetic USB/HID metadata, never a capture of attached hardware.
use crate::model::{
    connection::TransportKind,
    hardware::*,
    identity::{DeviceMode, Identification},
    input::{DiscoveryKey, Incarnation, Metadata},
    topology::{HidMetadata, UsbIds},
};

pub(crate) fn hid(page: u16, usage: u16) -> HidMetadata {
    HidMetadata {
        usage_page: Some(page),
        usage: Some(usage),
    }
}

fn incarnation(inode: u64) -> Option<Incarnation> {
    Some(Incarnation { device: 1, inode })
}

fn interface(
    device: &str,
    number: u8,
    transport: TransportKind,
    node: &str,
    collections: Metadata<Vec<HidMetadata>>,
) -> InterfaceDescriptor {
    let key = format!("{device}/{number}");
    InterfaceDescriptor {
        number: Metadata::Known(number),
        class: Metadata::Known(3),
        name: Metadata::Missing,
        channels: vec![ChannelDescriptor {
            key: DiscoveryKey(format!("{key}/{node}").into()),
            incarnation: incarnation(100 + u64::from(number)),
            transport,
            devnode: Metadata::Known(format!("/dev/{node}").into()),
            collections,
            access: ChannelAccess::Accessible,
            candidates: vec![],
        }],
        key: DiscoveryKey(key.into()),
    }
}

/// One USB device with a serial port and two HID interfaces, like a keyboard with management.
/// The index makes device nodes unique; the sysfs path is the caller's.
pub(crate) fn device(path: &str, usb: (u16, u16), index: u8) -> HardwareDescriptor {
    HardwareDescriptor {
        key: DiscoveryKey(path.into()),
        incarnation: incarnation(1),
        usb: Metadata::Known(UsbIds {
            vendor: usb.0,
            product: usb.1,
        }),
        class: Metadata::Known(0),
        hid: None,
        manufacturer: Metadata::Missing,
        product: Metadata::Known("Synthetic hardware".into()),
        serial: Metadata::Missing,
        interfaces: vec![
            interface(
                path,
                0,
                TransportKind::Serial,
                &format!("ttyACM{index}"),
                Metadata::Missing,
            ),
            interface(
                path,
                1,
                TransportKind::Hid,
                &format!("hidraw{}", index * 2),
                Metadata::Known(vec![hid(1, 6)]),
            ),
            interface(
                path,
                2,
                TransportKind::Hid,
                &format!("hidraw{}", index * 2 + 1),
                Metadata::Known(vec![hid(0x0c, 1), hid(0xff00, 1)]),
            ),
        ],
        identification: Identification::Unknown,
        model_label: None,
        mode: None,
        evidence: vec![],
    }
}

/// The same device after the registry recognized one runtime model.
pub(crate) fn keyboard(path: &str, index: u8) -> HardwareDescriptor {
    HardwareDescriptor {
        identification: Identification::Identified("synthetic.keyboard".into()),
        model_label: Some("Synthetic keyboard".into()),
        mode: Some(DeviceMode::Runtime),
        ..device(path, (0xfffe, 1), index)
    }
}

pub(crate) fn scan(devices: Vec<HardwareDescriptor>) -> Scan {
    Scan {
        devices,
        complete: true,
        problems: vec![],
    }
}
