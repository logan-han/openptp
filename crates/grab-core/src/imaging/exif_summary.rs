//! Reading EXIF for the info panel and for orientation.

use crate::model::ExifSummary;

/// EXIF summary from a JPEG (APP1 Exif) or TIFF/DNG file. Works on a *prefix* of the file
/// (the media pipeline only reads the first ~128 KiB): tags whose data lies beyond the
/// buffer are skipped. `None` when there is no readable EXIF.
pub fn exif_summary(bytes: &[u8]) -> Option<ExifSummary> {
    let _ = bytes;
    todo!("imaging agent")
}

/// EXIF orientation (1..=8) of a JPEG or TIFF/DNG prefix; `None` when absent or invalid.
pub fn orientation_of(bytes: &[u8]) -> Option<u16> {
    let _ = bytes;
    todo!("imaging agent")
}
