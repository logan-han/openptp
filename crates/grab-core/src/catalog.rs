//! Turning a flat list of camera files into grid items.

use crate::model::{CameraFile, CatalogOptions, PhotoItem};

/// Group files into items and sort newest first (capture date, then modified date, then
/// filename descending; undated items last).
///
/// With `pair_raw_jpeg`, files in the same storage + folder whose stems match
/// case-insensitively ("R0001234.JPG" + "R0001234.DNG") become one item whose primary is
/// the JPEG. Videos and other files are never paired with photos. Every input file appears
/// in exactly one item.
pub fn build_items(files: &[CameraFile], opts: CatalogOptions) -> Vec<PhotoItem> {
    let _ = (files, opts);
    todo!("mock-catalog agent")
}

/// Item id for a storage + primary handle: "<storage_id>:<handle>".
pub fn item_id(storage_id: u32, primary: u32) -> String {
    format!("{storage_id}:{primary}")
}
