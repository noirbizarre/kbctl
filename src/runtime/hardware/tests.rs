use super::*;
use crate::{
    model::{identity::DeviceMode, identity::Identification, topology::UsbIds},
    test_support::{
        clock::ManualClock,
        hardware::{device, keyboard, scan},
        input,
    },
};

const PATH: &str = "/sys/devices/synthetic-usb";

fn runtime() -> Runtime {
    Runtime::new(Topology::default(), Arc::new(ManualClock::new())).unwrap()
}
fn apply(runtime: &mut Runtime, devices: Vec<HardwareDescriptor>) {
    apply_scan(runtime, scan(devices));
}
fn apply_scan(runtime: &mut Runtime, scan: Scan) {
    let now = runtime.now();
    runtime
        .apply_hardware_scan(scan, MonitorStatus::Watching, now)
        .unwrap();
}
fn published(runtime: &Runtime) -> Vec<HardwareDevice> {
    runtime
        .reader()
        .snapshot()
        .unwrap()
        .records
        .values()
        .filter_map(|record| match record.as_ref() {
            StateRecord::HardwareDevice(device) => Some(device.as_ref().clone()),
            _ => None,
        })
        .collect()
}
fn failed<T>() -> Metadata<T> {
    Metadata::Failed(input::failure())
}

#[test]
fn several_interfaces_of_one_device_form_one_keyboard() {
    let mut runtime = runtime();
    apply(&mut runtime, vec![keyboard(PATH, 0)]);
    assert_eq!(runtime.topology().keyboards().count(), 1);
    let physical = published(&runtime)[0].physical.unwrap();
    assert_eq!(runtime.topology().interfaces(physical).count(), 3);
    let collections: Vec<_> = runtime
        .topology()
        .endpoints(physical)
        .map(|endpoint| endpoint.hid().len())
        .collect();
    // Two collections share one node and therefore one endpoint.
    assert_eq!(collections, [0, 1, 2]);
    assert_eq!(runtime.topology().components(physical).count(), 0);
}

#[test]
fn identical_keyboards_stay_separate() {
    let mut runtime = runtime();
    apply(
        &mut runtime,
        vec![keyboard("/sys/usb/1", 0), keyboard("/sys/usb/2", 1)],
    );
    assert_eq!(runtime.topology().keyboards().count(), 2);
}

#[test]
fn unknown_ambiguous_and_bootloader_devices_are_published_without_a_keyboard() {
    let mut runtime = runtime();
    let mut ambiguous = device("/sys/usb/2", (0xfffe, 1), 1);
    ambiguous.identification = Identification::Ambiguous(vec!["a".into(), "b".into()]);
    let mut bootloader = keyboard("/sys/usb/3", 2);
    bootloader.mode = Some(DeviceMode::Bootloader);
    apply(
        &mut runtime,
        vec![device("/sys/usb/1", (0xfffe, 1), 0), ambiguous, bootloader],
    );
    assert_eq!(published(&runtime).len(), 3);
    assert_eq!(runtime.topology().keyboards().count(), 0);
}

#[test]
fn unplugging_retires_the_keyboard_and_reconnecting_creates_a_new_one() {
    let mut runtime = runtime();
    apply(&mut runtime, vec![keyboard(PATH, 0)]);
    let first = published(&runtime).remove(0);
    apply(&mut runtime, vec![]);
    assert!(published(&runtime).is_empty());
    assert_eq!(runtime.topology().keyboards().count(), 0);
    apply(&mut runtime, vec![keyboard(PATH, 0)]);
    let second = published(&runtime).remove(0);
    assert_ne!(first.id, second.id);
    assert_ne!(first.physical, second.physical);
}

#[test]
fn a_reconnection_between_two_scans_is_not_mistaken_for_the_same_attachment() {
    let mut runtime = runtime();
    apply(&mut runtime, vec![keyboard(PATH, 0)]);
    let first = published(&runtime).remove(0);
    let mut replaced = keyboard(PATH, 0);
    replaced.incarnation.as_mut().unwrap().inode = 2;
    apply(&mut runtime, vec![replaced]);
    let second = published(&runtime).remove(0);
    assert_ne!(first.id, second.id);
    assert_ne!(first.physical, second.physical);
    assert_eq!(runtime.topology().keyboards().count(), 1);
}

#[test]
fn an_incomplete_scan_removes_nothing_and_reports_degraded_discovery() {
    let mut runtime = runtime();
    apply(&mut runtime, vec![keyboard(PATH, 0)]);
    let before = published(&runtime);
    apply_scan(
        &mut runtime,
        Scan {
            devices: vec![],
            complete: false,
            problems: vec![input::failure()],
        },
    );
    assert_eq!(published(&runtime), before);
    assert!(matches!(
        runtime.reader().snapshot().unwrap().records[&RecordKey::HardwareDiscovery].as_ref(),
        StateRecord::HardwareDiscovery(DiscoveryStatus {
            inventory: InventoryStatus::Degraded(_),
            ..
        })
    ));
}

