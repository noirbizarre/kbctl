# Architecture

KBCTL is a unified control plane for programmable keyboards. Its initial focus is discovery and status:
which keyboards and components are present, whether they are accessible, and what state their existing firmware
can safely report. Firmware, battery and active runtime state are optional observations, not universal promises.

**Implementation status:** these decisions define the target architecture for [issue #4][issue]. The private
[in-memory domain model](model.md) implements physical/logical topology, identity evidence and attachment-freshness
primitives for issue #5.
Issue #6 adds [operation-level capability reports and an in-memory refresh cache](capabilities.md), including
firmware/protocol evidence and topology-enforced invalidation.
Issue #7 adds [executor-neutral backend/transport contracts and shared session lifecycle](backends.md), exercised by
fake protocols with typed battery/firmware observations. Issue #8 adds a [deterministic metadata registry](registry.md)
and source-backed target identifiers, with real protocol references remaining research-only. Issue #9 adds
[normalized observed state and the runtime commit service](state.md), with partial fields, explicit freshness,
source/lifecycle reconciliation, snapshots and bounded subscriptions. Hardware-management backends, daemon hosting
and D-Bus API integration remain pending.
Issue #10 adds [reusable hardware-free test support](../backend-testing.md), versioned synthetic replay fixtures and
shared backend conformance groups, with a separate [opt-in hardware-testing convention](../hardware-testing.md).
Issue #11 adds [Linux input metadata discovery](../input-discovery.md), a host-driven hotplug/reconciliation service and
an independent input inventory published through the same runtime.
Issue #12 adds [per-endpoint host indicator collection](../host-indicators.md), filtered evdev notifications with snapshot
fallback, typed per-lock availability, checked opens and the shared per-user ownership guard.
Issue #34 adds the [read-only CLI](../cli.md) and shared application operations, with direct discovery/indicator hosting,
human and versioned JSON output, and orderly watch shutdown.
Issue #35 adds concise terminal views, qualified device selectors and conservative attachment-group indicator summaries,
retaining endpoint facts and detailed inspection.
Issue #38 adds capability-based keyboard/partial/other/unknown classification, qualified internal/external/virtual
metadata, keyboard-first query/collection defaults and complete diagnostic inventory through `device list --all`.
Issue #39 separates readable model handles from display names and technical identity, with shared collision-aware
resolution, qualified aliases and an additive JSON migration path.
Issue #13 adds [explicit host lock control](../host-control.md): native Wayland key input with qualified sysfs feedback,
XKB logical locked modifiers, and guarded console Caps/Num flags, using shared verified application operations.

## Goals and boundaries

- Offer standalone CLI operation and daemon-backed access to the same application behavior and state model.
- Support simple, split and modular devices without equating a physical component with a USB interface.
- Normalize reliable observations while retaining uncertainty and partial failures.
- Begin with Linux discovery, device permissions and a session-bus API; keep domain logic independent of Linux.
- Work with existing firmware and coexist operationally with vendor configuration tools.

Firmware flashing, configuration-tool replacement, layout editing, the future layout engine and graphical overlay
are outside this design. The initial interface is observational: runtime controls may be added later as explicit,
capability-gated operations. There is no raw protocol passthrough or keystroke collection.

Linux is the initial runtime target. Portable core boundaries leave room for other platforms without promising
device or daemon support there. Existing cross-platform build/test scaffolding is not a support claim.

## Responsibilities and dependency direction

```text
CLI rendering and mode selection           Desktop clients
       | direct            | daemon              |
       |                   +---- session D-Bus ---+
       |                                |
       |                      D-Bus adapter / user daemon
       |                                |
       +---------- shared application service ---+
                              |
                 domain state, identity, lifecycle
                              |
                   protocol backend boundary
                              |
                 transport endpoints (HID, serial)
                              |
                    Linux discovery and access
```

| Boundary | Responsibility | Must not own |
|---|---|---|
| CLI | Argument interpretation, mode selection, human/structured rendering, exit status | Protocol decoding or duplicate lifecycle rules |
| User daemon | Foreground process lifetime, ownership, discovery tasks, session-bus export | Additional device privileges or desktop policy |
| Application service | Operations, committed snapshots, event ordering, lifecycle and capability policy | CLI formatting or D-Bus wire types |
| Domain model | Topology, identities, capabilities, partial observations, provenance and state record types | OS handles and vendor packet formats |
| Protocol backend | Recognize supported firmware, select safe queries, decode and normalize observations | Presentation, bus export or global ownership policy |
| Transport | Bounded I/O, endpoint opening/closing, connection errors | Meaning of battery or layers |
| Linux integration | Enumeration/hotplug, node metadata, permissions and attachment handles | Vendor protocol semantics |
| Desktop integration | Consume public status, apply desktop-specific presentation/policy | Direct hardware access through the daemon API |

Dependencies point toward shared behavior, with platform/backend implementations supplied at application startup.
The daemon and direct CLI instantiate the same service. A daemon-backed CLI is a client and opens no hardware.
The core serializes state commits; unrelated hardware I/O can proceed concurrently.

## Single binary, private modules

Remain one Cargo package and one executable. Introduce private modules only as implementation needs them:

```text
src/main.rs           startup, dependency wiring, diagnostic rendering
src/cli.rs            argument types only (also consumed by build.rs)
src/error.rs          typed actionable diagnostics
src/runtime/          controlled topology/state mutation and source lifecycle reconciliation
src/state/            committed snapshots and bounded state subscriptions
src/model/            device/component/capability vocabulary
src/registry/         identification definitions, metadata matching and proposed routes
src/backends/         protocol-specific recognition and queries
src/transport/        HID and serial I/O boundaries
src/platform/linux/   discovery, permissions and ownership locking
src/daemon/           foreground lifetime and D-Bus adaptation
src/test_support/     cfg(test)-only clocks, scripted I/O, device fixtures and conformance
```

This is a boundary sketch, not a requirement to create empty modules. No `lib.rs`, workspace split, external
plugin ABI, async runtime or specific device/D-Bus crate is selected here. Diagnostic codes retain the repository's
`kbctl::<module>::<kind>` convention; errors identify the failed operation and a concrete recovery action.

## Decisions

| ADR | Decision |
|---|---|
| [0001: Execution model](adrs/0001-execution-model.md) | Shared service in a single binary; explicit modes and per-user ownership |
| [0002: Device model](adrs/0002-device-model.md) | Separate logical keyboards, physical devices, interfaces, components, endpoints and capabilities |
| [0003: Session D-Bus API](adrs/0003-session-dbus-api.md) | Versioned object model and typed capability interfaces |
| [0004: State and events](adrs/0004-state-and-events.md) | Revisioned committed state, bounded live delivery and snapshot resynchronization |
| [0005: Linux device access](adrs/0005-linux-device-access.md) | Unprivileged processes, narrowly scoped access and safe status queries |

The [hardware evidence matrix](devices.md) applies these boundaries to GMMK Pro, Defy and Naya Create.
It distinguishes source evidence from proposed mappings and unresolved implementation work.

## Implementation sequence and verification targets

1. Integrate the implemented runtime/state service with actual source collection and scheduling; retain source,
   freshness and snapshot/event consistency guarantees.
2. Implement Linux discovery and direct status for one verified firmware/transport combination. Test permission
   failures, bounded safe probing and reconnects on hardware before advertising that combination as supported.
3. Host the same service in the user daemon, add the versioned session API, and compare direct and remote snapshots.
   Verify startup races, bus-owner changes, slow consumers and restart resynchronization.
4. Extend verified device/firmware coverage; add desktop consumers independently of protocol backends.

These are future implementation checks. In-memory domain tests do not demonstrate hardware compatibility.
The existing systemd user-unit file is a template placeholder; its current command does not start a daemon.

[issue]: https://github.com/noirbizarre/kbctl/issues/4
