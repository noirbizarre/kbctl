//! Hardware identification policy, independent of the platform that enumerated the devices.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use crate::{
    model::{
        hardware::{DefinitionEvidence, RoleCandidate, Scan},
        identity::{AdvertisedSerial, Identification},
    },
    registry::{DeviceDefinition, MappingStatus, PhysicalMetadata, Registry},
};

pub(crate) mod descriptor;

/// Recomputed on every scan: a cached label must not outlive the metadata that justified it.
pub(crate) fn identify(registry: &Registry, scan: &mut Scan) {
    for device in &mut scan.devices {
        let serial = device
            .serial
            .known()
            .and_then(|serial| AdvertisedSerial::new(serial.clone()).ok());
        device.identification = registry
            .identify_metadata(PhysicalMetadata {
                usb: device.usb.known().copied(),
                serial: serial.as_ref(),
            })
            .identification;
        let matched: Vec<&DeviceDefinition> = registry
            .definitions()
            .iter()
            .filter(|definition| match &device.identification {
                Identification::Unknown => false,
                Identification::Identified(id) => definition.id == *id,
                Identification::Ambiguous(ids) => ids.contains(&definition.id),
            })
            .collect();
        device.evidence = matched
            .iter()
            .map(|definition| DefinitionEvidence {
                definition: definition.id.clone(),
                basis: if definition.selector.serial.is_some() {
                    "usb_ids_and_advertised_serial"
                } else {
                    "usb_ids"
                },
                sources: definition
                    .sources
                    .iter()
                    .filter_map(|id| registry.source(id))
                    .map(|source| source.reference.clone())
                    .collect(),
                limitations: definition.limitations.clone(),
            })
            .collect();
        // Only a unique match names the model; an ambiguous one must not borrow the first label.
        let unique = match matched.as_slice() {
            [definition] => Some(*definition),
            _ => None,
        };
        device.model_label = unique.map(|definition| definition.model.clone());
        device.mode = unique.map(|definition| definition.mode);
        for interface in &mut device.interfaces {
            let number = interface.number.known().copied();
            for channel in &mut interface.channels {
                let collections = channel.collections.known().map_or(&[][..], Vec::as_slice);
                channel.candidates = unique
                    .into_iter()
                    .flat_map(|definition| {
                        Registry::channel_roles(definition, channel.transport, number, collections)
                    })
                    .map(|(protocol, role)| RoleCandidate {
                        protocol: protocol.id.clone(),
                        role: role.key.clone(),
                        enabled: protocol.status == MappingStatus::Enabled,
                    })
                    .collect();
            }
        }
    }
}

#[cfg(test)]
mod tests;
