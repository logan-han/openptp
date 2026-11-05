//! What DeviceInfo and StorageInfo mean for the app: capabilities, storage labels, battery.

use std::collections::{HashMap, HashSet};

use mtp_rs::ptp::{
    AccessCapability, DeviceInfo, DevicePropDesc, FilesystemType, PropertyValue, StorageInfo,
    StorageType,
};

use crate::model::{CameraSummary, Capabilities, StorageKind, StorageSummary};

pub(crate) const OP_GET_THUMB: u16 = 0x100A;
pub(crate) const OP_DELETE_OBJECT: u16 = 0x100B;
pub(crate) const OP_SEND_OBJECT_INFO: u16 = 0x100C;
pub(crate) const OP_SEND_OBJECT: u16 = 0x100D;
pub(crate) const OP_GET_DEVICE_PROP_DESC: u16 = 0x1014;
pub(crate) const OP_GET_DEVICE_PROP_VALUE: u16 = 0x1015;
pub(crate) const OP_GET_PARTIAL_OBJECT: u16 = 0x101B;
pub(crate) const OP_GET_PARTIAL_OBJECT_64: u16 = 0x95C1;
pub(crate) const OP_GET_OBJECT_PROP_VALUE: u16 = 0x9803;
pub(crate) const OP_GET_OBJECT_PROP_LIST: u16 = 0x9805;
pub(crate) const PROP_BATTERY_LEVEL: u16 = 0x5001;

/// The operations OpenPTP branches on, read once from DeviceInfo.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct OpSupport {
    pub partial32: bool,
    pub partial64: bool,
    pub thumbnails: bool,
    pub delete: bool,
    /// GetObjectPropValue, used to learn the real size of objects over 4 GiB.
    pub object_prop_value: bool,
    /// GetObjectPropList, used to describe every object in a few transactions.
    pub object_prop_list: bool,
    pub prop_desc: bool,
    pub prop_value: bool,
    /// The camera lists BatteryLevel among its device properties.
    pub battery: bool,
}

pub(crate) fn operation_codes(info: &DeviceInfo) -> Vec<u16> {
    info.operations_supported
        .iter()
        .map(|&op| u16::from(op))
        .collect()
}

pub(crate) fn op_support(info: &DeviceInfo) -> OpSupport {
    let ops = operation_codes(info);
    let has = |code: u16| ops.contains(&code);
    OpSupport {
        partial32: has(OP_GET_PARTIAL_OBJECT),
        partial64: has(OP_GET_PARTIAL_OBJECT_64),
        thumbnails: has(OP_GET_THUMB),
        delete: has(OP_DELETE_OBJECT),
        object_prop_value: has(OP_GET_OBJECT_PROP_VALUE),
        object_prop_list: has(OP_GET_OBJECT_PROP_LIST),
        prop_desc: has(OP_GET_DEVICE_PROP_DESC),
        prop_value: has(OP_GET_DEVICE_PROP_VALUE),
        battery: info
            .device_properties_supported
            .contains(&PROP_BATTERY_LEVEL),
    }
}

/// What the camera can do over USB, from DeviceInfo.OperationsSupported.
pub(crate) fn capabilities(info: &DeviceInfo) -> Capabilities {
    let mut ops = operation_codes(info);
    ops.sort_unstable();
    ops.dedup();
    let has = |code: u16| ops.binary_search(&code).is_ok();
    let vendor = info.vendor_extension_desc.trim();
    Capabilities {
        can_delete: has(OP_DELETE_OBJECT),
        can_partial_read: has(OP_GET_PARTIAL_OBJECT) || has(OP_GET_PARTIAL_OBJECT_64),
        can_thumbnail: has(OP_GET_THUMB),
        can_upload: has(OP_SEND_OBJECT_INFO) && has(OP_SEND_OBJECT),
        supported_operations: ops.iter().map(|code| format!("0x{code:04X}")).collect(),
        vendor_extension: (!vendor.is_empty()).then(|| vendor.to_string()),
    }
}

/// PTP storage ids with an empty low half mean "slot without media" (an empty card slot).
pub(crate) fn is_present_storage(id: u32) -> bool {
    id & 0xFFFF != 0
}

