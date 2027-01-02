//! Replace the hardware inventory and its keyboards in one observable commit.
use super::{input::same_instance, *};
use crate::model::{
    connection::{EndpointLocator, TransportKind},
    hardware::*,
    identity::{AdvertisedSerial, HardwareDeviceId, HardwareIdentity, IdentityAbsence},
    input::{
        DiscoveryKey, DiscoveryStatus, Incarnation, InventoryStatus, Metadata, MonitorStatus,
        Problem, ProblemKind,
    },
    topology::{EndpointSpec, InterfaceSpec},
};

#[derive(Debug, Error, Diagnostic)]
pub(crate) enum HardwareError {
    #[error("invalid hardware inventory: {0}")]
    #[diagnostic(
        code(kbctl::hardware::invalid_inventory),
        help("Rescan USB and HID metadata and supply each live device once.")
    )]
    Invalid(&'static str),
}

/// Everything that makes an admitted device the same attachment for a backend.
/// Access is excluded: a permission change must not retire the keyboard.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Shape {
    spec: PhysicalDeviceSpec,
    channels: Vec<(DiscoveryKey, Option<Incarnation>)>,
}

#[derive(Clone, Default)]
pub(super) struct Inventory {
    devices: BTreeMap<DiscoveryKey, HardwareDevice>,
    // Kept apart from descriptors: a later scan with unreadable metadata must not become the reference.
    shapes: BTreeMap<DiscoveryKey, Shape>,
    status: DiscoveryStatus,
    // Hosts that never collect hardware should not publish an empty inventory.
    started: bool,
}

fn shape(descriptor: &HardwareDescriptor) -> Shape {
    let mut endpoints = Vec::new();
    for (index, interface) in descriptor.interfaces.iter().enumerate() {
        for channel in &interface.channels {
            // A channel without a node cannot be opened, so it is no endpoint for a backend.
            let Some(locator) = channel
                .devnode
                .known()
                .and_then(|path| EndpointLocator::new(path.to_string_lossy()).ok())
            else {
                continue;
            };
            endpoints.push(EndpointSpec {
                interface: Some(index),
                transport: channel.transport,
                locator,
                hid: match channel.transport {
                    TransportKind::Hid => channel.collections.known().cloned().unwrap_or_default(),
                    TransportKind::Serial => vec![],
                },
            });
        }
    }
    Shape {
        spec: PhysicalDeviceSpec {
            name: descriptor
                .model_label
                .as_deref()
                .and_then(|name| DisplayName::new(name).ok()),
            // An advertised serial is not a verified unit identity.
            identity: HardwareIdentity::missing(IdentityAbsence::NotYetEstablished),
            usb_ids: descriptor.usb.known().copied(),
            serial: descriptor
                .serial
                .known()
                .and_then(|serial| AdvertisedSerial::new(serial.clone()).ok()),
            interfaces: descriptor
                .interfaces
                .iter()
                .map(|interface| InterfaceSpec {
                    name: interface
                        .name
                        .known()
                        .and_then(|name| DisplayName::new(name.clone()).ok()),
                    usb_number: interface.number.known().copied(),
                })
                .collect(),
            endpoints,
            // The registry lists expected components; discovery has not observed any.
            components: vec![],
        },
        channels: descriptor
            .channels()
            .map(|channel| (channel.key.clone(), channel.incarnation.clone()))
            .collect(),
    }
}

/// A failed read is not evidence that the attachment changed.
fn uncertain(descriptor: &HardwareDescriptor) -> bool {
    matches!(descriptor.usb, Metadata::Failed(_))
        || matches!(descriptor.serial, Metadata::Failed(_))
        || descriptor.interfaces.iter().any(|interface| {
            matches!(interface.number, Metadata::Failed(_))
                || matches!(interface.name, Metadata::Failed(_))
        })
        || descriptor.channels().any(|channel| {
            matches!(channel.devnode, Metadata::Failed(_))
                || matches!(channel.collections, Metadata::Failed(_))
        })
}

