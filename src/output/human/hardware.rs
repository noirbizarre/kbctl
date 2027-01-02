//! Hardware sections of `device list` and `device inspect`.
use super::*;
use crate::{
    application::devices::HardwareView,
    model::{hardware::*, identity::Identification, topology::HidMetadata},
    output::hardware::{mode, transport},
};
use miette::Diagnostic;

impl<W: Write> Renderer<'_, W> {
    pub(super) fn hardware_list(&mut self, view: &View) -> io::Result<()> {
        // Devices with an input node are already listed above under their readable selector.
        let (keyboards, others): (Vec<_>, Vec<_>) = view
            .hardware
            .iter()
            .filter(|hardware| hardware.input.is_none() && !hardware.device.descriptor.is_hub())
            .partition(|hardware| hardware.keyboard.is_some());
        if !keyboards.is_empty() {
            writeln!(self.writer)?;
            self.heading("Keyboards without an input device")?;
            for hardware in keyboards {
                self.hardware_row(hardware)?;
            }
        }
        if view.all_inputs && !others.is_empty() {
            writeln!(self.writer)?;
            self.heading("Other USB and HID hardware")?;
            for hardware in others {
                self.hardware_row(hardware)?;
            }
        }
        let denied: Vec<_> = view
            .hardware
            .iter()
            .filter(|hardware| {
                hardware.keyboard.is_some()
                    && hardware
                        .device
                        .descriptor
                        .channels()
                        .any(|channel| channel.access == ChannelAccess::Denied)
            })
            .map(|hardware| safe(&hardware.name))
            .collect();
        if !denied.is_empty() {
            // A backtick in a device name would be read as command markup.
            self.note(format!(
                "No permission to open some interfaces of: {}. Use `device inspect` for details.",
                denied.join(", ").replace('`', "'")
            ));
        }
        Ok(())
    }

    fn hardware_row(&mut self, hardware: &HardwareView) -> io::Result<()> {
        let name = self.styled(&safe(&hardware.name), Style::new().bold());
        writeln!(self.writer, "{name}")?;
        // An ambiguous serial selector cannot be used, so show the one that can.
        let selector = if hardware.selector.ambiguous {
            &hardware.selector.fallback
        } else {
            &hardware.selector.id
        };
        let selector = self.styled(selector, Style::new().cyan());
        writeln!(self.writer, "  {selector}")?;
        self.label("IDs", &ids(&hardware.device.descriptor))?;
        let nodes: Vec<_> = hardware
            .device
            .descriptor
            .channels()
            .filter_map(|channel| channel.devnode.known())
            .map(|node| node.to_string_lossy().into_owned())
            .collect();
        self.label(
            "Nodes",
            &if nodes.is_empty() {
                "none".into()
            } else {
                nodes.join(", ")
            },
        )
    }

    pub(super) fn hardware_inspect(
        &mut self,
        hardware: &HardwareView,
        title: bool,
    ) -> io::Result<()> {
        let descriptor = &hardware.device.descriptor;
        self.heading(&format!("Hardware: {}", hardware.name))?;
        if title {
            writeln!(self.writer)?;
        }
        self.label("Evidence selector", &hardware.selector.id)?;
        self.label("Attachment fallback", &hardware.selector.fallback)?;
        self.label("IDs", &ids(descriptor))?;
        self.metadata("Manufacturer", &descriptor.manufacturer, Clone::clone)?;
        self.metadata("Product", &descriptor.product, Clone::clone)?;
        self.metadata("Advertised serial", &descriptor.serial, Clone::clone)?;
        self.label("Sysfs locator", &descriptor.key.0.to_string_lossy())?;
        self.label(
            "Registry identification",
            &match &descriptor.identification {
                Identification::Unknown => "unknown; no registry definition matches".into(),
                Identification::Identified(model) => model.clone(),
                Identification::Ambiguous(models) => format!("ambiguous: {}", models.join(", ")),
            },
        )?;
        if let Some(value) = descriptor.mode {
            self.label("Mode", mode(value))?;
        }
        for evidence in &descriptor.evidence {
            self.label(
                "Evidence",
                &format!(
                    "{} matched by {}",
                    evidence.definition,
                    evidence.basis.replace('_', " ")
                ),
            )?;
            for source in &evidence.sources {
                self.label("Source", source)?;
            }
            self.label("Limits", &evidence.limitations)?;
        }
        self.label(
            "Logical keyboard",
            &hardware
                .keyboard
                .map_or_else(|| "none".into(), |id| id.to_string()),
        )?;
        for interface in &descriptor.interfaces {
            let number = interface
                .number
                .known()
                .map_or_else(|| "without a USB number".into(), u8::to_string);
            self.heading(&format!("Interface {number}"))?;
            self.label("Sysfs locator", &interface.key.0.to_string_lossy())?;
            self.metadata("Class", &interface.class, |class| format!("0x{class:02x}"))?;
            self.metadata("Name", &interface.name, Clone::clone)?;
            for channel in &interface.channels {
                self.channel(channel)?;
            }
        }
        // Once per device: every node needs the same correction.
        if let Some(path) = descriptor
            .channels()
            .filter(|channel| channel.access == ChannelAccess::Denied)
            .find_map(|channel| channel.devnode.known())
        {
            let denied = AccessDenied { path: path.clone() };
            self.heading("Access")?;
            self.label("Permission", &denied.to_string())?;
            if let Some(help) = denied.help() {
                self.label("Recovery", &help.to_string())?;
            }
        }
        Ok(())
    }

    fn channel(&mut self, channel: &ChannelDescriptor) -> io::Result<()> {
        self.metadata("Node", &channel.devnode, |node| {
            node.to_string_lossy().into_owned()
        })?;
        self.label("Transport", &transport(channel.transport).replace('_', " "))?;
        self.label(
            "Access",
            &format!(
                "{} (checked without opening)",
                channel.access.name().replace('_', " ")
            ),
        )?;
        if channel.transport == crate::model::connection::TransportKind::Hid {
            self.metadata("Collections (page:usage)", &channel.collections, |values| {
                if values.is_empty() {
                    "none".into()
                } else {
                    values.iter().map(collection).collect::<Vec<_>>().join(", ")
                }
            })?;
        }
        for candidate in &channel.candidates {
            self.label(
                "Registry candidate",
                &format!(
                    "{} as {} ({})",
                    candidate.protocol,
                    candidate.role,
                    if candidate.enabled {
                        "enabled"
                    } else {
                        "research only"
                    }
                ),
            )?;
        }
        Ok(())
    }
}

fn collection(hid: &HidMetadata) -> String {
    let field = |value: Option<u16>| value.map_or_else(|| "?".into(), |v| format!("{v:04x}"));
    format!("{}:{}", field(hid.usage_page), field(hid.usage))
}

fn ids(descriptor: &HardwareDescriptor) -> String {
    if let Some(usb) = descriptor.usb.known() {
        format!("USB {:04x}:{:04x}", usb.vendor, usb.product)
    } else if let Some(hid) = &descriptor.hid {
        // The bus number tells Bluetooth (5) and I2C (0x18) identifiers apart from USB ones.
        format!(
            "HID bus 0x{:02x}, {:04x}:{:04x}",
            hid.bus, hid.vendor, hid.product
        )
    } else {
        "unknown".into()
    }
}
