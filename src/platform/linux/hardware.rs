//! USB devices, HID interfaces and USB serial ports from sysfs. No device node is opened.

use super::input::{Collector as Sysfs, Reader, invalid, problem};
use crate::{
    hardware::descriptor,
    model::{
        connection::TransportKind,
        hardware::*,
        identity::Identification,
        input::{DiscoveryKey, Incarnation, Metadata, Problem, ProblemKind},
        topology::{HidMetadata, UsbIds},
    },
};
use std::{
    collections::BTreeMap,
    ffi::OsStr,
    io,
    path::{Path, PathBuf},
};

/// `BUS_USB` in the kernel's input bus numbers, which HID identifiers share.
const BUS_USB: u16 = 3;

pub(crate) struct Collector<R, P> {
    sysfs: Sysfs<R>,
    // Injected so that permission tests depend neither on the test user nor on real nodes.
    probe: P,
}

/// Asks the kernel about the effective user's rights. This never opens the node, because
/// opening a serial port can change its control lines and reset some keyboards.
pub(crate) fn probe(node: &Path) -> io::Result<()> {
    use nix::unistd::{AccessFlags, eaccess};
    eaccess(node, AccessFlags::R_OK | AccessFlags::W_OK).map_err(Into::into)
}

fn access(result: io::Result<()>) -> ChannelAccess {
    match result {
        Ok(()) => ChannelAccess::Accessible,
        // PermissionDenied covers both EACCES and EPERM.
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => ChannelAccess::Denied,
        Err(error) if error.kind() == io::ErrorKind::NotFound => ChannelAccess::NodeMissing,
        Err(error) => ChannelAccess::Unknown {
            os_code: error.raw_os_error(),
        },
    }
}

fn byte(path: &Path, value: Metadata<u16>) -> Metadata<u8> {
    match value {
        Metadata::Known(value) => u8::try_from(value).map_or_else(
            |_| {
                Metadata::Failed(invalid(
                    path,
                    "decode one-byte USB descriptor field",
                    ProblemKind::Malformed,
                ))
            },
            Metadata::Known,
        ),
        Metadata::Missing => Metadata::Missing,
        Metadata::Failed(problem) => Metadata::Failed(problem),
    }
}

impl<R: Reader, P: Fn(&Path) -> io::Result<()>> Collector<R, P> {
    pub(crate) fn new(reader: R, sys: PathBuf, probe: P) -> Self {
        Self {
            // No input bitmap is decoded here, so the kernel word size does not matter.
            sysfs: Sysfs::new(reader, sys, None),
            probe,
        }
    }

    fn resolve(&self, entry: &Path) -> Result<PathBuf, Problem> {
        let path = self
            .sysfs
            .reader
            .canonicalize(entry)
            .map_err(|error| problem(entry, "resolve hardware metadata", &error))?;
        if path.starts_with(&self.sysfs.sys) {
            Ok(path)
        } else {
            Err(invalid(
                &path,
                "resolve hardware inside sysfs",
                ProblemKind::Malformed,
            ))
        }
    }

    fn incarnation(&self, path: &Path) -> Result<Incarnation, Problem> {
        self.sysfs
            .reader
            .incarnation(path)
            .map_err(|error| problem(path, "inspect live hardware", &error))
    }

    fn unchanged(&self, path: &Path, before: &Incarnation) -> Result<(), Problem> {
        if self.sysfs.reader.incarnation(path).ok().as_ref() == Some(before) {
            Ok(())
        } else {
            Err(invalid(
                path,
                "reconcile replacement during metadata collection",
                ProblemKind::Race,
            ))
        }
    }

