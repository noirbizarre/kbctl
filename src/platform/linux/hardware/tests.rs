use super::{super::input::SystemMetadata, *};
use std::{cell::RefCell, fs, os::unix::fs::symlink};
use tempfile::TempDir;

const KEYBOARD: &[u8] = &[0x05, 0x01, 0x09, 0x06, 0xa1, 0x01, 0xc0];
const VENDOR: &[u8] = &[
    0x05, 0x0c, 0x09, 0x01, 0xa1, 0x01, 0xc0, 0x06, 0x00, 0xff, 0x09, 0x01, 0xa1, 0x01, 0xc0,
];

/// A temporary directory with the parts of sysfs that discovery reads.
struct Tree {
    _directory: TempDir,
    sys: PathBuf,
}
impl Tree {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        // Discovery compares canonical paths, and the temporary directory may itself be a link.
        let sys = fs::canonicalize(directory.path()).unwrap();
        for path in ["bus/usb/devices", "class/hidraw", "class/tty", "devices"] {
            fs::create_dir_all(sys.join(path)).unwrap();
        }
        Self {
            _directory: directory,
            sys,
        }
    }
    fn write(&self, path: &str, value: impl AsRef<[u8]>) {
        let path = self.sys.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, value).unwrap();
    }
    fn usb(&self, name: &str, interfaces: u8) {
        let root = format!("devices/{name}");
        for (file, value) in [
            ("uevent", "DEVTYPE=usb_device\n"),
            ("idVendor", "35ef\n"),
            ("idProduct", "0012\n"),
            ("bDeviceClass", "ef\n"),
            ("product", "Synthetic\n"),
            ("serial", " Serial \n"),
        ] {
            self.write(&format!("{root}/{file}"), value);
        }
        symlink(
            self.sys.join("bus/usb"),
            self.sys.join(&root).join("subsystem"),
        )
        .unwrap();
        for number in 0..interfaces {
            let interface = format!("{root}/{name}:1.{number}");
            self.write(
                &format!("{interface}/bInterfaceNumber"),
                format!("{number:02x}\n"),
            );
            self.write(&format!("{interface}/bInterfaceClass"), "03\n");
            // The kernel also links interfaces here; they must not become devices.
            self.link(&interface, &format!("bus/usb/devices/{name}:1.{number}"));
        }
        self.link(&root, &format!("bus/usb/devices/{name}"));
    }
    fn link(&self, target: &str, link: &str) {
        symlink(self.sys.join(target), self.sys.join(link)).unwrap();
    }
    fn hidraw(&self, parent: &str, bus: u16, index: u8, descriptor: &[u8]) {
        let hid = format!("{parent}/{bus:04X}:35EF:0012.000{index}");
        self.write(
            &format!("{hid}/uevent"),
            format!("HID_ID={bus:04X}:000035EF:00000012\nHID_NAME=Synthetic HID\n"),
        );
        self.write(&format!("{hid}/report_descriptor"), descriptor);
        let node = format!("{hid}/hidraw/hidraw{index}");
        self.write(
            &format!("{node}/uevent"),
            format!("DEVNAME=hidraw{index}\n"),
        );
        self.link(&node, &format!("class/hidraw/hidraw{index}"));
    }
    fn serial(&self, parent: &str, name: &str) {
        let node = format!("{parent}/tty/{name}");
        self.write(&format!("{node}/uevent"), format!("DEVNAME={name}\n"));
        self.link(&node, &format!("class/tty/{name}"));
    }
    fn scan(&self) -> Scan {
        self.scan_with(|_| Ok(()))
    }
    fn scan_with(&self, probe: impl Fn(&Path) -> io::Result<()>) -> Scan {
        Collector::new(SystemMetadata, self.sys.clone(), probe).scan()
    }
}

#[test]
fn every_interface_and_node_is_grouped_under_its_usb_device() {
    let tree = Tree::new();
    tree.usb("1-1", 3);
    tree.serial("devices/1-1/1-1:1.0", "ttyACM0");
    tree.hidraw("devices/1-1/1-1:1.1", 3, 0, KEYBOARD);
    tree.hidraw("devices/1-1/1-1:1.2", 3, 1, VENDOR);
    // Virtual consoles share the tty class but are not USB hardware.
    tree.serial("devices/virtual", "tty1");
    let scan = tree.scan();
    assert!(scan.complete);
    assert_eq!(scan.problems, []);
    assert_eq!(scan.devices.len(), 1);
    let device = &scan.devices[0];
    assert_eq!(
        device.usb,
        Metadata::Known(UsbIds {
            vendor: 0x35ef,
            product: 0x0012
        })
    );
    // Serial matching is exact, so surrounding spaces must survive.
    assert_eq!(device.serial, Metadata::Known(" Serial ".into()));
    assert_eq!(device.manufacturer, Metadata::Missing);
    let nodes: Vec<_> = device
        .interfaces
        .iter()
        .map(|interface| {
            (
                *interface.number.known().unwrap(),
                interface.channels[0]
                    .devnode
                    .known()
                    .unwrap()
                    .to_str()
                    .unwrap(),
            )
        })
        .collect();
    assert_eq!(
        nodes,
        [
            (0, "/dev/ttyACM0"),
            (1, "/dev/hidraw0"),
            (2, "/dev/hidraw1")
        ]
    );
    assert_eq!(
        device.interfaces[2].channels[0]
            .collections
            .known()
            .unwrap()
            .iter()
            .map(|hid| (hid.usage_page, hid.usage))
            .collect::<Vec<_>>(),
        [(Some(0x0c), Some(1)), (Some(0xff00), Some(1))]
    );
}