/// The app's view of one storage. Its kind comes from StorageType alone; its label from the
/// card type the description names, word by word ("SSD" is no SD card), else "Memory card"
/// for a removable store and "Internal memory" for a fixed one, unless the description says
/// something more specific. Labels are made distinct across a camera's stores by
/// [`distinct_labels`].
pub(crate) fn storage_summary(id: u32, info: &StorageInfo) -> StorageSummary {
    let description = info.description.trim();
    let lower = description.to_lowercase();
    let removable = matches!(
        info.storage_type,
        StorageType::RemovableRam | StorageType::RemovableRom
    );
    let fixed = matches!(
        info.storage_type,
        StorageType::FixedRam | StorageType::FixedRom
    );
    let licence = lower.contains("licen");

    let kind = if removable {
        StorageKind::Removable
    } else if fixed {
        StorageKind::Internal
    } else {
        StorageKind::Other
    };

    let words = words(description);
    let has = |word: &str| words.iter().any(|w| w == word);
    let label = match card_type(&words).filter(|_| !licence) {
        Some(card) => card.to_string(),
        None if removable && !licence => "Memory card".to_string(),
        None if fixed && has("ssd") => "Internal SSD".to_string(),
        None if fixed && (lower.contains("internal") || lower.contains("memory")) => {
            "Internal memory".to_string()
        }
        None if !description.is_empty() => description.to_string(),
        None if fixed => "Internal memory".to_string(),
        None => format!("Storage {id:#010x}"),
    };

    // Deleting is the only change OpenPTP makes, so a store that allows deletion isn't read-only.
    let read_only = matches!(
        info.access_capability,
        AccessCapability::ReadOnlyWithoutDeletion
    );

    // DCF is the camera file system; otherwise a store holds photos if files can be removed from
    // it or it is a memory card. A read-only licence store (the Ricoh GR III has a "Software
    // License" one) is neither.
    let is_media = !licence
        && (info.filesystem_type == FilesystemType::Dcf
            || removable
            || matches!(
                info.access_capability,
                AccessCapability::ReadWrite | AccessCapability::ReadOnlyWithDeletion
            ));

    let capacity_bytes = info.max_capacity;
    let free_bytes = if capacity_bytes > 0 {
        info.free_space_bytes.min(capacity_bytes)
    } else {
        info.free_space_bytes
    };

    StorageSummary {
        id,
        label,
        kind,
        capacity_bytes,
        free_bytes,
        read_only,
        is_media,
    }
}

/// The words of a storage description, lower case, with a slot number run into one dropped:
/// "SD Card 2" and "SD2" both have the word "sd".
fn words(description: &str) -> Vec<String> {
    description
        .split(|c: char| !c.is_ascii_alphanumeric())
        .map(|word| {
            word.to_ascii_lowercase()
                .trim_end_matches(|c: char| c.is_ascii_digit())
                .to_string()
        })
        .filter(|word| !word.is_empty())
        .collect()
}

/// The kind of memory card a description names, as the app calls it.
fn card_type(words: &[String]) -> Option<&'static str> {
    let has = |names: &[&str]| words.iter().any(|w| names.contains(&w.as_str()));
    if has(&["cfexpress"]) {
        Some("CFexpress card")
    } else if has(&["xqd"]) {
        Some("XQD card")
    } else if has(&["cfast"]) {
        Some("CFast card")
    } else if has(&["compactflash", "cf"]) {
        Some("CF card")
    } else if has(&["microsd", "microsdhc", "microsdxc", "microsduc"]) {
        Some("microSD card")
    } else if has(&["sd", "sdhc", "sdxc", "sduc"]) {
        Some("SD card")
    } else {
        None
    }
}

