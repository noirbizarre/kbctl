use super::*;
use crate::{
    application::Operation,
    model::{time::SystemClock, topology::Topology},
    runtime::Runtime,
    test_support::input::{devices, failure, scan},
};
use std::sync::Arc;

fn document(fixture: Scan, operation: Operation) -> Document {
    let mut runtime = Runtime::new(Topology::default(), Arc::new(SystemClock)).unwrap();
    runtime
        .apply_input_scan(fixture, MonitorStatus::Watching, runtime.now())
        .unwrap();
    Document::view(
        &operation,
        "snapshot",
        &runtime.reader().snapshot().unwrap(),
        &[],
    )
    .unwrap()
}
fn text(document: &Document, detail: bool, width: usize, color: bool) -> String {
    let mut bytes = vec![];
    render(
        &mut bytes,
        document,
        Options {
            detail,
            width,
            color,
        },
    )
    .unwrap();
    String::from_utf8(bytes).unwrap()
}

#[test]
fn ordinary_listing_is_a_handful_of_lines_without_kernel_capability_dumps() {
    let document = document(devices(), Operation::Devices);
    let output = text(&document, false, 140, false);
    assert!(output.starts_with("NAME"));
    assert!(output.lines().count() <= 6);
    assert!(output.contains("Synthetic keyboard"));
    assert!(output.contains("SELECTOR"));
    assert!(output.contains("synthetic-keyboard--"));
    assert!(!output.contains("usb-"));
    assert!(output.contains("/dev/input/event"));
    assert!(!output.contains("/sys/") && !output.contains("Capabilities"));
    insta::assert_snapshot!("concise_device_list", output);
}

#[test]
fn inspect_and_verbose_listing_have_named_diagnostic_sections() {
    let fixture = scan();
    let inspect = document(
        fixture.clone(),
        Operation::Inspect("/dev/input/event0".into()),
    );
    let detail = text(&inspect, false, 100, false);
    for heading in [
        "Identity evidence",
        "Grouping and runtime identity",
        "Kernel identifiers",
        "Capabilities",
        "(selected)",
    ] {
        assert!(detail.contains(heading));
    }
    assert!(detail.contains("not checked by metadata discovery"));
    let list = document(fixture, Operation::Devices);
    assert!(text(&list, true, 100, false).contains("Capabilities"));
    assert!(!text(&list, false, 100, false).contains("Capabilities"));
}

#[test]
fn empty_and_failed_discovery_have_distinct_human_messages() {
    for degraded in [false, true] {
        let mut fixture = scan();
        fixture.groups.clear();
        fixture.endpoints.clear();
        if degraded {
            fixture.complete = false;
            fixture.problems.push(failure());
        }
        let output = text(&document(fixture, Operation::Devices), false, 80, false);
        assert!(output.contains(if degraded {
            "discovery is uncertain"
        } else {
            "No keyboards found."
        }));
    }
}

#[test]
fn narrow_unicode_output_preserves_copyable_selectors_and_escapes_terminal_controls() {
    let mut fixture = devices();
    fixture.endpoints[0].name =
        Metadata::Known("鍵盤\u{1b}[31m\nlong long long device name".into());
    let document = document(fixture, Operation::Devices);
    let output = text(&document, false, 40, false);
    assert!(output.contains("鍵盤"));
    assert!(!output.contains('\u{1b}'));
    for device in &document.human_view.as_ref().unwrap().devices {
        assert!(output.contains(&device.user_selector.id));
    }
    let colored = text(&document, false, 40, true);
    assert!(colored.contains('\u{1b}'));
    assert_eq!(console::strip_ansi_codes(&colored), output);
}

#[test]
fn selecting_a_group_without_indicator_candidates_is_not_off_or_unsupported() {
    let mut fixture = scan();
    fixture.endpoints[0].capabilities.events = Metadata::Missing;
    fixture.endpoints[0].capabilities.codes.clear();
    fixture.endpoints[0].classification = crate::input::classification::classify(
        &InputProperties::new(),
        &fixture.endpoints[0].capabilities,
    );
    let initial = document(fixture.clone(), Operation::AllDevices);
    let selector = initial
        .human_view
        .unwrap()
        .devices
        .remove(0)
        .user_selector
        .id;
    let output = text(
        &document(
            fixture,
            Operation::Indicators {
                device: Some(selector),
            },
        ),
        false,
        100,
        false,
    );
    assert!(output.contains("not collected"));
    assert!(!output.contains("off") && !output.contains("unsupported"));
}