#[test]
fn a_bluetooth_keyboard_does_not_inherit_the_usb_ids_of_its_radio() {
    let tree = Tree::new();
    tree.usb("1-1", 1);
    tree.hidraw("devices/1-1/1-1:1.0/bluetooth", 5, 0, KEYBOARD);
    let scan = tree.scan();
    assert!(scan.complete);
    assert_eq!(scan.devices.len(), 2);
    assert_eq!(scan.devices[0].channels().count(), 0);
    let keyboard = &scan.devices[1];
    assert_eq!(keyboard.usb, Metadata::Missing);
    assert_eq!(keyboard.hid.as_ref().unwrap().bus, 5);
    assert_eq!(keyboard.channels().count(), 1);
}

#[test]
fn access_results_are_states_and_never_hide_a_device_or_degrade_discovery() {
    let tree = Tree::new();
    tree.usb("1-1", 1);
    tree.hidraw("devices/1-1/1-1:1.0", 3, 0, KEYBOARD);
    for (code, expected) in [
        (None, ChannelAccess::Accessible),
        (Some(1), ChannelAccess::Denied),
        (Some(13), ChannelAccess::Denied),
        (Some(2), ChannelAccess::NodeMissing),
        (Some(5), ChannelAccess::Unknown { os_code: Some(5) }),
    ] {
        let probed = RefCell::new(vec![]);
        let scan = tree.scan_with(|path| {
            probed.borrow_mut().push(path.to_path_buf());
            code.map_or(Ok(()), |code| Err(io::Error::from_raw_os_error(code)))
        });
        assert!(scan.complete);
        assert_eq!(scan.problems, []);
        assert_eq!(scan.devices[0].channels().next().unwrap().access, expected);
        assert_eq!(*probed.borrow(), [PathBuf::from("/dev/hidraw0")]);
    }
}

#[test]
fn the_access_probe_does_not_open_the_node() {
    let directory = tempfile::tempdir().unwrap();
    let fifo = directory.path().join("node");
    nix::unistd::mkfifo(&fifo, nix::sys::stat::Mode::S_IRWXU).unwrap();
    // Opening a FIFO for reading without a writer would block this test forever.
    probe(&fifo).unwrap();
    assert_eq!(
        probe(&directory.path().join("absent")).unwrap_err().kind(),
        io::ErrorKind::NotFound
    );
}

#[test]
fn a_malformed_report_descriptor_keeps_its_interface_and_names_the_file() {
    let tree = Tree::new();
    tree.usb("1-1", 1);
    tree.hidraw("devices/1-1/1-1:1.0", 3, 0, &[0xa1]);
    let scan = tree.scan();
    assert!(scan.complete);
    assert!(matches!(
        scan.devices[0].channels().next().unwrap().collections,
        Metadata::Failed(_)
    ));
    assert_eq!(scan.problems.len(), 1);
    assert!(scan.problems[0].path.ends_with("report_descriptor"));
}

#[test]
fn undecodable_hid_names_do_not_hide_other_devices() {
    let tree = Tree::new();
    tree.hidraw("devices/i2c", 0x18, 0, KEYBOARD);
    tree.write(
        "devices/i2c/0018:35EF:0012.0000/uevent",
        b"HID_ID=0018:000035EF:00000012\nHID_NAME=\xff\xfe\n",
    );
    let scan = tree.scan();
    assert!(scan.complete);
    assert_eq!(scan.devices.len(), 1);
}

#[test]
fn a_kernel_without_hidraw_is_reported_without_hiding_usb_devices() {
    let tree = Tree::new();
    tree.usb("1-1", 1);
    fs::remove_dir(tree.sys.join("class/hidraw")).unwrap();
    let scan = tree.scan();
    assert!(scan.complete);
    assert_eq!(scan.devices.len(), 1);
    assert_eq!(scan.problems.len(), 1);
}

#[test]
fn a_node_that_disappears_during_the_scan_makes_membership_incomplete() {
    let tree = Tree::new();
    tree.usb("1-1", 1);
    tree.link("devices/gone", "class/hidraw/hidraw7");
    let scan = tree.scan();
    assert!(!scan.complete);
    assert_eq!(scan.devices.len(), 1);
}

#[test]
fn a_node_attached_after_bus_enumeration_requests_another_scan() {
    let tree = Tree::new();
    tree.usb("1-1", 1);
    tree.hidraw("devices/1-1/1-1:1.0", 3, 0, KEYBOARD);
    fs::remove_file(tree.sys.join("bus/usb/devices/1-1")).unwrap();
    let scan = tree.scan();
    assert!(!scan.complete);
    assert_eq!(scan.problems[0].kind, ProblemKind::Race);
}
