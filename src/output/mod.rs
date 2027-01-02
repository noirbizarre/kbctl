//! Explicit version-one presentation schema; domain layout is not a serialization contract.
// Unsupported platforms render errors today but still compile and test the shared presentation views.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use crate::{
    application::{
        Operation,
        devices::{Catalog, Target},
    },
    error::{Error, Result},
    indicators::{AccessError, ErrorKind},
    model::{
        identity::Identification,
        input::*,
        observation::{HostLock, Observation},
        state::*,
    },
};
use miette::Diagnostic;
use serde::Serialize;
use serde_json::{Value, json};
use std::{io::Write, path::Path};

mod hardware;
mod human;
pub(crate) use human::{Options as HumanOptions, render as human};

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Notice {
    code: String,
    kind: &'static str,
    path: String,
    operation: String,
    os_code: Option<i32>,
    message: String,
    help: String,
}
impl Notice {
    pub(crate) fn discovery(problem: &Problem) -> Self {
        Self {
            code: "kbctl::input::discovery".into(),
            kind: problem_kind(problem.kind),
            path: problem.path.to_string_lossy().into_owned(),
            operation: problem.operation.clone(),
            os_code: problem.os_code,
            message: problem.to_string(),
            help: problem.help().map(|h| h.to_string()).unwrap_or_default(),
        }
    }
    pub(crate) fn access(problem: &crate::model::hardware::AccessDenied) -> Self {
        Self {
            code: "kbctl::hardware::access_denied".into(),
            kind: "permission_denied",
            path: path(&problem.path),
            operation: "check read and write access without opening".into(),
            os_code: None,
            message: problem.to_string(),
            help: problem.help().map(|h| h.to_string()).unwrap_or_default(),
        }
    }
    pub(crate) fn indicator(problem: &AccessError) -> Self {
        Self {
            code: "kbctl::indicators::access".into(),
            kind: match problem.kind {
                ErrorKind::Permission => "permission_denied",
                ErrorKind::Inaccessible => "unavailable",
                ErrorKind::Unsupported => "unsupported",
                ErrorKind::Binding => "invalid_binding",
                ErrorKind::Protocol => "error",
            },
            path: problem.path.to_string_lossy().into_owned(),
            operation: problem.operation.into(),
            os_code: problem.source.as_ref().and_then(|e| e.raw_os_error()),
            message: problem.to_string(),
            help: problem.help().map(|h| h.to_string()).unwrap_or_default(),
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct Document {
    #[serde(skip)]
    pub(crate) control_result: Option<crate::application::control::Receipt>,
    #[serde(skip)]
    pub(crate) human_view: Option<human::View>,
    pub(crate) schema_version: u8,
    pub(crate) command: &'static str,
    pub(crate) event: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    cursor: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    time_domain: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) data: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<Value>,
}

impl Document {
    pub(crate) fn failure(operation: &Operation, error: &Error) -> Self {
        let mut diagnostic = json!({"code": error.code().map(|c| c.to_string()).unwrap_or_else(|| "kbctl::cli::error".into()),
            "message": error.to_string(), "help": error.help().map(|h| h.to_string())});
        if let Error::Control(control) = error {
            diagnostic["details"] = serde_json::to_value(control)
                .expect("control diagnostics contain only serializable facts");
            if let Operation::SetIndicator(request) = operation {
                diagnostic["details"]["request"] = json!({"lock": crate::application::control::lock_name(request.lock),
                    "requested": request.enabled, "context": request.context, "device": request.device, "seat": request.seat, "endpoint": request.endpoint});
            }
        }
        Self {
            control_result: None,
            human_view: None,
            schema_version: 1,
            command: operation.name(),
            event: "error",
            cursor: None,
            time_domain: None,
            data: None,
            error: Some(diagnostic),
        }
    }

    pub(crate) fn controlled(receipt: crate::application::control::Receipt) -> Self {
        Self {
            data: Some(
                serde_json::to_value(&receipt)
                    .expect("control receipts contain serializable facts"),
            ),
            control_result: Some(receipt),
            human_view: None,
            schema_version: 1,
            command: "indicator.set",
            event: "result",
            cursor: None,
            time_domain: None,
            error: None,
        }
    }

    pub(crate) fn view(
        operation: &Operation,
        event: &'static str,
        snapshot: &Snapshot,
        notices: &[Notice],
    ) -> Result<Self> {
        let mut catalog = Catalog::new(snapshot);
        let (selected, selected_hardware) = match operation {
            Operation::Inspect(selector) => match catalog.inspect(selector)? {
                Target::Input(selection) => (Some(selection), None),
                Target::Hardware(view) => (None, Some(view.device.id)),
            },
            Operation::Indicators {
                device: Some(selector),
            } => (Some(catalog.resolve(Path::new(selector), false)?), None),
            _ => (None, None),
        };
        let selected_group = selected.as_ref().map(|s| s.device.group.id);
        let selected_endpoint = selected.as_ref().and_then(|s| s.endpoint);
        let total_inputs = catalog.devices.len();
        let keyboard_count = catalog
            .devices
            .iter()
            .filter(|d| d.class == InputClass::Keyboard)
            .count();
        let all_inputs = matches!(operation, Operation::AllDevices);
        if let (Operation::Indicators { .. }, Some(id)) = (operation, selected_group) {
            catalog.set_collection_scope(crate::input::classification::CollectionScope::Device(id));
        }
        catalog.devices.retain(|d| {
            if let Some(id) = selected_group {
                d.group.id == id
            } else {
                selected_hardware.is_none() && (all_inputs || d.class == InputClass::Keyboard)
            }
        });
        let visible: std::collections::BTreeSet<_> =
            catalog.devices.iter().map(|d| d.group.id).collect();
        let total_hardware = catalog.hardware.len();
        catalog.hardware.retain(|view| {
            if let Some(id) = selected_hardware {
                return view.device.id == id;
            }
            all_inputs
                || view.input.is_some_and(|id| visible.contains(&id))
                // A selected input device must not bring every other keyboard along.
                || (selected_group.is_none() && view.keyboard.is_some())
        });
        let hardware: Vec<_> = catalog.hardware.iter().map(hardware::device).collect();
        let hardware_status = snapshot
            .records
            .values()
            .find_map(|r| match r.as_ref() {
                StateRecord::HardwareDiscovery(status) => Some(status.clone()),
                _ => None,
            })
            .unwrap_or_default();
        let hardware_discovery = discovery(&hardware_status);
        let notices: Vec<_> = notices
            .iter()
            .filter(|notice| {
                selected_group.is_none()
                    || notice.code == "kbctl::input::discovery"
                    || catalog.devices.iter().any(|d| {
                        d.endpoints.iter().any(|e| {
                            path(&e.endpoint.descriptor.key.0) == notice.path
                                || e.endpoint
                                    .descriptor
                                    .devnode
                                    .known()
                                    .is_some_and(|p| path(p) == notice.path)
                        })
                    })
            })
            .cloned()
            .collect();
        let groups: Vec<_> = snapshot
            .records
            .values()
            .filter_map(|r| match r.as_ref() {
                StateRecord::InputDevice(group) if visible.contains(&group.id) => {
                    Some(group.as_ref())
                }
                _ => None,
            })
            .collect();
        let endpoints: Vec<_> = snapshot
            .records
            .values()
            .filter_map(|r| match r.as_ref() {
                StateRecord::InputEndpoint(endpoint) if visible.contains(&endpoint.device) => {
                    Some(endpoint.as_ref())
                }
                _ => None,
            })
            .collect();
        let discovery_status = snapshot
            .records
            .values()
            .find_map(|r| match r.as_ref() {
                StateRecord::InputDiscovery(status) => Some(status.clone()),
                _ => None,
            })
            .unwrap_or_default();
        let discovery = discovery(&discovery_status);
        let mut devices: Vec<_> = groups.iter().map(|group| {
            let view = catalog.devices.iter().find(|d| d.group.id == group.id).expect("catalog includes each input group");
            let mut members: Vec<_> = endpoints.iter().filter(|e| e.device == group.id).map(|e| endpoint(e)).collect();
            members.sort_by(|a, b| a["syspath"].as_str().cmp(&b["syspath"].as_str()));
            json!({"id": group.id.to_string(), "syspath": path(&group.descriptor.key.0),
                "display_name": view.name, "selector": view.selector, "grouping": view.grouping,
                "user_selector": view.user_selector, "model_label": group.descriptor.model_label,
                "product": metadata(&group.descriptor.product, |p| json!(p)),
                "classification": {"kind": view.class.name()}, "origin": view.origin.name(), "location": view.location.name(),
                "usb": metadata(&group.descriptor.usb, |usb| json!({"vendor": usb.vendor, "product": usb.product})),
                "serial": metadata(&group.descriptor.serial, |s| json!(s)),
                "identification": identification(&group.descriptor.identification),
                "hardware_id": catalog.hardware.iter().find(|h| h.input == Some(group.id)).map(|h| h.device.id.to_string()),
                "physical_id": group.physical.map(|id| id.to_string()), "endpoints": members})
        }).collect();
        devices.sort_by(|a, b| a["syspath"].as_str().cmp(&b["syspath"].as_str()));
        let mut indicators: Vec<_> = snapshot.records.values().filter_map(|record| {
            let StateRecord::Host(host) = record.as_ref() else { return None };
            let endpoint = endpoints.iter().find(|e| Some(e.id) == host.input)?;
            Some(json!({"source_id": host.id.to_string(), "generation": host.generation.to_string(),
                "scope": {"namespace": host.scope.namespace(), "value": host.scope.value()},
                "endpoint_id": host.input.map(|id| id.to_string()),
                "syspath": path(&endpoint.descriptor.key.0),
                "devnode": metadata(&endpoint.descriptor.devnode, |p| json!(path(p))),
                "availability": match host.availability {
                    SourceAvailability::Active => json!({"state": "active"}),
                    SourceAvailability::Unavailable(cause) => json!({"state": "unavailable", "cause": failure(cause)}),
                }, "locks": {"caps_lock": host_field(host, HostLock::Caps),
                     "num_lock": host_field(host, HostLock::Num), "scroll_lock": host_field(host, HostLock::Scroll)}}))
        }).collect();
        indicators.sort_by(|a, b| a["syspath"].as_str().cmp(&b["syspath"].as_str()));
        let grouped: Vec<_> = catalog.devices.iter().filter(|d| d.has_indicators() || selected_group.is_some()).map(|d| json!({
            "device_id": d.group.id.to_string(), "display_name": d.name, "selector": d.selector, "grouping": d.grouping,
            "user_selector": d.user_selector,
            "classification": {"kind": d.class.name()}, "origin": d.origin.name(), "location": d.location.name(),
            "endpoint_ids": d.endpoints.iter().filter(|e| e.applicable || e.host.is_some()).map(|e| e.endpoint.id.to_string()).collect::<Vec<_>>(),
            "locks": {"caps_lock": d.lock(HostLock::Caps), "num_lock": d.lock(HostLock::Num), "scroll_lock": d.lock(HostLock::Scroll)}
        })).collect();
        let indicator_data = json!({"scope": "per_endpoint_kernel_state", "sources": indicators, "devices": grouped,
            "collection": if indicators.is_empty() { "no_sources" } else { "observed" }});
        let mut data = match operation {
            Operation::SetIndicator(_) => {
                return Err(crate::application::control::Error::new(
                    crate::application::control::Kind::Unsupported,
                    "render control snapshot",
                    "indicator.set",
                    "use the verified control receipt, not an observation snapshot",
                )
                .into());
            }
            Operation::Devices | Operation::AllDevices => {
                json!({"discovery": discovery, "hardware_discovery": hardware_discovery, "devices": devices, "hardware": hardware, "problems": notices})
            }
            Operation::Inspect(_) => {
                // Null only for hardware without an input node, which no earlier version could select.
                let device = devices.into_iter().next();
                let hardware = hardware.into_iter().next();
                json!({"discovery": discovery, "hardware_discovery": hardware_discovery, "device": device, "hardware": hardware, "selected_endpoint_id": selected_endpoint.map(|id| id.to_string()), "problems": notices})
            }
            Operation::Indicators { .. } | Operation::Watch => {
                json!({"discovery": discovery, "indicators": indicator_data, "problems": notices})
            }
            Operation::Status => {
                json!({"execution": "direct", "discovery": discovery, "hardware_discovery": hardware_discovery, "devices": devices,
                "indicators": indicator_data, "management": {"state": "unavailable", "reason": "no_backend_sessions_started",
                    "keyboard_count": snapshot.records.values().filter(|r| matches!(r.as_ref(), StateRecord::Keyboard { .. })).count(),
                    "session_count": snapshot.records.values().filter(|r| matches!(r.as_ref(), StateRecord::Session { .. })).count()},
                "problems": notices})
            }
        };
        data.as_object_mut().expect("command data is an object").insert("inventory".into(), json!({
            "scope": if selected_group.is_some() || selected_hardware.is_some() { "selected_device" } else if all_inputs { "all_inputs" } else { "keyboards" },
            "total_input_groups": total_inputs, "recognized_keyboards": keyboard_count, "shown_groups": catalog.devices.len(),
        }));
        if operation.collects_hardware() {
            data["inventory"]["total_hardware"] = json!(total_hardware);
        }
        // Human ordering follows readable handles; existing machine arrays retain their established ordering.
        let mut human_devices = catalog.devices;
        human_devices.sort_by(|a, b| {
            (&a.user_selector.id, &a.group.descriptor.key)
                .cmp(&(&b.user_selector.id, &b.group.descriptor.key))
        });
        Ok(Self {
            control_result: None,
            human_view: Some(human::View {
                devices: human_devices,
                hardware: catalog.hardware,
                hardware_discovery: hardware_status,
                discovery: discovery_status,
                notices,
                selected_endpoint,
                selected: selected_group.is_some(),
                total_inputs,
                all_inputs,
                keyboard_count,
            }),
            schema_version: 1,
            command: operation.name(),
            event,
            cursor: Some(
                json!({"epoch": epoch(snapshot.cursor.epoch), "revision": snapshot.cursor.revision}),
            ),
            time_domain: Some(epoch(snapshot.time_domain)),
            data: Some(data),
            error: None,
        })
    }
}

fn epoch(epoch: Epoch) -> String {
    epoch.bytes().iter().map(|b| format!("{b:02x}")).collect()
}
fn path(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}
fn metadata<T>(value: &Metadata<T>, render: impl FnOnce(&T) -> Value) -> Value {
    match value {
        Metadata::Known(value) => json!({"state": "known", "value": render(value)}),
        Metadata::Missing => json!({"state": "missing"}),
        Metadata::Failed(problem) => {
            json!({"state": "failed", "problem": Notice::discovery(problem)})
        }
    }
}
fn identification(value: &Identification) -> Value {
    match value {
        Identification::Unknown => json!({"state": "unknown"}),
        Identification::Identified(model) => json!({"state": "identified", "model": model}),
        Identification::Ambiguous(models) => json!({"state": "ambiguous", "models": models}),
    }
}
fn problem_kind(kind: ProblemKind) -> &'static str {
    match kind {
        ProblemKind::Permission => "permission_denied",
        ProblemKind::Io => "io_error",
        ProblemKind::Malformed => "malformed",
        ProblemKind::Race => "race",
        ProblemKind::Monitor => "monitor_error",
        ProblemKind::Unsupported => "unsupported",
    }
}
fn discovery(status: &DiscoveryStatus) -> Value {
    json!({"inventory": match &status.inventory {
        InventoryStatus::NotScanned => json!({"state": "not_scanned"}), InventoryStatus::Current => json!({"state": "current"}),
        InventoryStatus::Degraded(problems) => json!({"state": "degraded", "problems": problems.iter().map(Notice::discovery).collect::<Vec<_>>()}),
    }, "monitor": match &status.monitor {
        MonitorStatus::NotStarted => json!({"state": "not_started"}), MonitorStatus::Watching => json!({"state": "watching"}),
        MonitorStatus::Degraded(problem) => json!({"state": "degraded", "problem": Notice::discovery(problem)}),
    }})
}
fn endpoint(endpoint: &InputEndpoint) -> Value {
    let d = &endpoint.descriptor;
    let legacy = if d.classification.kind == InputClass::Unknown {
        json!({"state": "unknown"})
    } else {
        json!({"state": "known", "value": d.classification.kind == InputClass::Keyboard, "evidence": "key_bitmap"})
    };
    json!({"id": endpoint.id.to_string(), "syspath": path(&d.key.0), "group_confirmed": d.group_confirmed,
        "devnode": metadata(&d.devnode, |p| json!(path(p))), "name": metadata(&d.name, |s| json!(s)),
        "physical_path": metadata(&d.physical_path, |s| json!(s)), "unique_name": metadata(&d.unique_name, |s| json!(s)),
        "identity": {"bus": metadata(&d.identity.bus, |v| json!(v)), "vendor": metadata(&d.identity.vendor, |v| json!(v)),
            "product": metadata(&d.identity.product, |v| json!(v)), "version": metadata(&d.identity.version, |v| json!(v))},
        "keyboard": legacy,
        "classification": {"kind": d.classification.kind.name(), "reason": d.classification.reason.name(),
            "confidence": if d.classification.kind == InputClass::Unknown { "insufficient" } else { "capability_evidence" },
            "typing_coverage": d.classification.coverage.map(|c| json!({"letters": c.letters, "digits": c.digits, "editing": c.editing, "modifiers": c.modifiers}))},
        "classification_property": metadata(d.input_properties.get("ID_INPUT_KEYBOARD").unwrap_or(&Metadata::Missing), |v| json!(v)),
        "input_properties": d.input_properties.iter().map(|(key, value)| ((*key).to_owned(), metadata(value, |v| json!(v)))).collect::<serde_json::Map<_, _>>(),
        "placement": {"origin": d.placement.origin.name(), "location": d.placement.location.name(), "reason": d.placement.reason,
            "evidence": d.placement.facts.iter().map(|fact| json!({"path": path(&fact.path), "metadata": metadata(&fact.value, |v| json!(v))})).collect::<Vec<_>>()},
        "stream_access": "not_checked",
        "capabilities": {"events": metadata(&d.capabilities.events, |v| json!(v)),
            "codes": d.capabilities.codes.iter().map(|(event, codes)| (event.to_string(), metadata(codes, |v| json!(v)))).collect::<serde_json::Map<_, _>>(),
            "properties": metadata(&d.capabilities.properties, |v| json!(v))}})
}
fn failure(cause: SourceFailure) -> &'static str {
    match cause {
        SourceFailure::PermissionDenied => "permission_denied",
        SourceFailure::Busy => "busy",
        SourceFailure::Suspended => "suspended",
        SourceFailure::Disconnected => "disconnected",
        SourceFailure::Protocol => "protocol_error",
        SourceFailure::Timeout => "timeout",
        SourceFailure::Cancelled => "cancelled",
        SourceFailure::Shutdown => "shutdown",
        SourceFailure::InvalidBinding => "invalid_binding",
        SourceFailure::EventGap => "event_gap",
        SourceFailure::HostUnsupported => "unsupported",
        SourceFailure::HostInaccessible => "inaccessible",
    }
}
fn stamp(stamp: &ReportStamp) -> Value {
    let source = match &stamp.source {
        Provenance::Host {
            source,
            generation,
            scope,
        } => json!({"kind": "host", "source_id": source.to_string(),
            "generation": generation.to_string(), "scope": {"namespace": scope.namespace(), "value": scope.value()}}),
        Provenance::Device(source) => {
            json!({"kind": "device", "reporter": source.reporter, "session_id": source.session.to_string()})
        }
    };
    json!({"source": source, "sequence": stamp.sequence, "received_at_ms": stamp.received_at.0.as_millis(),
        "fresh_until_ms": stamp.fresh_until.0.as_millis()})
}
fn host_field(host: &HostState, lock: HostLock) -> Value {
    let mut value = field(host.fields.get(&lock));
    if let SourceAvailability::Unavailable(cause) = host.availability {
        // An open failure can precede the first report; do not hide it behind an absent field.
        value["source_failure"] = json!(failure(cause));
        value["state"] = json!(match cause {
            SourceFailure::PermissionDenied => "permission_denied",
            SourceFailure::HostUnsupported => "unsupported",
            SourceFailure::Protocol | SourceFailure::InvalidBinding => "error",
            _ => "unavailable",
        });
    } else {
        value["source_failure"] = Value::Null;
    }
    value
}