#[test]
fn default_views_hide_non_keyboards_and_all_shows_explicit_classes_and_locations() {
    let fixture = crate::test_support::input::inventory();
    let defaults = text(
        &document(fixture.clone(), Operation::Devices),
        false,
        140,
        false,
    );
    for excluded in [
        "Power Button",
        "Lid Switch",
        "Numeric keypad",
        "Audio controls",
        "Video Bus",
        "Virtual controls",
    ] {
        assert!(!defaults.contains(excluded));
    }
    assert!(defaults.contains("[virtual]"));
    assert!(defaults.contains("[internal]"));
    assert!(defaults.contains("[external]"));
    let all = text(&document(fixture, Operation::AllDevices), false, 100, false);
    for class in ["keyboard", "partial_keyboard", "other", "unknown"] {
        assert!(all.contains(&format!("Class: {class}")));
    }
    for name in [
        "Power Button",
        "Numeric keypad",
        "Audio controls",
        "Video Bus",
    ] {
        assert!(all.contains(name));
    }
}

#[test]
fn all_input_rows_describe_non_keyboard_controls_without_promoting_them() {
    let mut fixture = scan();
    let endpoint = &mut fixture.endpoints[0];
    endpoint.name = Metadata::Known("Power Button".into());
    endpoint
        .capabilities
        .codes
        .insert(1, Metadata::Known([116].into()));
    endpoint.classification =
        crate::input::classification::classify(&endpoint.input_properties, &endpoint.capabilities);
    let output = text(&document(fixture, Operation::AllDevices), false, 100, false);
    insta::assert_snapshot!("all_input_control", output);
}

#[test]
fn every_footer_follows_one_blank_line_and_marks_commands_with_color_instead_of_quotes() {
    for operation in [
        Operation::Devices,
        Operation::AllDevices,
        Operation::Indicators { device: None },
        Operation::Watch,
        Operation::Status,
    ] {
        for detail in [false, true] {
            let document = document(devices(), operation.clone());
            let plain = text(&document, detail, 100, false);
            let (body, footer) = plain.rsplit_once("\n\n").unwrap();
            assert!(footer.contains("Readable handles are"), "{operation:?}");
            assert!(!body.contains("Readable handles are"), "{operation:?}");
            assert!(!plain.contains('`'));
            let colored = text(&document, detail, 100, true);
            assert!(colored.contains("\u{1b}[36m--verbose\u{1b}[0m"));
            assert_eq!(console::strip_ansi_codes(&colored), plain);
        }
    }
}

#[test]
fn long_device_names_are_complete_at_every_width() {
    let name = "A keyboard name that is much longer than twenty-four columns";
    let mut fixture = devices();
    for endpoint in &mut fixture.endpoints {
        endpoint.name = Metadata::Known(name.into());
    }
    for operation in [
        Operation::Devices,
        Operation::AllDevices,
        Operation::Indicators { device: None },
    ] {
        let document = document(fixture.clone(), operation);
        for width in [20, 80, 200] {
            let output = text(&document, false, width, false);
            assert_eq!(output.matches(name).count(), 2);
        }
    }
}

#[test]
fn every_header_is_followed_by_one_blank_line_before_the_details() {
    let line = |operation, index: usize| {
        let output = text(&document(scan(), operation), false, 100, false);
        assert!(!output.contains("\n\n\n"));
        output.lines().nth(index).unwrap().to_owned()
    };
    let inspect = || Operation::Inspect("/dev/input/event0".into());
    assert!(line(inspect(), 0).contains("(synthetic-keyboard)"));
    assert_eq!(line(inspect(), 1), "");
    assert_eq!(line(inspect(), 2), "Identity evidence");
    assert!(line(Operation::Status, 2).contains("Management"));
    assert_eq!(line(Operation::Status, 3), "");
    assert!(line(Operation::Status, 4).contains("(synthetic-keyboard)"));
    assert!(line(Operation::Watch, 0).contains("Indicators (snapshot)"));
    assert_eq!(line(Operation::Watch, 1), "");

    let mut degraded = scan();
    degraded.problems.push(failure());
    let output = text(&document(degraded, Operation::Devices), false, 100, false);
    let lines: Vec<_> = output.lines().collect();
    assert!(lines[0].contains("Discovery: degraded"));
    assert_eq!(lines[1], "");
    assert!(lines[2].starts_with("NAME"));
}
