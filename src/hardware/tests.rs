use super::*;
use crate::{
    model::{
        connection::TransportKind,
        identity::DeviceMode,
        input::Metadata,
        topology::{HidMetadata, UsbIds},
    },
    registry::{
        EndpointRole, EndpointSelector, PhysicalSelector, ProtocolReference, SourceClass,
        SourceRecord, builtin,
    },
    test_support::hardware::{device, hid, scan},
};

fn definition(id: &str, role: EndpointSelector) -> DeviceDefinition {
    DeviceDefinition {
        id: id.into(),
        model: format!("Model {id}"),
        family: "synthetic".into(),
        variant: "test".into(),
        mode: DeviceMode::Runtime,
        selector: PhysicalSelector {
            usb: UsbIds {
                vendor: 0xfffe,
                product: 1,
            },
            serial: None,
        },
        components: vec![],
        protocols: vec![ProtocolReference {
            id: format!("{id}.protocol"),
            backend: "synthetic".into(),
            configuration: "test".into(),
            status: MappingStatus::ResearchOnly,
            primary_role: "management".into(),
            roles: vec![EndpointRole {
                key: "management".into(),
                selector: role,
            }],
            sources: vec!["fixture".into()],
        }],
        sources: vec!["fixture".into()],
        limitations: "synthetic".into(),
    }
}
fn registry(definitions: Vec<DeviceDefinition>) -> Registry {
    Registry::new(
        definitions,
        vec![SourceRecord {
            id: "fixture".into(),
            class: SourceClass::Community,
            reference: "https://example.invalid/fixture".into(),
            scope: "synthetic".into(),
        }],
        64,
    )
    .unwrap()
}
fn vendor_hid() -> EndpointSelector {
    EndpointSelector {
        transport: TransportKind::Hid,
        interface_number: None,
        hid: hid(0xff00, 1),
    }
}

#[test]
fn only_the_interface_that_satisfies_a_role_becomes_a_registry_candidate() {
    let mut scan = scan(vec![device("/sys/usb/1", (0xfffe, 1), 0)]);
    identify(&registry(vec![definition("one", vendor_hid())]), &mut scan);
    let device = &scan.devices[0];
    assert!(device.is_runtime_keyboard());
    assert_eq!(device.model_label.as_deref(), Some("Model one"));
    assert_eq!(
        device.evidence[0].sources,
        ["https://example.invalid/fixture"]
    );
    let candidates: Vec<_> = device
        .channels()
        .map(|channel| channel.candidates.len())
        .collect();
    // The vendor collection is the second one of the last interface.
    assert_eq!(candidates, [0, 0, 1]);
}

#[test]
fn a_usage_page_and_a_usage_from_different_collections_do_not_match() {
    let mut device = device("/sys/usb/1", (0xfffe, 1), 0);
    device.interfaces[2].channels[0].collections =
        Metadata::Known(vec![hid(0xff00, 9), hid(0x0c, 1)]);
    let mut scan = scan(vec![device]);
    identify(&registry(vec![definition("one", vendor_hid())]), &mut scan);
    assert!(
        scan.devices[0]
            .channels()
            .all(|channel| channel.candidates.is_empty())
    );
}

#[test]
fn an_ambiguous_device_keeps_every_candidate_and_is_not_named_after_the_first() {
    let mut scan = scan(vec![device("/sys/usb/1", (0xfffe, 1), 0)]);
    identify(
        &registry(vec![
            definition("one", vendor_hid()),
            definition("two", vendor_hid()),
        ]),
        &mut scan,
    );
    let device = &scan.devices[0];
    assert_eq!(
        device.identification,
        Identification::Ambiguous(vec!["one".into(), "two".into()])
    );
    assert_eq!(device.evidence.len(), 2);
    assert_eq!(device.model_label, None);
    assert!(!device.is_runtime_keyboard());
}

#[test]
fn builtin_models_are_recognized_and_bootloaders_and_unknown_devices_are_not_keyboards() {
    let registry = builtin::registry().unwrap();
    let mut scan = scan(vec![
        device("/sys/usb/defy", (0x35ef, 0x0012), 0),
        device("/sys/usb/bootloader", (0x35ef, 0x0013), 1),
        device("/sys/usb/unknown", (0xfffe, 0xfffe), 2),
    ]);
    identify(&registry, &mut scan);
    let [defy, bootloader, unknown] = scan.devices.as_slice() else {
        panic!("three devices")
    };
    assert!(defy.is_runtime_keyboard());
    let serial = &defy.interfaces[0].channels[0].candidates;
    assert_eq!(serial.len(), 1);
    assert!(!serial[0].enabled);
    assert_eq!(bootloader.mode, Some(DeviceMode::Bootloader));
    assert!(!bootloader.is_runtime_keyboard());
    assert_eq!(unknown.identification, Identification::Unknown);
    assert!(unknown.evidence.is_empty());
}

#[test]
fn a_device_without_usb_ids_never_matches_a_usb_definition() {
    let mut keyboard = device("/sys/bluetooth/1", (0xfffe, 1), 0);
    keyboard.usb = Metadata::Missing;
    keyboard.interfaces[1].channels[0].collections = Metadata::Known(vec![HidMetadata::default()]);
    let mut scan = scan(vec![keyboard]);
    identify(&registry(vec![definition("one", vendor_hid())]), &mut scan);
    assert_eq!(scan.devices[0].identification, Identification::Unknown);
}