#[test]
fn an_unchanged_scan_keeps_the_keyboard_and_publishes_nothing() {
    let mut runtime = runtime();
    apply(&mut runtime, vec![keyboard(PATH, 0)]);
    let now = runtime.now();
    let outcome = runtime
        .apply_hardware_scan(scan(vec![keyboard(PATH, 0)]), MonitorStatus::Watching, now)
        .unwrap();
    assert!(outcome.commit.is_none());
}

#[test]
fn a_late_device_node_replaces_the_endpoints_but_an_access_change_does_not() {
    let mut runtime = runtime();
    let mut partial = keyboard(PATH, 0);
    partial.interfaces[2].channels.clear();
    apply(&mut runtime, vec![partial]);
    let partial = published(&runtime)[0].physical;
    apply(&mut runtime, vec![keyboard(PATH, 0)]);
    let complete = published(&runtime)[0].physical;
    assert_ne!(partial, complete);
    assert_eq!(runtime.topology().endpoints(complete.unwrap()).count(), 3);
    let mut denied = keyboard(PATH, 0);
    denied.interfaces[2].channels[0].access = ChannelAccess::Denied;
    apply(&mut runtime, vec![denied]);
    let published = published(&runtime).remove(0);
    assert_eq!(published.physical, complete);
    assert_eq!(
        published.descriptor.interfaces[2].channels[0].access,
        ChannelAccess::Denied
    );
}

#[test]
fn temporarily_unreadable_metadata_does_not_retire_the_keyboard() {
    let mut runtime = runtime();
    apply(&mut runtime, vec![keyboard(PATH, 0)]);
    let physical = published(&runtime)[0].physical;
    let mut unreadable = device(PATH, (0xfffe, 1), 0);
    unreadable.usb = failed();
    unreadable.interfaces[1].channels[0].collections = failed();
    for devices in [vec![unreadable], vec![keyboard(PATH, 0)]] {
        apply(&mut runtime, devices);
        assert_eq!(published(&runtime)[0].physical, physical);
    }
}

#[test]
fn inconsistent_interfaces_degrade_one_device_without_blocking_the_others() {
    let mut runtime = runtime();
    let mut duplicate = keyboard("/sys/usb/1", 0);
    duplicate.interfaces[1].number = Metadata::Known(0);
    apply(&mut runtime, vec![duplicate, keyboard("/sys/usb/2", 1)]);
    assert_eq!(published(&runtime).len(), 2);
    assert_eq!(runtime.topology().keyboards().count(), 1);
}

#[test]
fn duplicate_device_keys_are_rejected_before_anything_changes() {
    let mut runtime = runtime();
    let now = runtime.now();
    let error = runtime
        .apply_hardware_scan(
            scan(vec![keyboard(PATH, 0), keyboard(PATH, 1)]),
            MonitorStatus::Watching,
            now,
        )
        .unwrap_err();
    assert!(matches!(error, RuntimeError::Hardware(_)));
    assert!(published(&runtime).is_empty());
    assert_eq!(runtime.topology().keyboards().count(), 0);
}

#[test]
fn an_input_group_is_linked_only_to_the_keyboard_at_the_same_live_usb_device() {
    let linked = |change: fn(&mut HardwareDescriptor)| {
        let mut runtime = runtime();
        let now = runtime.now();
        runtime
            .apply_input_scan(input::scan(), MonitorStatus::Watching, now)
            .unwrap();
        let mut hardware = keyboard(PATH, 0);
        change(&mut hardware);
        apply(&mut runtime, vec![hardware]);
        let physical = |runtime: &Runtime| {
            runtime
                .reader()
                .snapshot()
                .unwrap()
                .records
                .values()
                .find_map(|record| match record.as_ref() {
                    StateRecord::InputDevice(group) => Some(group.physical),
                    _ => None,
                })
                .unwrap()
        };
        let linked = physical(&runtime).is_some();
        // Removing the hardware must also remove the link, in the same commit.
        apply(&mut runtime, vec![]);
        assert_eq!(physical(&runtime), None);
        linked
    };
    assert!(linked(|_| {}));
    assert!(!linked(
        |device| device.key = DiscoveryKey("/sys/usb/9".into())
    ));
    assert!(!linked(|device| device
        .incarnation
        .as_mut()
        .unwrap()
        .inode = 9));
    assert!(!linked(|device| device.usb = Metadata::Known(UsbIds {
        vendor: 1,
        product: 1
    })));
}
