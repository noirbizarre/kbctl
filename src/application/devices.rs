//! Snapshot queries and evidence-qualified CLI identities, never hardware pairing authority.
use super::selectors::{self, UserSelector};
use crate::{
    error::{Error, Result},
    input::classification::{self, Admission, CollectionScope},
    model::{
        hardware::HardwareDevice,
        identity::{Identification, InputDeviceId, InputEndpointId, KeyboardId},
        input::*,
        observation::{HostLock, Observation},
        state::*,
        topology::UsbIds,
    },
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

#[derive(Clone, Debug, Serialize)]
pub(crate) struct Selector {
    pub(crate) id: String,
    pub(crate) kind: &'static str,
    pub(crate) verification: &'static str,
    pub(crate) ambiguous: bool,
    pub(crate) fallback: String,
    pub(crate) fallback_ambiguous: bool,
    pub(crate) reason: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum LockState {
    Known,
    Unknown,
    Unsupported,
    Stale,
    PermissionDenied,
    Unavailable,
    Error,
    NotCollected,
    Disagreement,
    Mixed,
}
impl LockState {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Known => "known",
            Self::Unknown => "unknown",
            Self::Unsupported => "unsupported",
            Self::Stale => "stale",
            Self::PermissionDenied => "permission denied",
            Self::Unavailable => "unavailable",
            Self::Error => "error",
            Self::NotCollected => "not collected",
            Self::Disagreement => "disagreement",
            Self::Mixed => "mixed",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub(crate) struct LockObservation {
    pub(crate) state: LockState,
    // Historical report values are deliberately absent here: they cannot count as current agreement.
    pub(crate) value: Option<bool>,
}
impl LockObservation {
    pub(crate) fn label(self) -> &'static str {
        match (self.state, self.value) {
            (LockState::Known, Some(true)) => "on",
            (LockState::Known, Some(false)) => "off",
            (LockState::Known, None) => "unknown",
            _ => self.state.label(),
        }
    }
}
#[derive(Clone, Debug, Serialize)]
pub(crate) struct LockSummary {
    #[serde(flatten)]
    pub(crate) observation: LockObservation,
    pub(crate) contributing: Vec<LockObservation>,
}
impl LockSummary {
    pub(crate) fn aggregate(observations: impl Iterator<Item = LockObservation>) -> Self {
        let contributing: Vec<_> = observations.collect::<BTreeSet<_>>().into_iter().collect();
        let known: BTreeSet<_> = contributing
            .iter()
            .filter(|o| o.state == LockState::Known)
            .map(|o| o.value)
            .collect();
        let observation = if contributing.is_empty() {
            LockObservation {
                state: LockState::NotCollected,
                value: None,
            }
        } else if contributing.len() == 1 {
            contributing[0]
        } else {
            LockObservation {
                state: if known.len() > 1 {
                    LockState::Disagreement
                } else {
                    LockState::Mixed
                },
                value: None,
            }
        };
        Self {
            observation,
            contributing,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct EndpointView {
    pub(crate) endpoint: InputEndpoint,
    pub(crate) host: Option<HostState>,
    // Uncertain candidates contribute missing knowledge, even though collection cannot open them anew.
    pub(crate) applicable: bool,
}
impl EndpointView {
    pub(crate) fn observation(&self, lock: HostLock) -> LockObservation {
        let Some(host) = &self.host else {
            return LockObservation {
                state: LockState::NotCollected,
                value: None,
            };
        };
        if let SourceAvailability::Unavailable(cause) = host.availability {
            return unavailable(cause);
        }
        let Some(field) = host.fields.get(&lock) else {
            return LockObservation {
                state: LockState::Unknown,
                value: None,
            };
        };
        if let Some(failure) = field.failure {
            return unavailable(failure.cause);
        }
        let Some(report) = &field.report else {
            return LockObservation {
                state: LockState::Unknown,
                value: None,
            };
        };
        if matches!(report.validity, Validity::Stale { .. }) {
            return LockObservation {
                state: LockState::Stale,
                value: None,
            };
        }
        match report.value {
            Observation::Known(value) => LockObservation {
                state: LockState::Known,
                value: Some(value),
            },
            Observation::Unknown => LockObservation {
                state: LockState::Unknown,
                value: None,
            },
            Observation::Unavailable(_) => LockObservation {
                state: LockState::Unavailable,
                value: None,
            },
        }
    }
}
fn unavailable(cause: SourceFailure) -> LockObservation {
    LockObservation {
        state: match cause {
            SourceFailure::PermissionDenied => LockState::PermissionDenied,
            SourceFailure::HostUnsupported => LockState::Unsupported,
            SourceFailure::Protocol | SourceFailure::InvalidBinding => LockState::Error,
            _ => LockState::Unavailable,
        },
        value: None,
    }
}

#[derive(Clone, Debug)]
pub(crate) struct DeviceView {
    pub(crate) group: InputDevice,
    pub(crate) name: String,
    pub(crate) selector: Selector,
    pub(crate) user_selector: UserSelector,
    pub(crate) grouping: &'static str,
    pub(crate) class: InputClass,
    pub(crate) origin: InputOrigin,
    pub(crate) location: InputLocation,
    pub(crate) endpoints: Vec<EndpointView>,
}
impl DeviceView {
    pub(crate) fn lock(&self, lock: HostLock) -> LockSummary {
        LockSummary::aggregate(
            self.endpoints
                .iter()
                .filter(|e| e.applicable || e.host.is_some())
                .map(|e| e.observation(lock)),
        )
    }
    pub(crate) fn has_indicators(&self) -> bool {
        self.endpoints
            .iter()
            .any(|e| e.applicable || e.host.is_some())
    }
}

/// A USB or HID device, which can exist without any input node.
#[derive(Clone, Debug)]
pub(crate) struct HardwareView {
    pub(crate) device: HardwareDevice,
    pub(crate) name: String,
    pub(crate) selector: Selector,
    /// The input group at the same live USB device, when there is one.
    pub(crate) input: Option<InputDeviceId>,
    pub(crate) keyboard: Option<KeyboardId>,
}

#[derive(Clone, Debug)]
pub(crate) struct Catalog {
    pub(crate) devices: Vec<DeviceView>,
    pub(crate) hardware: Vec<HardwareView>,
}
pub(crate) struct Selection<'a> {
    pub(crate) device: &'a DeviceView,
    pub(crate) endpoint: Option<InputEndpointId>,
}
pub(crate) enum Target<'a> {
    Input(Selection<'a>),
    Hardware(&'a HardwareView),
}
impl Catalog {
    pub(crate) fn new(snapshot: &Snapshot) -> Self {
        Self::with_digest(snapshot, digest)
    }
    fn with_digest(snapshot: &Snapshot, hash: impl Fn(&[u8]) -> String) -> Self {
        let admissions = classification::admissions(
            snapshot.records.values().filter_map(|r| match r.as_ref() {
                StateRecord::InputEndpoint(endpoint) => Some(endpoint.as_ref()),
                _ => None,
            }),
            CollectionScope::Keyboards,
        );
        let mut devices = vec![];
        for record in snapshot.records.values() {
            let StateRecord::InputDevice(group) = record.as_ref() else {
                continue;
            };
            let mut endpoints: Vec<_> = snapshot
                .records
                .values()
                .filter_map(|r| match r.as_ref() {
                    StateRecord::InputEndpoint(endpoint) if endpoint.device == group.id => {
                        let host = snapshot.records.values().find_map(|r| match r.as_ref() {
                            StateRecord::Host(host) if host.input == Some(endpoint.id) => {
                                Some(host.as_ref().clone())
                            }
                            _ => None,
                        });
                        Some(EndpointView {
                            endpoint: endpoint.as_ref().clone(),
                            host,
                            applicable: admissions[&endpoint.id] != Admission::Deny,
                        })
                    }
                    _ => None,
                })
                .collect();
            endpoints.sort_by(|a, b| a.endpoint.descriptor.key.cmp(&b.endpoint.descriptor.key));
            let name =
                endpoints
                    .iter()
                    .filter(|e| e.endpoint.descriptor.classification.kind == InputClass::Keyboard)
                    .chain(endpoints.iter().filter(|e| {
                        e.endpoint.descriptor.classification.kind == InputClass::Partial
                    }))
                    .chain(endpoints.iter())
                    .filter_map(|e| e.endpoint.descriptor.name.known())
                    .find(|name| !name.trim().is_empty())
                    .cloned()
                    .unwrap_or_else(|| match &group.descriptor.identification {
                        Identification::Identified(model) => model.clone(),
                        _ => "Input device".into(),
                    });
            let grouping = if endpoints
                .iter()
                .any(|e| !e.endpoint.descriptor.group_confirmed)
            {
                "uncertain_attachment"
            } else if group.descriptor.usb.known().is_some() {
                "usb_attachment"
            } else {
                "input_attachment"
            };
            let class =
                classification::group_class(endpoints.iter().map(|e| &e.endpoint.descriptor));
            let relevant: Vec<_> = endpoints
                .iter()
                .filter(|e| {
                    matches!(
                        e.endpoint.descriptor.classification.kind,
                        InputClass::Keyboard | InputClass::Partial
                    )
                })
                .collect();
            let placement_endpoints = if relevant.is_empty() {
                endpoints.iter().collect::<Vec<_>>()
            } else {
                relevant
            };
            let origin = placement_endpoints
                .first()
                .map(|e| e.endpoint.descriptor.placement.origin)
                .filter(|origin| {
                    placement_endpoints
                        .iter()
                        .all(|e| e.endpoint.descriptor.placement.origin == *origin)
                })
                .unwrap_or(InputOrigin::Unknown);
            let location = placement_endpoints
                .first()
                .map(|e| e.endpoint.descriptor.placement.location)
                .filter(|location| {
                    placement_endpoints
                        .iter()
                        .all(|e| e.endpoint.descriptor.placement.location == *location)
                })
                .unwrap_or(InputLocation::Unknown);
            devices.push(DeviceView {
                group: group.as_ref().clone(),
                name,
                selector: selector(
                    &group.descriptor.key,
                    &group.descriptor.usb,
                    &group.descriptor.serial,
                    &hash,
                ),
                // Filled inventory-wide before the catalog is exposed; aliases require all groups to detect ambiguity.
                user_selector: UserSelector::default(),
                grouping,
                class,
                origin,
                location,
                endpoints,
            });
        }
        // Even collisions of shortened digests remain ambiguous, never accidental authority to pick a device.
        let mut counts = BTreeMap::<String, BTreeSet<_>>::new();
        for device in &devices {
            for selector in [&device.selector.id, &device.selector.fallback] {
                counts
                    .entry(selector.clone())
                    .or_default()
                    .insert(device.group.id);
            }
        }
        for device in &mut devices {
            device.selector.ambiguous = counts[&device.selector.id].len() > 1;
            device.selector.fallback_ambiguous = counts[&device.selector.fallback].len() > 1;
        }
        let handles = selectors::assign(&devices);
        for (device, handle) in devices.iter_mut().zip(handles) {
            device.user_selector = handle;
        }
        devices.sort_by(|a, b| {
            (&a.selector.id, &a.group.descriptor.key)
                .cmp(&(&b.selector.id, &b.group.descriptor.key))
        });
        let hardware = hardware(snapshot, &devices, &hash);
        Self { devices, hardware }
    }

    /// Input devices keep priority, so every selector that worked before hardware discovery
    /// still selects the same device.
    pub(crate) fn inspect(&self, query: &Path) -> Result<Target<'_>> {
        let error = match self.resolve(query, true) {
            Ok(selection) => return Ok(Target::Input(selection)),
            Err(error) => error,
        };
        let Error::Selection {
            selector,
            matches: 0,
            candidates,
        } = error
        else {
            return Err(error);
        };
        let found: Vec<_> =
            self.hardware
                .iter()
                .filter(|view| {
                    query.to_str().is_some_and(|text| {
                        text == view.selector.id || text == view.selector.fallback
                    }) || view.device.descriptor.located_at(query)
                })
                .collect();
        if let [view] = found.as_slice() {
            return Ok(
                match self
                    .devices
                    .iter()
                    .find(|device| Some(device.group.id) == view.input)
                {
                    // A hidraw path leads to the keyboard that owns it, with its input details.
                    Some(device) => Target::Input(Selection {
                        device,
                        endpoint: None,
                    }),
                    None => Target::Hardware(view),
                },
            );
        }
        let extra = self.hardware.iter().filter(|view| {
            if found.is_empty() {
                view.input.is_none() && view.keyboard.is_some()
            } else {
                found.iter().any(|other| other.device.id == view.device.id)
            }
        });
        Err(Error::Selection {
            selector,
            matches: found.len(),
            candidates: (if found.is_empty() {
                Some(candidates)
            } else {
                None
            })
            .into_iter()
            .filter(|text| !text.is_empty())
            .chain(extra.map(|view| {
                format!(
                    "  {}: {} (locator: {})",
                    printable(&view.name),
                    if view.selector.ambiguous {
                        &view.selector.fallback
                    } else {
                        &view.selector.id
                    },
                    printable(&view.device.descriptor.key.0.to_string_lossy())
                )
            }))
            .collect::<Vec<_>>()
            .join("\n"),
        })
    }

    pub(crate) fn set_collection_scope(&mut self, scope: CollectionScope) {
        let admissions = classification::admissions(
            self.devices
                .iter()
                .flat_map(|d| d.endpoints.iter().map(|e| &e.endpoint)),
            scope,
        );
        for endpoint in self.devices.iter_mut().flat_map(|d| &mut d.endpoints) {
            endpoint.applicable = admissions[&endpoint.endpoint.id] != Admission::Deny;
        }
    }

    pub(crate) fn resolve(&self, query: &Path, allow_paths: bool) -> Result<Selection<'_>> {
        let text = query.to_str();
        let mut matches = vec![];
        for device in &self.devices {
            if text.is_some_and(|s| {
                device.user_selector.matches(s)
                    || s == device.selector.id
                    || s == device.selector.fallback
            }) || (allow_paths && device.group.descriptor.key.0 == query)
            {
                matches.push(Selection {
                    device,
                    endpoint: None,
                });
            }
            if allow_paths {
                for endpoint in &device.endpoints {
                    let d = &endpoint.endpoint.descriptor;
                    if d.key.0 == query || d.devnode.known().is_some_and(|p| p == query) {
                        matches.push(Selection {
                            device,
                            endpoint: Some(endpoint.endpoint.id),
                        });
                    }
                }
            }
        }
        if matches.len() == 1 {
            return Ok(matches.remove(0));
        }
        let candidates = if matches.is_empty() {
            self.devices.iter().collect::<Vec<_>>()
        } else {
            matches.iter().map(|m| m.device).collect()
        };
        Err(Error::Selection {
            selector: query.into(),
            matches: matches.len(),
            candidates: candidates
                .iter()
                .map(|d| {
                    format!(
                        "  {}: {} (qualified alias: {}; {}; locator: {})",
                        printable(&d.name),
                        d.user_selector.id,
                        d.user_selector.qualified,
                        d.user_selector.qualified_stability,
                        printable(&d.group.descriptor.key.0.to_string_lossy())
                    )
                })
                .collect::<Vec<_>>()
                .join("\n"),
        })
    }
}

fn printable(text: &str) -> String {
    text.chars().flat_map(|c| c.escape_debug()).collect()
}

fn hardware(
    snapshot: &Snapshot,
    inputs: &[DeviceView],
    hash: &impl Fn(&[u8]) -> String,
) -> Vec<HardwareView> {
    let mut views: Vec<_> = snapshot
        .records
        .values()
        .filter_map(|record| match record.as_ref() {
            StateRecord::HardwareDevice(device) => Some(device.as_ref()),
            _ => None,
        })
        .map(|device| {
            let descriptor = &device.descriptor;
            let name = [
                descriptor.model_label.as_ref(),
                descriptor.product.known(),
                descriptor.hid.as_ref().and_then(|hid| hid.name.as_ref()),
            ]
            .into_iter()
            .flatten()
            .find(|name| !name.trim().is_empty())
            .cloned()
            .unwrap_or_else(|| "Unnamed device".into());
            HardwareView {
                name,
                selector: selector(&descriptor.key, &descriptor.usb, &descriptor.serial, hash),
                // Both scans use the USB device's sysfs path as key, so equality means the same device.
                input: inputs
                    .iter()
                    .find(|input| input.group.descriptor.key == descriptor.key)
                    .map(|input| input.group.id),
                keyboard: device.physical.and_then(|physical| {
                    match snapshot
                        .records
                        .get(&RecordKey::Physical(physical))?
                        .as_ref()
                    {
                        StateRecord::Physical { keyboard, .. } => Some(*keyboard),
                        _ => None,
                    }
                }),
                device: device.clone(),
            }
        })
        .collect();
    let mut counts = BTreeMap::<String, usize>::new();
    for view in &views {
        // One device has the same value twice when its serial is missing; that is not ambiguity.
        for id in BTreeSet::from([&view.selector.id, &view.selector.fallback]) {
            *counts.entry(id.clone()).or_default() += 1;
        }
    }
    for view in &mut views {
        view.selector.ambiguous = counts[&view.selector.id] > 1;
        view.selector.fallback_ambiguous = counts[&view.selector.fallback] > 1;
    }
    views.sort_by(|a, b| a.device.descriptor.key.cmp(&b.device.descriptor.key));
    views
}

fn selector(
    key: &DiscoveryKey,
    usb: &Metadata<UsbIds>,
    serial: &Metadata<String>,
    hash: &impl Fn(&[u8]) -> String,
) -> Selector {
    let path = key.0.as_os_str().as_encoded_bytes();
    let fallback = format!(
        "attachment-{}",
        hash(&encode(b"kbctl/selector/v1/attachment", &[path]))
    );
    let identity = usb
        .known()
        .zip(serial.known())
        .filter(|(_, serial)| !serial.trim().is_empty());
    let (id, kind, verification, reason) = if let Some((usb, serial)) = identity {
        let encoded = encode(
            b"kbctl/selector/v1/usb",
            &[
                &usb.vendor.to_be_bytes(),
                &usb.product.to_be_bytes(),
                serial.as_bytes(),
            ],
        );
        (
            format!("usb-{}", hash(&encoded)),
            "usb_serial",
            "advertised",
            "usb_ids_and_advertised_serial",
        )
    } else {
        (
            fallback.clone(),
            "attachment",
            "unverified",
            "insufficient_stable_identity_evidence",
        )
    };
    Selector {
        id,
        kind,
        verification,
        ambiguous: false,
        fallback,
        fallback_ambiguous: false,
        reason,
    }
}
fn encode(namespace: &[u8], fields: &[&[u8]]) -> Vec<u8> {
    let mut bytes = namespace.to_vec();
    bytes.push(0);
    // Length prefixes prevent concatenation ambiguity without normalizing hardware-advertised text.
    for field in fields {
        bytes.extend_from_slice(&(field.len() as u64).to_be_bytes());
        bytes.extend_from_slice(field);
    }
    bytes
}
fn digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes)[..16]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[cfg(test)]
mod tests;