/// Make every storage's label distinct: stores that share one are numbered in storage id
/// order, "SD card (slot 1)" and "SD card (slot 2)" for cards in two slots, "(1)" and "(2)"
/// for anything else. A label that still repeats (a camera's own description can read like
/// a numbered one) gets the storage id.
pub(crate) fn distinct_labels(storages: &mut [StorageSummary]) {
    let mut order: Vec<usize> = (0..storages.len()).collect();
    order.sort_by_key(|&i| storages[i].id);
    let mut sharing: HashMap<String, usize> = HashMap::new();
    for storage in storages.iter() {
        *sharing.entry(storage.label.clone()).or_default() += 1;
    }
    let mut numbered: HashMap<String, usize> = HashMap::new();
    for &i in &order {
        let label = storages[i].label.clone();
        if sharing.get(&label).copied().unwrap_or(0) < 2 {
            continue;
        }
        let n = numbered.entry(label.clone()).or_default();
        *n += 1;
        storages[i].label = match storages[i].kind {
            StorageKind::Removable => format!("{label} (slot {n})"),
            _ => format!("{label} ({n})"),
        };
    }
    let mut taken = HashSet::new();
    for &i in &order {
        if !taken.insert(storages[i].label.clone()) {
            let unique = format!("{} ({:#010x})", storages[i].label, storages[i].id);
            taken.insert(unique.clone());
            storages[i].label = unique;
        }
    }
}

/// BatteryLevel as a percentage from its descriptor's range or enumeration.
pub(crate) fn battery_from_desc(desc: &DevicePropDesc) -> Option<u8> {
    let current = property_int(&desc.current_value)?;
    let range = desc
        .range
        .as_ref()
        .and_then(|r| Some((property_int(&r.min)?, property_int(&r.max)?)));
    let levels: Option<Vec<i64>> = desc
        .enum_values
        .as_ref()
        .map(|values| values.iter().filter_map(property_int).collect());
    battery_percent(current, range, levels.as_deref())
}

/// BatteryLevel read without a descriptor: the PTP convention is 0 to 100.
pub(crate) fn battery_from_value(value: &PropertyValue) -> Option<u8> {
    battery_percent(property_int(value)?, None, None)
}

/// Scale a battery reading to 0..=100. Level scales that start at 0 or 1 (0..=3, 1..=4,
/// 0..=100) read as `current / max`; a range starting below zero is shifted first.
pub(crate) fn battery_percent(
    current: i64,
    range: Option<(i64, i64)>,
    levels: Option<&[i64]>,
) -> Option<u8> {
    let bounds = range.or_else(|| {
        let levels = levels?;
        Some((*levels.iter().min()?, *levels.iter().max()?))
    });
    let percent = match bounds {
        Some((min, max)) if max > min && min < 0 => (current - min) * 100 / (max - min),
        Some((_, max)) if max > 0 => current * 100 / max,
        Some(_) => return None,
        None => current,
    };
    u8::try_from(percent.clamp(0, 100)).ok()
}

fn property_int(value: &PropertyValue) -> Option<i64> {
    match *value {
        PropertyValue::Int8(v) => Some(i64::from(v)),
        PropertyValue::Uint8(v) => Some(i64::from(v)),
        PropertyValue::Int16(v) => Some(i64::from(v)),
        PropertyValue::Uint16(v) => Some(i64::from(v)),
        PropertyValue::Int32(v) => Some(i64::from(v)),
        PropertyValue::Uint32(v) => Some(i64::from(v)),
        PropertyValue::Int64(v) => Some(v),
        PropertyValue::Uint64(v) => i64::try_from(v).ok(),
        _ => None,
    }
}

/// "<vendor>-<product>-<serial>" (hex ids), or `fallback` without a serial. Never contains a
/// path separator, so it can name a cache folder.
pub(crate) fn cache_key(
    vendor_id: u16,
    product_id: u16,
    serial: Option<&str>,
    fallback: &str,
) -> String {
    let clean = |text: &str| -> String {
        text.chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                    c
                } else {
                    '_'
                }
            })
            .collect()
    };
    match serial.map(str::trim).filter(|s| !s.is_empty()) {
        Some(serial) => format!("{vendor_id:04x}-{product_id:04x}-{}", clean(serial)),
        None => clean(fallback),
    }
}

/// Fill what USB enumeration didn't say from DeviceInfo. The id never changes.
pub(crate) fn enrich_summary(summary: &mut CameraSummary, info: &DeviceInfo) {
    let text = |s: &str| {
        let s = s.trim();
        (!s.is_empty()).then(|| s.to_string())
    };
    if summary.serial.is_none() {
        summary.serial = text(&info.serial_number);
    }
    if summary.manufacturer.is_none() {
        summary.manufacturer = text(&info.manufacturer);
    }
    let placeholder = format!(
        "Camera ({:04x}:{:04x})",
        summary.vendor_id, summary.product_id
    );
    if summary.model == placeholder {
        if let Some(model) = text(&info.model) {
            summary.model = model;
        }
    }
}