impl Inventory {
    /// Returns the next inventory and the devices that still need a topology record.
    fn staged(
        &self,
        scan: Scan,
        monitor: MonitorStatus,
        topology: &Topology,
    ) -> Result<(Self, Vec<DiscoveryKey>)> {
        let continuous = matches!(self.status.monitor, MonitorStatus::Watching)
            && matches!(monitor, MonitorStatus::Watching)
            && matches!(self.status.inventory, InventoryStatus::Current);
        let mut problems = scan.problems;
        let mut next = self.clone();
        next.started = true;
        let mut pending = Vec::new();
        // Partial membership is not evidence of removal, even if the scan found nothing.
        if scan.complete {
            next.devices.clear();
            next.shapes.clear();
            for mut descriptor in scan.devices {
                let key = descriptor.key.clone();
                if key.0.as_os_str().is_empty() || next.devices.contains_key(&key) {
                    return Err(HardwareError::Invalid("empty or duplicate device key").into());
                }
                let old = self.devices.get(&key).filter(|old| {
                    same_instance(
                        &old.descriptor.incarnation,
                        &descriptor.incarnation,
                        continuous,
                    )
                });
                if descriptor.incarnation.is_none() {
                    descriptor.incarnation = old.and_then(|old| old.descriptor.incarnation.clone());
                }
                let current = shape(&descriptor);
                let admitted = old
                    .and_then(|old| old.physical)
                    .filter(|id| topology.physical_device(*id).is_ok())
                    .zip(self.shapes.get(&key));
                let mut physical = None;
                match admitted {
                    Some((id, reference))
                        if uncertain(&descriptor)
                            || (descriptor.is_runtime_keyboard() && *reference == current) =>
                    {
                        physical = Some(id);
                        next.shapes.insert(key.clone(), reference.clone());
                    }
                    _ if descriptor.is_runtime_keyboard() => match current.spec.validate() {
                        Ok(()) => {
                            next.shapes.insert(key.clone(), current);
                            pending.push(key.clone());
                        }
                        // Keep the device visible, without blocking the rest of the scan.
                        Err(_) => problems.push(Problem {
                            path: key.0.clone(),
                            operation: "associate inconsistent interfaces with a keyboard".into(),
                            kind: ProblemKind::Malformed,
                            os_code: None,
                        }),
                    },
                    _ => {}
                }
                next.devices.insert(
                    key,
                    HardwareDevice {
                        id: match old {
                            Some(old) => old.id,
                            None => HardwareDeviceId::new()?,
                        },
                        descriptor,
                        physical,
                    },
                );
            }
        }
        next.status = DiscoveryStatus {
            inventory: if scan.complete && problems.is_empty() {
                InventoryStatus::Current
            } else {
                InventoryStatus::Degraded(problems)
            },
            monitor,
        };
        Ok((next, pending))
    }

    fn physical_ids(&self) -> impl Iterator<Item = PhysicalDeviceId> {
        self.devices.values().filter_map(|device| device.physical)
    }

    pub(super) fn project(&mut self, topology: &Topology, records: &mut Records) {
        for device in self.devices.values_mut() {
            if device
                .physical
                .is_some_and(|id| topology.physical_device(id).is_err())
            {
                device.physical = None;
            }
            let record = StateRecord::HardwareDevice(Box::new(device.clone()));
            records.insert(record.key(), Arc::new(record));
        }
        if self.started {
            let record = StateRecord::HardwareDiscovery(self.status.clone());
            records.insert(record.key(), Arc::new(record));
        }
    }
}

impl Runtime {
    pub(crate) fn apply_hardware_scan(
        &mut self,
        scan: Scan,
        monitor: MonitorStatus,
        now: Instant,
    ) -> Result<CommitOutcome> {
        let (mut next, pending) = self.hardware.staged(scan, monitor, &self.topology)?;
        let action = self.prepare(now)?;
        let mut added = Vec::new();
        for key in pending {
            let spec = next.shapes[&key].spec.clone();
            match self.topology.add_physical_device(None, spec) {
                Ok(id) => {
                    added.push(id);
                    next.devices
                        .get_mut(&key)
                        .expect("staged hardware device")
                        .physical = Some(id);
                }
                Err(error) => {
                    // Readers must never see half of a scan, so undo what was not published yet.
                    for id in added {
                        self.topology.retire_physical_device(id)?;
                    }
                    return Err(error.into());
                }
            }
        }
        let kept: std::collections::BTreeSet<_> = next.physical_ids().collect();
        for id in self.hardware.physical_ids() {
            if !kept.contains(&id) && self.topology.physical_device(id).is_ok() {
                self.topology.retire_physical_device(id)?;
            }
        }
        self.hardware = next;
        let devices = &self.hardware.devices;
        self.inputs.associate(&self.topology, |group| {
            // The same live USB device in sysfs is the evidence; equal IDs or names are not.
            let device = devices.get(&group.key)?;
            let same = group.usb.known().is_some()
                && group.usb == device.descriptor.usb
                && same_instance(&group.incarnation, &device.descriptor.incarnation, false);
            device.physical.filter(|_| same)
        });
        Ok(self.finish(action, 0))
    }
}

#[cfg(test)]
mod tests;