    fn usb_device(&self, path: &Path) -> Result<HardwareDescriptor, Problem> {
        let before = self.incarnation(path)?;
        let text = |name: &str| self.sysfs.text(&path.join(name));
        let hex = |name: &str| self.sysfs.hex(&path.join(name));
        // Interfaces are the children named `<device>:<configuration>.<number>`.
        let prefix = format!(
            "{}:",
            path.file_name().unwrap_or_default().to_string_lossy()
        );
        let mut interfaces: Vec<_> = self
            .sysfs
            .reader
            .entries(path)
            .map_err(|error| problem(path, "enumerate USB interfaces", &error))?
            .into_iter()
            .filter(|entry| {
                entry
                    .file_name()
                    .and_then(OsStr::to_str)
                    .is_some_and(|name| name.starts_with(&prefix))
            })
            .map(|interface| {
                let number = interface.join("bInterfaceNumber");
                let class = interface.join("bInterfaceClass");
                InterfaceDescriptor {
                    number: byte(&number, self.sysfs.hex(&number)),
                    class: byte(&class, self.sysfs.hex(&class)),
                    name: self.sysfs.text(&interface.join("interface")),
                    key: DiscoveryKey(interface),
                    channels: vec![],
                }
            })
            .collect();
        // Directory order is arbitrary, and path order would put interface 10 before interface 2.
        interfaces.sort_by(|a, b| (a.number.known(), &a.key.0).cmp(&(b.number.known(), &b.key.0)));
        let class = path.join("bDeviceClass");
        let device = HardwareDescriptor {
            key: DiscoveryKey(path.into()),
            incarnation: Some(before.clone()),
            usb: match (hex("idVendor"), hex("idProduct")) {
                (Metadata::Known(vendor), Metadata::Known(product)) => {
                    Metadata::Known(UsbIds { vendor, product })
                }
                (Metadata::Failed(problem), _) | (_, Metadata::Failed(problem)) => {
                    Metadata::Failed(problem)
                }
                _ => Metadata::Missing,
            },
            class: byte(&class, self.sysfs.hex(&class)),
            hid: None,
            manufacturer: text("manufacturer"),
            product: text("product"),
            serial: text("serial"),
            interfaces,
            identification: Identification::Unknown,
            model_label: None,
            mode: None,
            evidence: vec![],
        };
        self.unchanged(path, &before)?;
        Ok(device)
    }

    fn hid_identity(&self, hid: &Path) -> Result<HidIdentity, Problem> {
        let malformed = || invalid(hid, "decode HID identity", ProblemKind::Malformed);
        let path = hid.join("uevent");
        let bytes = self
            .sysfs
            .reader
            .read(&path)
            .map_err(|error| problem(&path, "read HID identity", &error))?;
        // HID_NAME comes from the device. Undecodable bytes in it must not hide every other device.
        let text = String::from_utf8_lossy(&bytes);
        let value = |key: &str| text.lines().find_map(|line| line.strip_prefix(key));
        let mut parts = value("HID_ID=").ok_or_else(malformed)?.split(':');
        let mut part = || {
            parts
                .next()
                .and_then(|part| u32::from_str_radix(part, 16).ok())
                .ok_or_else(malformed)
        };
        Ok(HidIdentity {
            bus: u16::try_from(part()?).map_err(|_| malformed())?,
            vendor: part()?,
            product: part()?,
            name: value("HID_NAME=")
                .filter(|name| !name.trim().is_empty())
                .map(str::to_owned),
        })
    }

    fn collections(&self, hid: &Path) -> Metadata<Vec<HidMetadata>> {
        let path = hid.join("report_descriptor");
        match self.sysfs.reader.read(&path) {
            Ok(bytes) => descriptor::collections(&bytes).map_or_else(
                |_| {
                    Metadata::Failed(invalid(
                        &path,
                        "decode HID report descriptor",
                        ProblemKind::Malformed,
                    ))
                },
                Metadata::Known,
            ),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Metadata::Missing,
            Err(error) => Metadata::Failed(problem(&path, "read HID report descriptor", &error)),
        }
    }