#[cfg(test)]
mod tests {
    use mtp_rs::ptp::OperationCode;

    use super::*;

    fn device_info(ops: &[u16]) -> DeviceInfo {
        let mut info = DeviceInfo::default();
        info.operations_supported = ops.iter().map(|&code| OperationCode::from(code)).collect();
        info
    }

    /// A camera with everything OpenPTP uses, and GetDevicePropDesc without GetDevicePropValue.
    #[test]
    fn capabilities_from_device_info() {
        let mut info = device_info(&[
            0x1001, 0x1002, 0x1003, 0x1004, 0x1005, 0x1007, 0x1008, 0x1009, 0x100A, 0x100B, 0x100C,
            0x100D, 0x101B, 0x9803, 0x1014,
        ]);
        info.vendor_extension_desc = " microsoft.com: 1.0; ".into();
        info.device_properties_supported = vec![PROP_BATTERY_LEVEL];
        let caps = capabilities(&info);
        assert!(caps.can_delete && caps.can_partial_read && caps.can_thumbnail && caps.can_upload);
        assert_eq!(
            caps.vendor_extension.as_deref(),
            Some("microsoft.com: 1.0;")
        );
        assert_eq!(
            caps.supported_operations.first().map(String::as_str),
            Some("0x1001")
        );
        assert!(caps.supported_operations.contains(&"0x100B".to_string()));
        assert!(caps.supported_operations.contains(&"0x9803".to_string()));

        let ops = op_support(&info);
        assert!(ops.partial32 && !ops.partial64 && ops.object_prop_value && ops.battery);
        assert!(ops.prop_desc && !ops.prop_value);
        assert!(!ops.object_prop_list);
        assert!(op_support(&device_info(&[0x9805])).object_prop_list);
    }

    /// Like the Ricoh GR III in MTP mode, which lists neither DeleteObject nor SendObject.
    #[test]
    fn cameras_without_delete_or_upload() {
        let caps = capabilities(&device_info(&[0x1001, 0x1009, 0x100A, 0x101B]));
        assert!(!caps.can_delete);
        assert!(!caps.can_upload);
        assert!(caps.can_partial_read);
        assert_eq!(caps.vendor_extension, None);

        let only64 = capabilities(&device_info(&[0x95C1, 0x100C]));
        assert!(only64.can_partial_read);
        assert!(!only64.can_upload);
        assert_eq!(only64.supported_operations, vec!["0x100C", "0x95C1"]);
    }

    fn storage(
        storage_type: StorageType,
        fs: FilesystemType,
        access: AccessCapability,
        description: &str,
    ) -> StorageInfo {
        let mut info = StorageInfo::default();
        info.storage_type = storage_type;
        info.filesystem_type = fs;
        info.access_capability = access;
        info.description = description.into();
        info.max_capacity = 64_000_000_000;
        info.free_space_bytes = 32_000_000_000;
        info
    }

    /// An SD card, internal memory and a licence store that holds no photos (as on the Ricoh
    /// GR III).
    #[test]
    fn camera_storages() {
        let sd = storage_summary(
            0x0001_0001,
            &storage(
                StorageType::RemovableRam,
                FilesystemType::Dcf,
                AccessCapability::ReadWrite,
                "SD",
            ),
        );
        assert_eq!(sd.label, "SD card");
        assert_eq!(sd.kind, StorageKind::Removable);
        assert!(sd.is_media && !sd.read_only);
        assert_eq!(
            (sd.capacity_bytes, sd.free_bytes),
            (64_000_000_000, 32_000_000_000)
        );

        let internal = storage_summary(
            0x0008_0001,
            &storage(
                StorageType::FixedRam,
                FilesystemType::Dcf,
                AccessCapability::ReadWrite,
                "Internal Memory",
            ),
        );
        assert_eq!(internal.label, "Internal memory");
        assert_eq!(internal.kind, StorageKind::Internal);
        assert!(internal.is_media);

        let licence = storage_summary(
            0x0002_0001,
            &storage(
                StorageType::FixedRom,
                FilesystemType::GenericHierarchical,
                AccessCapability::ReadOnlyWithoutDeletion,
                "Software License",
            ),
        );
        assert_eq!(licence.label, "Software License");
        assert_eq!(licence.kind, StorageKind::Internal);
        assert!(licence.read_only);
        assert!(!licence.is_media);
    }

