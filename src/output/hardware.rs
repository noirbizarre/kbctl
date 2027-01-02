//! Version-one JSON for USB/HID hardware, separate from input devices and keyboards.
use super::{Notice, identification, metadata, path};
use crate::{
    application::devices::HardwareView,
    model::{connection::TransportKind, hardware::*, identity::DeviceMode},
};
use serde_json::{Value, json};

pub(super) fn transport(kind: TransportKind) -> &'static str {
    match kind {
        TransportKind::Hid => "hid",
        TransportKind::Serial => "usb_serial",
    }
}
pub(super) fn mode(mode: DeviceMode) -> &'static str {
    match mode {
        DeviceMode::Runtime => "runtime",
        DeviceMode::Bootloader => "bootloader",
    }
}

pub(super) fn device(view: &HardwareView) -> Value {
    let descriptor = &view.device.descriptor;
    json!({
        "id": view.device.id.to_string(),
        "syspath": path(&descriptor.key.0),
        "display_name": view.name,
        "selector": view.selector,
        "input_device_id": view.input.map(|id| id.to_string()),
        "physical_id": view.device.physical.map(|id| id.to_string()),
        "keyboard_id": view.keyboard.map(|id| id.to_string()),
        "usb": metadata(&descriptor.usb, |usb| json!({"vendor": usb.vendor, "product": usb.product})),
        "hid": descriptor.hid.as_ref().map(|hid| json!({"bus": hid.bus, "vendor": hid.vendor, "product": hid.product, "name": hid.name})),
        "class": metadata(&descriptor.class, |v| json!(v)),
        "manufacturer": metadata(&descriptor.manufacturer, |v| json!(v)),
        "product": metadata(&descriptor.product, |v| json!(v)),
        "serial": metadata(&descriptor.serial, |v| json!(v)),
        "model_label": descriptor.model_label,
        "mode": descriptor.mode.map(mode),
        "identification": identification(&descriptor.identification),
        "evidence": descriptor.evidence.iter().map(|evidence| json!({
            "definition": evidence.definition, "basis": evidence.basis,
            "sources": evidence.sources, "limitations": evidence.limitations,
        })).collect::<Vec<_>>(),
        "interfaces": descriptor.interfaces.iter().map(interface).collect::<Vec<_>>(),
    })
}

fn interface(interface: &InterfaceDescriptor) -> Value {
    json!({
        "syspath": path(&interface.key.0),
        "number": metadata(&interface.number, |v| json!(v)),
        "class": metadata(&interface.class, |v| json!(v)),
        "name": metadata(&interface.name, |v| json!(v)),
        "channels": interface.channels.iter().map(channel).collect::<Vec<_>>(),
    })
}

fn channel(channel: &ChannelDescriptor) -> Value {
    let mut access = json!({"state": channel.access.name(), "checked": "without_opening"});
    match channel.access {
        ChannelAccess::Denied => {
            if let Some(node) = channel.devnode.known() {
                access["problem"] = json!(Notice::access(&AccessDenied { path: node.clone() }));
            }
        }
        ChannelAccess::Unknown { os_code } => access["os_code"] = json!(os_code),
        ChannelAccess::Accessible | ChannelAccess::NodeMissing => {}
    }
    json!({
        "syspath": path(&channel.key.0),
        "transport": transport(channel.transport),
        "devnode": metadata(&channel.devnode, |node| json!(path(node))),
        "collections": metadata(&channel.collections, |collections| json!(collections
            .iter()
            .map(|hid| json!({"usage_page": hid.usage_page, "usage": hid.usage}))
            .collect::<Vec<_>>())),
        "access": access,
        "registry_candidates": channel.candidates.iter().map(|candidate| json!({
            "protocol": candidate.protocol, "role": candidate.role,
            "status": if candidate.enabled { "enabled" } else { "research_only" },
        })).collect::<Vec<_>>(),
    })
}
