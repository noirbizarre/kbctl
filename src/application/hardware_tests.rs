//! Hotplug and CLI views of USB/HID hardware, from a scripted source to the rendered document.
use super::*;
use crate::{
    error::Error,
    model::{
        hardware::{self, ChannelAccess},
        input::{DiscoveryKey, MonitorStatus, Problem, Scan},
    },
    output::{self, HumanOptions},
    test_support::{
        clock::ManualClock,
        hardware::{device, scan as hardware_scan},
        input::scan as input_scan,
    },
};
use serde_json::Value;
use std::{cell::RefCell, rc::Rc};

const DEFY: (u16, u16) = (0x35ef, 0x0012);

struct NoOpener;
struct NoLease;
impl indicators::Lease for NoLease {
    fn mode(&self) -> indicators::Mode {
        unreachable!()
    }
    fn snapshot(&mut self) -> std::result::Result<indicators::Snapshot, indicators::AccessError> {
        unreachable!()
    }
    fn drain(
        &mut self,
        _: usize,
    ) -> std::result::Result<indicators::Drain, indicators::AccessError> {
        unreachable!()
    }
    fn downgrade(&mut self, _: indicators::Fallback) {}
}
impl Opener for NoOpener {
    type Lease = NoLease;
    fn open(
        &mut self,
        _: &crate::model::input::InputEndpoint,
    ) -> std::result::Result<NoLease, indicators::AccessError> {
        panic!("hardware discovery must not open an endpoint")
    }
}

#[derive(Clone)]
struct Bus {
    inputs: Rc<RefCell<Scan>>,
    hardware: Rc<RefCell<hardware::Scan>>,
    changed: Rc<RefCell<bool>>,
}
impl Source for Bus {
    fn start_monitor(&mut self) -> std::result::Result<(), Problem> {
        Ok(())
    }
    fn drain(&mut self, _: usize) -> std::result::Result<input::Drain, Problem> {
        Ok(input::Drain {
            changed: self.changed.replace(false),
            pending: false,
        })
    }
    fn scan(&mut self) -> Scan {
        self.inputs.borrow().clone()
    }
    fn scan_hardware(&mut self) -> Option<hardware::Scan> {
        Some(self.hardware.borrow().clone())
    }
}
struct Fixture {
    bus: Bus,
    app: Application<Bus, NoOpener>,
}
impl Fixture {
    fn new(inputs: Scan, devices: Vec<hardware::HardwareDescriptor>) -> Self {
        let bus = Bus {
            inputs: Rc::new(RefCell::new(inputs)),
            hardware: Rc::new(RefCell::new(hardware_scan(devices))),
            changed: Rc::new(RefCell::new(false)),
        };
        let mut app = Application::new(
            bus.clone(),
            None,
            crate::registry::builtin::registry().unwrap(),
            Arc::new(ManualClock::new()),
        )
        .unwrap();
        app.initialize(&Operation::Devices).unwrap();
        Self { bus, app }
    }
    fn plug(&mut self, devices: Vec<hardware::HardwareDescriptor>) {
        self.bus.hardware.borrow_mut().devices = devices;
        *self.bus.changed.borrow_mut() = true;
        self.app.step(&[]).unwrap();
    }
    fn document(&self, operation: &Operation) -> Result<Document> {
        Document::view(
            operation,
            "snapshot",
            &self.app.runtime.reader().snapshot().unwrap(),
            &self.app.notices,
        )
    }
    fn json(&self, operation: &Operation) -> Value {
        serde_json::to_value(self.document(operation).unwrap()).unwrap()["data"].clone()
    }
    fn human(&self, operation: &Operation) -> String {
        let mut bytes = vec![];
        output::human(
            &mut bytes,
            &self.document(operation).unwrap(),
            HumanOptions {
                detail: false,
                width: 200,
                color: false,
            },
        )
        .unwrap();
        String::from_utf8(bytes).unwrap()
    }
}
fn no_inputs() -> Scan {
    Scan {
        groups: vec![],
        endpoints: vec![],
        complete: true,
        problems: vec![],
    }
}

#[test]
fn a_hotplug_event_lists_a_new_keyboard_and_forgets_it_after_removal() {
    let mut fixture = Fixture::new(no_inputs(), vec![]);
    assert!(
        fixture
            .human(&Operation::Devices)
            .contains("No keyboards found")
    );
    fixture.plug(vec![device("/sys/usb/defy", DEFY, 0)]);
    let list = fixture.human(&Operation::Devices);
    assert!(list.contains("Keyboards without an input device"));
    assert!(list.contains("Dygma Defy wireless"));
    assert!(!list.contains("No keyboards found"));
    let json = fixture.json(&Operation::Devices);
    assert_eq!(json["hardware"][0]["identification"]["state"], "identified");
    assert!(json["hardware"][0]["keyboard_id"].is_string());
    assert_eq!(
        fixture.json(&Operation::Status)["management"]["keyboard_count"],
        1
    );
    fixture.plug(vec![]);
    assert_eq!(
        fixture.json(&Operation::Devices)["hardware"],
        serde_json::json!([])
    );
}