    #[test]
    fn card_types_come_from_the_description() {
        let label = |storage_type: StorageType, description: &str| {
            let summary = storage_summary(
                0x0001_0001,
                &storage(
                    storage_type,
                    FilesystemType::Dcf,
                    AccessCapability::ReadWrite,
                    description,
                ),
            );
            (summary.label, summary.kind)
        };
        let removable = StorageType::RemovableRam;
        for (description, expected) in [
            ("SD", "SD card"),
            ("SD Card 2", "SD card"),
            ("SD2", "SD card"),
            ("SDXC", "SD card"),
            ("sd/mmc", "SD card"),
            ("microSD", "microSD card"),
            ("CFexpress Type B", "CFexpress card"),
            ("XQD", "XQD card"),
            ("CFast 2.0", "CFast card"),
            ("CF", "CF card"),
            ("CompactFlash", "CF card"),
            // A removable store that names no card type.
            ("Memory Card", "Memory card"),
            ("", "Memory card"),
            ("Slot 1", "Memory card"),
        ] {
            assert_eq!(
                label(removable, description),
                (expected.to_string(), StorageKind::Removable),
                "{description:?}"
            );
        }
        // "SSD" is a word of its own, not an SD card.
        assert_eq!(
            label(StorageType::FixedRam, "Internal SSD"),
            ("Internal SSD".to_string(), StorageKind::Internal)
        );
        assert_eq!(
            label(StorageType::Undefined, "SSD"),
            ("SSD".to_string(), StorageKind::Other)
        );
        // The kind comes from the storage type alone.
        assert_eq!(
            label(StorageType::Undefined, "SD"),
            ("SD card".to_string(), StorageKind::Other)
        );
    }

    #[test]
    fn labels_never_repeat() {
        let summary = |id: u32, description: &str, storage_type: StorageType| {
            storage_summary(
                id,
                &storage(
                    storage_type,
                    FilesystemType::Dcf,
                    AccessCapability::ReadWrite,
                    description,
                ),
            )
        };
        // Two card slots with backup recording, listed out of order, and internal memory.
        let mut storages = vec![
            summary(0x0002_0001, "SD", StorageType::RemovableRam),
            summary(0x0008_0001, "Internal Memory", StorageType::FixedRam),
            summary(0x0001_0001, "SD", StorageType::RemovableRam),
        ];
        distinct_labels(&mut storages);
        let labels: Vec<&str> = storages.iter().map(|s| s.label.as_str()).collect();
        assert_eq!(
            labels,
            ["SD card (slot 2)", "Internal memory", "SD card (slot 1)"]
        );

        let mut odd = vec![
            summary(0x0003_0001, "Internal Memory", StorageType::FixedRam),
            summary(0x0001_0001, "Internal memory (2)", StorageType::FixedRom),
            summary(0x0002_0001, "Internal", StorageType::FixedRam),
        ];
        distinct_labels(&mut odd);
        let labels: HashSet<&str> = odd.iter().map(|s| s.label.as_str()).collect();
        assert_eq!(labels.len(), 3, "{odd:?}");

        let mut one = vec![summary(0x0002_0001, "SD", StorageType::RemovableRam)];
        distinct_labels(&mut one);
        assert_eq!(one[0].label, "SD card");
    }

