# Host lock control

`kbctl indicator set` is an explicit application operation for setting a scoped host lock. It is separate from
[read-only endpoint indicator observation](host-indicators.md) and future per-device physical LED control (#36).
It does not write EV_LED, sysfs brightness, KDSETLED or XKB indicator-output state.

```sh
kbctl indicator set caps-lock off
kbctl indicator set num-lock on --context wayland --device gmmk-pro
kbctl --json indicator set caps-lock on --context x11
kbctl indicator set num-lock off --context console
```

Names are illustrative: use readable device selectors from `device list` or `device list --all`.

## Contexts and targets

`--context auto` prefers Wayland session/display hints, then X11 DISPLAY, then a checked controlling text console.
A Wayland session with DISPLAY still selects the native feedback adapter, never silent Xwayland fallback. Explicit
`wayland`, `x11` and `console` select their respective mechanisms. An error never causes fallback to another authority.
An explicitly chosen X11 server is only an X11 authority; it does not promise control of its underlying Wayland compositor.

| Context | Mutation | Verification |
|---|---|---|
| Wayland | One lock-key pair through an existing selected evdev endpoint | `kernel_led_feedback` |
| X11 | XKB locked-modifier update on the core logical keyboard | `xkb_locked_modifiers` |
| Console | KDSKBLED logical Caps/Num flags on the active controlling translated text VT | `console_keyboard_flags` |

Wayland target options:

- `--device <selector>` selects an injection-origin input attachment, **not a request to write its physical LED**.
  Canonical/qualified readable handles and legacy evidence aliases use the same catalog resolver as inspection.
- `--endpoint <event-or-sysfs-path>` disambiguates an eligible current endpoint. It must belong to any selected device.
  This path is deliberately transient, never a persistent selector.
- `--seat <name>` chooses physical input-seat metadata. Otherwise XDG_SEAT or one uniquely discovered seat is used.
  ID_SEAT and WL_SEAT enrichment is fallible; missing properties use their documented `seat0`/`default` defaults, while
  failed or malformed properties are not defaults. Conflicting logical-seat associations fail.

These options are rejected for X11/console rather than ignored. Defaults consider recognized typing-keyboard groups;
an explicitly selected positive partial keyboard/keypad is permitted when it has the target key and associated feedback.
Endpoint/seat ambiguity fails with candidates; the implementation never chooses a first device or broadcasts input.

All control access is serialized through the existing per-user ownership guard. A direct `indicator watch` holds that
guard: stop it before an independent control process until daemon-backed routing is implemented. No lockfile deletion,
privilege escalation, access-rule installation, external injector executable or persistent helper is performed.

## Native Wayland input and feedback

The adapter discovers the target using metadata, then opens only its current node write-only, nonblocking, no-follow,
close-on-exec and without acquiring a controlling terminal. Character-device, device-number/sysfs binding and incarnation
checks bracket admission and verification. Seat association is revalidated during the operation. Reading sysfs does not
grant input-write permission; the selected node needs deliberately configured access as the invoking user.

Feedback entries are actual enumerated `inputN::capslock`, `inputN::numlock` or `inputN::scrolllock` LED class devices.
Canonical ancestry must bind each entry to the exact discovered inputN parent, with binary max_brightness and fresh
brightness reads. All mapped relevant feedback on the selected seat must agree, even when --device selects one origin.
The selected origin itself must have associated feedback and advertise the requested key. Unsupported feedback is not
off; failed expected feedback, disagreement, removal or replacement fails instead of silently shrinking the source set.

If feedback already equals the requested value, nothing is injected. Otherwise the adapter checks that the target key
is up and refreshes feedback before sending exactly:

```text
EV_KEY target 1
EV_SYN SYN_REPORT 0
EV_KEY target 0
EV_SYN SYN_REPORT 0
```

The only permitted keys are Caps Lock (58), Num Lock (69) and Scroll Lock (70). Native libc input_event encoding is used.
No uinput device is created: the compositor receives events through the existing keyboard, avoiding fresh virtual-keyboard
admission and initial-lock-state problems. No input grab is acquired and no key-event stream is read.

Held-key preflight uses the minimum native-word-aligned EVIOCGKEY bitmap prefix containing the target. That ioctl cannot
query an isolated bit: other current-state bits can be incidentally present in a temporary buffer, which is immediately
reduced to the target Boolean and cleared/discarded without logging or retention. This explicit control preflight is
separate from the existing observer, whose no-key-state-query and filtered-read contracts remain unchanged.

There is no atomic “inject only if still up” operation: concurrent physical target-key use can race after preflight.
An observed-held key is rejected rather than normalized with a synthetic release. A complete pair is one short write;
partial or ambiguous submission may attempt **release completion only**, never replay the press. Failure reports whether
submission was possible and whether release completion failed. Cancellation runs this bounded cleanup rather than leaving
an intentionally interrupted synthetic press unreleased.

The service waits up to its one-second feedback polling deadline, sampling at ten-millisecond intervals; synchronous OS
operations are not claimed to have strict wall-clock deadlines. Lack of convergence fails. Remapped keys, grabs,
inhibited devices, external input and per-keyboard compositor state can prevent the intended outcome; the error does not
guess the cause or retry a toggle.

**Verification is kernel indicator feedback**, not optical illumination, hardware acknowledgement or a general Wayland
global-state query. A compositor may keep independent per-keyboard XKB states; LED agreement alone does not prove they
remain synchronized after later physical input. Receipts explicitly expose the target, feedback paths and verification
kind. No LED write is used to manufacture a successful result.

## X11 and console semantics

X11 uses normal DISPLAY authentication and a pure Rust XKB connection. It validates real modifier bindings from server
names/maps, not fixed NumLock/ScrollLock Mod2/Mod3 guesses. Missing, multibit, shared or repurposed mappings are unsupported.
Caps uses a corroborated standard locked Lock binding; Num/Scroll use unambiguous named virtual-modifier mappings.
Only the target lock mask is updated; latched/depressed modifiers and layout group are not changed. Readback uses
GetState.locked_mods, not indicator state. Core-device/keymap changes are detected around the operation where observable;
concurrent changes cannot be made into a cross-client transaction. Reply waits have bounded polling/cancellation, while
OS connection setup is not given a fictitious hard deadline. No keymap or physical LED is rewritten.

Console control uses the caller's active controlling VT, not an arbitrary accessible terminal. PTYs, inactive VTs,
graphics mode and raw/medium-raw/off keyboard modes are rejected. KD_TEXT plus K_XLATE/K_UNICODE is required.
KDGKBLED/KDSKBLED access logical flags and preserve the other current flags and all default bits (0x70). Read/modify/write
can race with external activity; no blind old-byte rollback is attempted. Console Scroll Lock is unsupported because
writing its flag does not implement pause/resume flow control.

## Results, errors and tests

Success produces a schema-v1 `indicator.set` document with `event: "result"` and receipt data: scope/authority, lock,
requested/before/observed booleans, `mutation` (`not_sent` or `submitted`) and outcome (`already_set` or `verified`).
The scope records verification kind, optional device/endpoint/seat and feedback provenance. This is an operation receipt,
not a normalized snapshot: it has no fabricated cursor/time_domain and does not overwrite every observed endpoint.
Human output reports the same result concisely; --verbose adds provenance. JSON presentation remains console-json's policy.

An unfulfilled set exits 1, including unsupported or permission failures. Syntax errors exit 2. Control errors add typed
`details` with kind, selected context/verification when known, request, last observation, mutation status and release flags.
`possible` means input may already have had an effect: inspect current state before retrying. A failed control pipe/socket
is an operation failure, unlike an output consumer closing stdout. Output failure never rolls host state back.

Normal tests use fake controllers, clocks, native kernels/XKB I/O and temporary sysfs-like trees. They never open physical
input/console nodes or connect to the live desktop. Hardware qualification is opt-in: repeated independent on/off calls,
physical toggles and typing between calls, held-key rejection, multiple keyboards, keymap changes and removal must be
tested on each intended environment before claiming physical interoperability.

References: [Linux evdev](https://github.com/torvalds/linux/blob/v6.12/drivers/input/evdev.c),
[input LED feedback](https://github.com/torvalds/linux/blob/v6.12/drivers/input/input-leds.c),
[console ioctls](https://man7.org/linux/man-pages/man2/ioctl_kd.2.html),
[XKB logical modifiers](https://www.x.org/releases/current/doc/libX11/XKB/xkblib.html), and the
[sysfs/toggle discussion](https://forum.manjaro.org/t/know-and-change-caps-lock-status-under-wayland/162133).
