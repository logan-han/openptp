//! Every object's description in a few transactions: GetObjectPropList (0x9805, an MTP
//! operation) for all objects at once, one property per request, instead of one
//! GetObjectInfo per object.
//!
//! Each request names ObjectHandle 0xFFFFFFFF (every object) with depth 0xFFFFFFFF, the way
//! libmtp asks for everything, and one property: never "all properties", which some devices
//! answer slowly or from the first object's format group alone. The answers are folded into
//! one ObjectInfo per handle. The walk reads an object with GetObjectInfo instead when the
//! answers leave out something it needs, and every object that way when a request fails, an
//! answer doesn't parse, or the camera doesn't serve a property at all.
//!
//! What a property list doesn't carry: the thumbnail and pixel sizes, so a file described
//! this way has no `width`, `height` or `has_thumbnail` (the thumbnail pipeline doesn't need
//! them). Sizes come from the 64-bit ObjectSize, so files of 4 GiB or more need no extra read.

use std::collections::HashMap;

use mtp_rs::ptp::{ObjectHandle, ObjectInfo, ObjectPropListElement, ObjectPropertyCode, StorageId};

/// What is asked, one request each, in this order.
pub(crate) const PROPERTIES: [ObjectPropertyCode; 8] = [
    ObjectPropertyCode::StorageId,
    ObjectPropertyCode::ParentObject,
    ObjectPropertyCode::ObjectFormat,
    ObjectPropertyCode::ObjectFileName,
    ObjectPropertyCode::ObjectSize,
    ObjectPropertyCode::ProtectionStatus,
    ObjectPropertyCode::DateCreated,
    ObjectPropertyCode::DateModified,
];

/// ObjectHandle and depth meaning every object.
const ALL: u32 = 0xFFFF_FFFF;

/// GetObjectPropList's five parameters for `property` of every object: handle, format (0,
/// any), property, group (unused) and depth.
pub(crate) fn params(property: ObjectPropertyCode) -> [u32; 5] {
    [ALL, 0, u32::from(u16::from(property)), 0, ALL]
}

/// `property`'s bit in a set of [`PROPERTIES`].
fn bit(property: ObjectPropertyCode) -> u16 {
    PROPERTIES
        .iter()
        .position(|p| *p == property)
        .map_or(0, |i| 1 << i)
}

/// What every object needs before its description can stand in for GetObjectInfo: where it
/// is, what it is, its name and whether it's protected (a file needs its size too).
fn required(folder: bool) -> u16 {
    let base = bit(ObjectPropertyCode::ParentObject)
        | bit(ObjectPropertyCode::ObjectFormat)
        | bit(ObjectPropertyCode::ObjectFileName)
        | bit(ObjectPropertyCode::ProtectionStatus);
    if folder {
        base
    } else {
        base | bit(ObjectPropertyCode::ObjectSize)
    }
}

