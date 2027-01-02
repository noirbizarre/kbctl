# USB and HID hardware discovery

`kbctl device list` and `kbctl device inspect` show the USB and HID hardware that keyboard management needs, next to the
input devices from [input discovery](input-discovery.md). A user can check which interfaces a keyboard exposes, whether
they have permission to use them, and why KBCTL recognized the model. This implements
[issue #14](https://github.com/noirbizarre/kbctl/issues/14).

Discovery reads sysfs metadata only. It never opens `/dev/hidraw*` or `/dev/ttyACM*`: opening a serial port can change
its control lines, and some devices reset when that happens. Opening a node is left to the first backend that needs it.

## What is discovered

| Source | Recorded metadata |
|---|---|
| `/sys/bus/usb/devices` | USB vendor and product IDs, class, manufacturer, product, advertised serial, interfaces |
| `/sys/class/hidraw` | Device node, top-level HID collections (usage page and usage), HID bus identifiers |
| `/sys/class/tty` (`ttyACM*`) | Device node of USB serial ports; the Defy and Naya Create references use USB serial |

- All interfaces and nodes of one USB device belong to one hardware record.
- One `hidraw` node can carry several top-level collections. They stay on one endpoint, so two backends cannot each
  receive the same node. A registry selector must find its usage page and usage in the same collection.
- HID devices without a USB parent, such as Bluetooth and I2C devices, have their own record. Their USB IDs are missing,
  so a USB definition in the registry cannot match them, and a Bluetooth device does not inherit the IDs of its radio.
- Serial ports other than `ttyACM*` are not collected.

## From hardware to keyboards

Most USB and HID devices are not programmable keyboards. Hardware records are therefore separate from the
[keyboard topology](architecture/model.md):

| Registry result | In the hardware inventory | Logical keyboard |
|---|---|---|
| One runtime definition matches | Yes | Created, with every interface and node of the device |
| One bootloader definition matches | Yes | None |
| Several definitions match | Yes, with every candidate | None |
| No definition matches | Yes | None |

Identification does not enable management: every current protocol reference is research-only. Two identical keyboards
stay two keyboards, and split halves are not paired. The components that the registry expects are not reported as present.

An input group is associated with a keyboard when both scans found the same live USB device in sysfs. Equal names, USB IDs
or serials are not enough.

## Hotplug

One udev monitor covers the `input`, `usb`, `hidraw` and `tty` subsystems. An event only requests a new scan; the scan
decides what changed. A scan also runs every 30 seconds to recover from missed events.

- A removed device retires its keyboard. A reconnected device gets new runtime IDs, even at the same port.
- If a device node appears or changes, the keyboard is replaced, because its previous endpoints are no longer valid.
- If a scan is incomplete, nothing is removed and hardware discovery is reported as degraded.
- If metadata of an attached device cannot be read for a while, its keyboard is kept.
- Indicator commands do not collect hardware and do not react to unrelated USB events.

## Access and permissions

For each node, discovery asks the kernel whether the current user may read and write it, without opening it.

| State | Meaning |
|---|---|
| `accessible` | The current user may read and write the node |
| `denied` | The node exists, but the current user may not use it |
| `node_missing` | The kernel advertises the node, but it does not exist, for example inside a container |
| `unknown` | The check failed for another reason; the OS error code is included when available |

The result is advisory. Permission can change, and another program can hold the node, so a backend must check again when
it opens the node. Denied access is not a discovery failure: the device stays listed and `problems` stays empty.
`device inspect` shows `kbctl::hardware::access_denied` with the correction.

To grant access, an administrator adds a udev rule that matches the vendor and product IDs of the device and gives access
to the active user (`uaccess`) or to a dedicated group. Do not run KBCTL as root or make nodes world-writable. See
[ADR 0005](architecture/adrs/0005-linux-device-access.md) for the access policy. KBCTL does not provide rules yet.

## Implementation and tests

| Module | Responsibility |
|---|---|
| [`model/hardware.rs`](../src/model/hardware.rs) | Platform-independent records |
| [`hardware/`](../src/hardware/mod.rs) | Registry identification and the bounded HID report descriptor parser |
| [`platform/linux/hardware.rs`](../src/platform/linux/hardware.rs) | Sysfs collection and the permission check |
| [`runtime/hardware.rs`](../src/runtime/hardware.rs) | Inventory replacement and keyboard admission, in one commit |

Tests use synthetic records, a temporary sysfs-like directory and an injected permission check. They need no keyboard, no
device permission and no running udev:

```sh
mise run test -p kbctl -E 'test(hardware)'
```
