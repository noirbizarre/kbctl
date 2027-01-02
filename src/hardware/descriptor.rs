//! Top-level collections of a HID report descriptor (HID 1.11, section 6.2.2).
//!
//! Only the collections are decoded: reports and fields belong to protocol backends.

use crate::model::topology::HidMetadata;

/// The kernel's own limit (`HID_MAX_DESCRIPTOR_SIZE`).
pub(crate) const MAX_BYTES: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Malformed;

const LONG_ITEM: u8 = 0xfe;

pub(crate) fn collections(bytes: &[u8]) -> Result<Vec<HidMetadata>, Malformed> {
    if bytes.len() > MAX_BYTES {
        return Err(Malformed);
    }
    let mut found = Vec::new();
    let mut depth = 0_usize;
    let mut page: Option<u16> = None;
    let mut pages = Vec::new();
    // (explicit page, usage): a four-byte usage carries its own page.
    let mut usage: Option<(Option<u16>, u16)> = None;
    let mut rest = bytes;
    while let Some((&prefix, tail)) = rest.split_first() {
        if prefix == LONG_ITEM {
            // Long items are reserved, but their declared size must be skipped to stay aligned.
            let size = usize::from(*tail.first().ok_or(Malformed)?);
            rest = tail.get(2 + size..).ok_or(Malformed)?;
            continue;
        }
        let size = [0, 1, 2, 4][usize::from(prefix & 3)];
        let data = tail.get(..size).ok_or(Malformed)?;
        rest = &tail[size..];
        let value = data
            .iter()
            .rev()
            .fold(0_u32, |value, byte| (value << 8) | u32::from(*byte));
        let low = (value & 0xffff) as u16;
        let high = (value >> 16) as u16;
        match (prefix >> 2 & 3, prefix >> 4) {
            // Main: Collection
            (0, 0xa) => {
                if depth == 0 {
                    found.push(HidMetadata {
                        // A usage page declared after a short usage still applies to it.
                        usage_page: usage.and_then(|(explicit, _)| explicit).or(page),
                        usage: usage.map(|(_, usage)| usage),
                    });
                }
                depth += 1;
                usage = None;
            }
            // Main: End Collection
            (0, 0xc) => {
                depth = depth.checked_sub(1).ok_or(Malformed)?;
                usage = None;
            }
            // Any other main item also ends the scope of local items.
            (0, _) => usage = None,
            // Global: Usage Page
            (1, 0x0) => {
                if high != 0 {
                    return Err(Malformed);
                }
                page = Some(low);
            }
            // Global: Push / Pop
            (1, 0xa) => pages.push(page),
            (1, 0xb) => page = pages.pop().ok_or(Malformed)?,
            // Local: Usage. Only the first one names a collection.
            (2, 0x0) if usage.is_none() => usage = Some(((size == 4).then_some(high), low)),
            _ => {}
        }
    }
    // Truncated metadata must not look like a device with fewer collections.
    if depth != 0 {
        return Err(Malformed);
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hid(page: u16, usage: u16) -> HidMetadata {
        HidMetadata {
            usage_page: Some(page),
            usage: Some(usage),
        }
    }

    #[test]
    fn every_top_level_collection_is_reported_in_order_and_nested_ones_are_not() {
        let bytes = [
            0x05, 0x01, 0x09, 0x06, 0xa1, 0x01, 0xc0, // keyboard
            0x05, 0x01, 0x09, 0x02, 0xa1, 0x01, 0x09, 0x01, 0xa1, 0x00, 0xc0, 0xc0, // mouse
            0x06, 0x00, 0xff, 0x0a, 0x00, 0xff, 0xa1, 0x01, 0xc0, // vendor
        ];
        assert_eq!(
            collections(&bytes),
            Ok(vec![hid(1, 6), hid(1, 2), hid(0xff00, 0xff00)])
        );
    }

    #[test]
    fn a_four_byte_usage_carries_its_own_page() {
        let bytes = [
            0x05, 0x01, 0x0b, 0x61, 0x00, 0x60, 0xff, 0xa1, 0x01, 0xc0, // extended usage
            0x09, 0x06, 0xa1, 0x01, 0xc0, // the global page is unchanged
        ];
        assert_eq!(collections(&bytes), Ok(vec![hid(0xff60, 0x61), hid(1, 6)]));
    }

    #[test]
    fn pushed_pages_are_restored_and_long_items_are_skipped() {
        let bytes = [
            0x05, 0x01, 0xa4, 0x05, 0x0c, 0xb4, 0xfe, 0x02, 0x00, 0xa1, 0xa1, 0x09, 0x06, 0xa1,
            0x01, 0xc0,
        ];
        assert_eq!(collections(&bytes), Ok(vec![hid(1, 6)]));
    }

    #[test]
    fn undeclared_usages_stay_unknown_instead_of_becoming_zero() {
        assert_eq!(
            collections(&[0xa1, 0x01, 0xc0]),
            Ok(vec![HidMetadata::default()])
        );
    }

    #[test]
    fn truncated_unbalanced_and_oversized_descriptors_are_rejected() {
        for bytes in [
            &[0x05][..],
            &[0xa1, 0x01],
            &[0xc0],
            &[0xb4],
            &[0xfe],
            &[0xfe, 0x04, 0x00, 0x01],
            &[0x07, 0x00, 0x00, 0x01, 0x00],
            &[0; MAX_BYTES + 1],
        ] {
            assert_eq!(collections(bytes), Err(Malformed));
        }
    }
}