fn field(field: Option<&FieldState<bool>>) -> Value {
    let Some(field) = field else {
        return json!({"state": "unknown", "quality": "unknown", "value": null,
        "report": null, "failure": null, "last_known": null});
    };
    let current = field.report.as_ref().and_then(|r| match r.value {
        Observation::Known(value) => Some(value),
        Observation::Unknown | Observation::Unavailable(_) => None,
    });
    let quality = match field.quality() {
        FieldQuality::Unknown => "unknown",
        FieldQuality::Fresh => "fresh",
        FieldQuality::Stale => "stale",
        FieldQuality::Failed => "failed",
    };
    let state = if let Some(fact) = field.failure {
        match fact.cause {
            SourceFailure::PermissionDenied => "permission_denied",
            SourceFailure::HostUnsupported => "unsupported",
            SourceFailure::HostInaccessible
            | SourceFailure::Disconnected
            | SourceFailure::EventGap
            | SourceFailure::Shutdown => "unavailable",
            _ => "error",
        }
    } else if quality == "stale" {
        "stale"
    } else if current.is_some() {
        "known"
    } else {
        "unknown"
    };
    json!({"state": state, "quality": quality, "value": current,
        "report": field.report.as_ref().map(|r| json!({"stamp": stamp(&r.stamp), "validity": match r.validity {
            Validity::Fresh => json!({"state": "fresh"}), Validity::Stale { since, cause } => json!({"state": "stale", "since_ms": since.0.as_millis(),
                "cause": match cause { StaleCause::Expired => "expired", StaleCause::Replaced => "replaced", StaleCause::Source(cause) => failure(cause) }}),
        }})), "failure": field.failure.map(|f| json!({"cause": failure(f.cause), "at_ms": f.at.0.as_millis()})),
        "last_known": field.last_known.as_ref().map(|s| json!({"value": s.value, "stamp": stamp(&s.stamp)}))})
}

pub(crate) fn stdout(document: &Document, json: bool, detail: bool) -> Result<()> {
    if json {
        // The library owns destination/color policy, including FORCE_COLOR and NO_COLOR handling.
        console_json::write_json_stdout(document)?;
        let mut out = std::io::stdout().lock();
        writeln!(out)
            .and_then(|()| out.flush())
            .map_err(|e| Error::io("finish JSON output", e))
    } else {
        human(
            &mut std::io::stdout().lock(),
            document,
            HumanOptions::stdout(detail),
        )
    }
}