#[test]
fn unknown_hardware_is_listed_only_on_request_and_can_be_inspected_by_node() {
    let fixture = Fixture::new(
        no_inputs(),
        vec![device("/sys/usb/unknown", (0xfffe, 0xfffe), 0)],
    );
    assert!(
        !fixture
            .human(&Operation::Devices)
            .contains("Synthetic hardware")
    );
    assert!(
        fixture
            .human(&Operation::AllDevices)
            .contains("Other USB and HID hardware")
    );
    let inspect = Operation::Inspect("/dev/hidraw1".into());
    let json = fixture.json(&inspect);
    assert_eq!(json["device"], Value::Null);
    assert_eq!(json["hardware"]["keyboard_id"], Value::Null);
    assert_eq!(json["inventory"]["scope"], "selected_device");
    assert_eq!(
        json["hardware"]["interfaces"][2]["channels"][0]["collections"]["value"][1],
        serde_json::json!({"usage_page": 0xff00, "usage": 1})
    );
    let human = fixture.human(&inspect);
    assert!(human.contains("000c:0001, ff00:0001"));
    assert!(human.contains("no registry definition matches"));
}

#[test]
fn hubs_are_in_the_json_inventory_but_not_in_the_human_list() {
    let mut hub = device("/sys/usb/hub", (1, 1), 0);
    hub.class = crate::model::input::Metadata::Known(9);
    let fixture = Fixture::new(no_inputs(), vec![hub]);
    assert_eq!(
        fixture.json(&Operation::AllDevices)["hardware"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert!(
        !fixture
            .human(&Operation::AllDevices)
            .contains("Synthetic hardware")
    );
}

#[test]
fn a_denied_node_keeps_the_keyboard_listed_and_explains_how_to_get_access() {
    let mut defy = device("/sys/usb/defy", DEFY, 0);
    defy.interfaces[0].channels[0].access = ChannelAccess::Denied;
    let fixture = Fixture::new(no_inputs(), vec![defy]);
    let list = fixture.human(&Operation::Devices);
    assert!(list.contains("Dygma Defy wireless"));
    assert!(list.contains("No permission to open some interfaces"));
    let json = fixture.json(&Operation::Devices);
    // A permission state must not look like a discovery failure.
    assert_eq!(json["problems"], serde_json::json!([]));
    assert_eq!(json["hardware_discovery"]["inventory"]["state"], "current");
    let access = &json["hardware"][0]["interfaces"][0]["channels"][0]["access"];
    assert_eq!(access["state"], "denied");
    assert_eq!(access["problem"]["code"], "kbctl::hardware::access_denied");
    let inspect = fixture.human(&Operation::Inspect("/dev/ttyACM0".into()));
    assert!(inspect.contains("Recovery"));
    assert!(inspect.contains("uaccess"));
    assert!(inspect.contains("research only"));
}

#[test]
fn a_node_of_a_keyboard_with_inputs_opens_the_complete_device_view() {
    let inputs = input_scan();
    let path = inputs.groups[0].key.0.clone();
    let fixture = Fixture::new(inputs, vec![device(path.to_str().unwrap(), (0xfffe, 1), 0)]);
    let json = fixture.json(&Operation::Inspect("/dev/hidraw0".into()));
    assert_eq!(json["device"]["hardware_id"], json["hardware"]["id"]);
    assert_eq!(json["hardware"]["input_device_id"], json["device"]["id"]);
    // Hardware appears under its input device only, not a second time in the list.
    assert!(
        !fixture
            .human(&Operation::AllDevices)
            .contains("Other USB and HID hardware")
    );
}

#[test]
fn a_shared_serial_is_ambiguous_and_the_attachment_selector_still_works() {
    let mut first = device("/sys/usb/1", DEFY, 0);
    first.serial = crate::model::input::Metadata::Known("same".into());
    let mut second = first.clone();
    second.key = DiscoveryKey("/sys/usb/2".into());
    let fixture = Fixture::new(no_inputs(), vec![first, second]);
    let json = fixture.json(&Operation::Devices);
    let selector = &json["hardware"][0]["selector"];
    assert_eq!(selector["ambiguous"], true);
    assert!(matches!(
        fixture.document(&Operation::Inspect(selector["id"].as_str().unwrap().into())),
        Err(Error::Selection { matches: 2, .. })
    ));
    let inspected = fixture.json(&Operation::Inspect(
        selector["fallback"].as_str().unwrap().into(),
    ));
    assert_eq!(inspected["hardware"]["syspath"], "/sys/usb/1");
}

#[test]
fn a_failed_hardware_scan_keeps_known_keyboards_and_says_the_list_may_be_incomplete() {
    let mut fixture = Fixture::new(no_inputs(), vec![device("/sys/usb/defy", DEFY, 0)]);
    fixture.bus.hardware.borrow_mut().complete = false;
    fixture
        .bus
        .hardware
        .borrow_mut()
        .problems
        .push(crate::test_support::input::failure());
    fixture.plug(vec![]);
    let list = fixture.human(&Operation::Devices);
    assert!(list.contains("Hardware discovery: degraded"));
    assert!(list.contains("Dygma Defy wireless"));
    let json = fixture.json(&Operation::Devices);
    assert_eq!(json["discovery"]["inventory"]["state"], "current");
    assert_eq!(json["hardware_discovery"]["inventory"]["state"], "degraded");
    assert!(matches!(
        fixture.app.runtime.reader().snapshot().unwrap().records
            [&crate::model::state::RecordKey::HardwareDiscovery]
            .as_ref(),
        crate::model::state::StateRecord::HardwareDiscovery(status)
            if status.monitor == MonitorStatus::Watching
    ));
}

#[test]
fn indicator_commands_do_not_collect_hardware() {
    for (operation, expected) in [
        (Operation::Devices, true),
        (Operation::Inspect("gmmk-pro".into()), true),
        (Operation::Status, true),
        (Operation::Watch, false),
        (Operation::Indicators { device: None }, false),
    ] {
        assert_eq!(operation.collects_hardware(), expected);
    }
}