/// The objects on `storage_id` that the answers describe completely, as ObjectInfos by handle.
/// `Err` says why the answers can't be used at all: the camera served no value for a property
/// every object needs, or for neither date.
pub(crate) fn objects(
    elements: Vec<ObjectPropListElement>,
    storage_id: u32,
) -> Result<HashMap<u32, ObjectInfo>, String> {
    let mut seen: HashMap<u32, (ObjectInfo, u16)> = HashMap::new();
    for element in elements {
        let Some(value) = &element.value else {
            continue;
        };
        let (info, props) = seen.entry(element.handle.0).or_insert_with(|| {
            let mut info = ObjectInfo::default();
            info.handle = ObjectHandle(element.handle.0);
            (info, 0)
        });
        if info.set_property(element.property, value) {
            *props |= bit(element.property);
        }
    }

    if seen.is_empty() {
        return Ok(HashMap::new());
    }
    let served = seen.values().fold(0, |all, (_, props)| all | props);
    let any_file = seen.values().any(|(info, _)| !info.is_folder());
    let needed = required(!any_file);
    let missing: Vec<String> = PROPERTIES
        .iter()
        .filter(|p| needed & bit(**p) != 0 && served & bit(**p) == 0)
        .map(|p| format!("{p:?}"))
        .collect();
    if !missing.is_empty() {
        return Err(format!("no values for {}", missing.join(", ")));
    }
    let dates = bit(ObjectPropertyCode::DateCreated) | bit(ObjectPropertyCode::DateModified);
    if any_file && served & dates == 0 {
        return Err("no values for DateCreated or DateModified".into());
    }

    let has_storage = bit(ObjectPropertyCode::StorageId);
    Ok(seen
        .into_iter()
        .filter(|(_, (info, props))| {
            let need = required(info.is_folder());
            props & need == need
        })
        .filter_map(|(handle, (mut info, props))| {
            if props & has_storage == 0 {
                info.storage_id = StorageId(storage_id);
            }
            (info.storage_id.0 == storage_id).then_some((handle, info))
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use mtp_rs::ptp::{ObjectFormatCode, PropertyDataType, PropertyValue, ProtectionStatus};

    use super::*;

    const STORAGE: u32 = 0x0008_0001;

    fn element(handle: u32, property: ObjectPropertyCode, value: PropertyValue) -> Vec<u8> {
        let (data_type, bytes): (u16, Vec<u8>) = match &value {
            PropertyValue::Uint16(n) => (0x0004, n.to_le_bytes().to_vec()),
            PropertyValue::Uint32(n) => (0x0006, n.to_le_bytes().to_vec()),
            PropertyValue::Uint64(n) => (0x0008, n.to_le_bytes().to_vec()),
            PropertyValue::String(s) => {
                let units: Vec<u16> = s.encode_utf16().chain(std::iter::once(0)).collect();
                let mut bytes = vec![units.len() as u8];
                for unit in units {
                    bytes.extend(unit.to_le_bytes());
                }
                (0xFFFF, bytes)
            }
            other => panic!("not used here: {other:?}"),
        };
        let mut buf = handle.to_le_bytes().to_vec();
        buf.extend(u16::from(property).to_le_bytes());
        buf.extend(data_type.to_le_bytes());
        buf.extend(bytes);
        buf
    }

    /// Parse elements the way the camera's dataset would arrive.
    fn parsed(elements: &[Vec<u8>]) -> Vec<ObjectPropListElement> {
        let mut buf = (elements.len() as u32).to_le_bytes().to_vec();
        for e in elements {
            buf.extend(e);
        }
        ObjectPropListElement::list_from_bytes(&buf).unwrap()
    }

    /// Everything about one file in DCIM/100MEDIA (handle 2), as a camera answers.
    fn file(handle: u32, name: &str, size: u64) -> Vec<Vec<u8>> {
        use ObjectPropertyCode as P;
        vec![
            element(handle, P::StorageId, PropertyValue::Uint32(STORAGE)),
            element(handle, P::ParentObject, PropertyValue::Uint32(2)),
            element(handle, P::ObjectFormat, PropertyValue::Uint16(0x3801)),
            element(
                handle,
                P::ObjectFileName,
                PropertyValue::String(name.into()),
            ),
            element(handle, P::ObjectSize, PropertyValue::Uint64(size)),
            element(handle, P::ProtectionStatus, PropertyValue::Uint16(0)),
            element(
                handle,
                P::DateCreated,
                PropertyValue::String("20261105T121328".into()),
            ),
            element(
                handle,
                P::DateModified,
                PropertyValue::String("20261105T121329".into()),
            ),
        ]
    }

    fn folder(handle: u32, parent: u32, name: &str) -> Vec<Vec<u8>> {
        use ObjectPropertyCode as P;
        vec![
            element(handle, P::ParentObject, PropertyValue::Uint32(parent)),
            element(handle, P::ObjectFormat, PropertyValue::Uint16(0x3001)),
            element(
                handle,
                P::ObjectFileName,
                PropertyValue::String(name.into()),
            ),
            element(handle, P::ProtectionStatus, PropertyValue::Uint16(0)),
        ]
    }

    #[test]
    fn requests_name_every_object_and_one_property() {
        assert_eq!(
            params(ObjectPropertyCode::ObjectFileName),
            [0xFFFF_FFFF, 0, 0xDC07, 0, 0xFFFF_FFFF]
        );
    }

    #[test]
    fn answers_fold_into_one_description_per_object() {
        let mut answer = folder(1, 0xFFFF_FFFF, "DCIM");
        answer.extend(folder(2, 1, "100MEDIA"));
        answer.extend(file(10, "R0001911.JPG", 5_000_000_000));
        let mut protected = file(11, "R0001912.DNG", 30_000_000);
        protected[5] = element(
            11,
            ObjectPropertyCode::ProtectionStatus,
            PropertyValue::Uint16(1),
        );
        answer.extend(protected);
        let objects = objects(parsed(&answer), STORAGE).unwrap();
        assert_eq!(objects.len(), 4);

        let jpeg = &objects[&10];
        assert_eq!(jpeg.filename, "R0001911.JPG");
        assert_eq!(jpeg.size, 5_000_000_000, "64-bit sizes as they are");
        assert_eq!(jpeg.parent, ObjectHandle(2));
        assert_eq!(jpeg.format, ObjectFormatCode::from(0x3801));
        assert_eq!(jpeg.storage_id, StorageId(STORAGE));
        assert_eq!(jpeg.protection_status, ProtectionStatus::None);
        assert!(jpeg.created.is_some() && jpeg.modified.is_some());
        assert_eq!(objects[&11].protection_status, ProtectionStatus::ReadOnly);
        // Folders need no size, and the listing's storage stands in for a missing one.
        let dcim = &objects[&1];
        assert!(dcim.is_folder());
        assert_eq!(dcim.storage_id, StorageId(STORAGE));
    }

    #[test]
    fn objects_described_in_part_are_left_for_getobjectinfo() {
        let mut answer = file(10, "R0000010.JPG", 100);
        let mut nameless = file(11, "R0000011.JPG", 100);
        nameless.remove(3);
        answer.extend(nameless);
        let mut sizeless = file(12, "R0000012.JPG", 100);
        sizeless.remove(4);
        answer.extend(sizeless);
        // Another storage's objects are none of this listing's business.
        let mut elsewhere = file(13, "R0000013.JPG", 100);
        elsewhere[0] = element(
            13,
            ObjectPropertyCode::StorageId,
            PropertyValue::Uint32(0x0001_0001),
        );
        answer.extend(elsewhere);
        let objects = objects(parsed(&answer), STORAGE).unwrap();
        let mut handles: Vec<u32> = objects.keys().copied().collect();
        handles.sort_unstable();
        assert_eq!(handles, [10]);
    }

    #[test]
    fn answers_without_a_needed_property_are_not_used() {
        // No protection status for anyone: a protected file would look deletable.
        let answer: Vec<Vec<u8>> = file(10, "R0000010.JPG", 100)
            .into_iter()
            .enumerate()
            .filter(|(i, _)| *i != 5)
            .map(|(_, e)| e)
            .collect();
        let err = objects(parsed(&answer), STORAGE).unwrap_err();
        assert!(err.contains("ProtectionStatus"), "{err}");

        // No dates at all: every file would sort as undated.
        let undated: Vec<Vec<u8>> = file(10, "R0000010.JPG", 100).into_iter().take(6).collect();
        let err = objects(parsed(&undated), STORAGE).unwrap_err();
        assert!(err.contains("Date"), "{err}");

        // A date property the camera answers as Undefined counts as missing.
        let mut answer = file(10, "R0000010.JPG", 100);
        answer.truncate(6);
        let mut undefined = 10u32.to_le_bytes().to_vec();
        undefined.extend(u16::from(ObjectPropertyCode::DateCreated).to_le_bytes());
        undefined.extend(u16::from(PropertyDataType::Undefined).to_le_bytes());
        answer.push(undefined);
        answer.push(element(
            10,
            ObjectPropertyCode::DateModified,
            PropertyValue::String("20261105T121329".into()),
        ));
        let objects = objects(parsed(&answer), STORAGE).unwrap();
        assert!(objects[&10].created.is_none());
        assert!(objects[&10].modified.is_some());
    }

    #[test]
    fn an_empty_answer_describes_nothing() {
        assert!(objects(Vec::new(), STORAGE).unwrap().is_empty());
    }
}