    fn channel(
        &self,
        entry: &Path,
        transport: TransportKind,
        devices: &mut BTreeMap<PathBuf, HardwareDescriptor>,
    ) -> Result<(), Problem> {
        let node = self.resolve(entry)?;
        let before = self.incarnation(&node)?;
        // Class devices sit at `<parent>/hidraw/hidrawN` and `<parent>/tty/ttyACMN`.
        let parent = node
            .parent()
            .and_then(Path::parent)
            .ok_or_else(|| invalid(&node, "find channel parent", ProblemKind::Malformed))?;
        let identity = match transport {
            TransportKind::Hid => Some(self.hid_identity(parent)?),
            TransportKind::Serial => None,
        };
        // A Bluetooth keyboard sits below a USB radio; the radio's USB IDs are not the keyboard's.
        let usb = if identity.as_ref().is_none_or(|hid| hid.bus == BUS_USB) {
            self.sysfs.usb_parent(&node)?
        } else {
            None
        };
        let devnode = self.sysfs.devnode(&node);
        let channel = ChannelDescriptor {
            key: DiscoveryKey(node.clone()),
            incarnation: Some(before.clone()),
            transport,
            access: match &devnode {
                Metadata::Known(path) => access((self.probe)(path)),
                _ => ChannelAccess::Unknown { os_code: None },
            },
            devnode,
            collections: match transport {
                TransportKind::Hid => self.collections(parent),
                TransportKind::Serial => Metadata::Missing,
            },
            candidates: vec![],
        };
        self.unchanged(&node, &before)?;
        if let Some(usb) = usb {
            let interface = devices.get_mut(&usb).and_then(|device| {
                device
                    .interfaces
                    .iter_mut()
                    .find(|interface| node.starts_with(&interface.key.0))
            });
            // The device was attached after its bus was enumerated: another scan will find both.
            interface
                .ok_or_else(|| {
                    invalid(
                        &node,
                        "associate the channel with an enumerated USB interface",
                        ProblemKind::Race,
                    )
                })?
                .channels
                .push(channel);
            return Ok(());
        }
        // A serial port without a USB parent is not USB hardware.
        let Some(identity) = identity else {
            return Ok(());
        };
        let interface = InterfaceDescriptor {
            key: DiscoveryKey(parent.into()),
            number: Metadata::Missing,
            class: Metadata::Missing,
            name: Metadata::Missing,
            channels: vec![channel],
        };
        devices.insert(
            parent.into(),
            HardwareDescriptor {
                key: DiscoveryKey(parent.into()),
                incarnation: Some(self.incarnation(parent)?),
                // USB identifiers stay missing, so the registry cannot match another bus's numbers.
                usb: Metadata::Missing,
                class: Metadata::Missing,
                hid: Some(identity),
                manufacturer: Metadata::Missing,
                product: Metadata::Missing,
                serial: Metadata::Missing,
                interfaces: vec![interface],
                identification: Identification::Unknown,
                model_label: None,
                mode: None,
                evidence: vec![],
            },
        );
        Ok(())
    }

    fn entries(
        &self,
        directory: &str,
        scan: &mut Scan,
        keep: impl Fn(&str) -> bool,
    ) -> Vec<PathBuf> {
        let root = self.sysfs.sys.join(directory);
        match self.sysfs.reader.entries(&root) {
            Ok(mut entries) => {
                entries
                    .retain(|entry| entry.file_name().and_then(OsStr::to_str).is_some_and(&keep));
                entries.sort();
                entries
            }
            Err(error) => {
                // An absent directory means the kernel lacks this subsystem, so the rest of the
                // scan is still authoritative. Any other failure could hide attached devices.
                scan.complete &= error.kind() == io::ErrorKind::NotFound;
                scan.problems
                    .push(problem(&root, "enumerate hardware", &error));
                vec![]
            }
        }
    }

    pub(crate) fn scan(&self) -> Scan {
        let mut scan = Scan {
            devices: vec![],
            complete: true,
            problems: vec![],
        };
        let mut devices = BTreeMap::new();
        // Names with a colon are interfaces, which are read through their device.
        for entry in self.entries("bus/usb/devices", &mut scan, |name| !name.contains(':')) {
            match self.resolve(&entry).and_then(|path| self.usb_device(&path)) {
                Ok(device) => {
                    devices.insert(device.key.0.clone(), device);
                }
                Err(problem) => {
                    scan.complete = false;
                    scan.problems.push(problem);
                }
            }
        }
        for (directory, prefix, transport) in [
            ("class/hidraw", "hidraw", TransportKind::Hid),
            ("class/tty", "ttyACM", TransportKind::Serial),
        ] {
            for entry in self.entries(directory, &mut scan, |name| name.starts_with(prefix)) {
                if let Err(problem) = self.channel(&entry, transport, &mut devices) {
                    scan.complete = false;
                    scan.problems.push(problem);
                }
            }
        }
        scan.devices = devices.into_values().collect();
        for device in &scan.devices {
            collect(device, &mut scan.problems);
        }
        scan.problems
            .sort_by(|a, b| (&a.path, &a.operation).cmp(&(&b.path, &b.operation)));
        scan.problems.dedup();
        scan
    }
}

/// Denied node access is deliberately absent: it is an ordinary state, not a failed discovery.
fn collect(device: &HardwareDescriptor, problems: &mut Vec<Problem>) {
    fn push<T>(value: &Metadata<T>, problems: &mut Vec<Problem>) {
        if let Metadata::Failed(problem) = value {
            problems.push(problem.clone());
        }
    }
    push(&device.usb, problems);
    push(&device.class, problems);
    push(&device.manufacturer, problems);
    push(&device.product, problems);
    push(&device.serial, problems);
    for interface in &device.interfaces {
        push(&interface.number, problems);
        push(&interface.class, problems);
        push(&interface.name, problems);
        for channel in &interface.channels {
            push(&channel.devnode, problems);
            push(&channel.collections, problems);
        }
    }
}

#[cfg(test)]
mod tests;