    #[test]
    fn other_storage_shapes() {
        // A card that allows deleting but not writing still counts as writable media.
        let card = storage_summary(
            0x0001_0001,
            &storage(
                StorageType::RemovableRam,
                FilesystemType::GenericHierarchical,
                AccessCapability::ReadOnlyWithDeletion,
                "Memory Card",
            ),
        );
        assert_eq!(card.label, "Memory card");
        assert!(!card.read_only && card.is_media);

        // A locked SD card is still media.
        let locked = storage_summary(
            0x0001_0001,
            &storage(
                StorageType::RemovableRam,
                FilesystemType::Dcf,
                AccessCapability::ReadOnlyWithoutDeletion,
                "SD",
            ),
        );
        assert!(locked.read_only && locked.is_media);

        let phone = storage_summary(
            0x0001_0001,
            &storage(
                StorageType::FixedRam,
                FilesystemType::GenericHierarchical,
                AccessCapability::ReadWrite,
                "Internal shared storage",
            ),
        );
        assert_eq!(phone.label, "Internal memory");

        let unnamed_fixed = storage_summary(
            0x0003_0001,
            &storage(
                StorageType::FixedRom,
                FilesystemType::Dcf,
                AccessCapability::ReadWrite,
                " ",
            ),
        );
        assert_eq!(unnamed_fixed.label, "Internal memory");

        let mut odd = storage(
            StorageType::Undefined,
            FilesystemType::Undefined,
            AccessCapability::ReadOnlyWithoutDeletion,
            "",
        );
        odd.free_space_bytes = u64::MAX;
        let odd = storage_summary(0x0004_0001, &odd);
        assert_eq!(odd.label, "Storage 0x00040001");
        assert_eq!(odd.kind, StorageKind::Other);
        assert!(!odd.is_media);
        assert_eq!(odd.free_bytes, odd.capacity_bytes);

        let backup = storage_summary(
            0x0005_0001,
            &storage(
                StorageType::FixedRom,
                FilesystemType::GenericHierarchical,
                AccessCapability::ReadWrite,
                "Licence data",
            ),
        );
        assert!(!backup.is_media);
    }

    #[test]
    fn empty_slots_are_not_storages() {
        assert!(is_present_storage(0x0001_0001));
        assert!(!is_present_storage(0x0001_0000));
        assert!(!is_present_storage(0));
    }

    #[test]
    fn battery_scales() {
        assert_eq!(battery_percent(76, None, None), Some(76));
        assert_eq!(battery_percent(150, None, None), Some(100));
        assert_eq!(battery_percent(76, Some((0, 100)), None), Some(76));
        assert_eq!(battery_percent(3, Some((0, 3)), None), Some(100));
        assert_eq!(battery_percent(2, Some((1, 4)), None), Some(50));
        assert_eq!(battery_percent(2, None, Some(&[1, 2, 3, 4])), Some(50));
        assert_eq!(battery_percent(66, None, Some(&[0, 33, 66, 100])), Some(66));
        assert_eq!(battery_percent(0, Some((-10, 10)), None), Some(50));
        assert_eq!(battery_percent(5, Some((0, 0)), None), None);
        assert_eq!(battery_from_value(&PropertyValue::Uint8(42)), Some(42));
        assert_eq!(
            battery_from_value(&PropertyValue::String("full".into())),
            None
        );
    }

    #[test]
    fn cache_keys() {
        assert_eq!(
            cache_key(0x1234, 0x5678, Some("1234567"), "usb-1"),
            "1234-5678-1234567"
        );
        assert_eq!(
            cache_key(0x1234, 0x5678, Some(" a/b\\c:d "), "usb-1"),
            "1234-5678-a_b_c_d"
        );
        assert_eq!(cache_key(0x1234, 0x5678, Some(""), "usb-1a2b"), "usb-1a2b");
        assert_eq!(cache_key(0x1234, 0x5678, None, "usb-1a2b"), "usb-1a2b");
    }

    #[test]
    fn summary_gains_what_usb_left_out() {
        let mut summary = CameraSummary {
            id: "usb-1".into(),
            manufacturer: None,
            model: "Camera (1234:5678)".into(),
            serial: None,
            vendor_id: 0x1234,
            product_id: 0x5678,
            usb_speed: None,
            slow_link: false,
            is_demo: false,
        };
        let mut info = DeviceInfo::default();
        info.manufacturer = "Camera Maker Ltd.".into();
        info.model = "Test Camera".into();
        info.serial_number = "00123456".into();
        enrich_summary(&mut summary, &info);
        assert_eq!(summary.model, "Test Camera");
        assert_eq!(summary.serial.as_deref(), Some("00123456"));
        assert_eq!(summary.manufacturer.as_deref(), Some("Camera Maker Ltd."));
        assert_eq!(summary.id, "usb-1");

        // Names USB already gave are kept.
        info.model = "Test Camera Mark II".into();
        enrich_summary(&mut summary, &info);
        assert_eq!(summary.model, "Test Camera");
    }
}
