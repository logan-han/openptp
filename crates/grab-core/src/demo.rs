//! Generated demo photos so the app can be tried (and screenshotted, and tested) without a
//! camera. Synthetic images only: no third-party pictures in the repo.

use std::path::Path;

use crate::error::CoreResult;

/// Fill `dir` with a demo camera layout if it has no storages yet:
/// - `Internal memory/DCIM/100RICOH/`: ~18 shots over three days, a few RAW+JPEG pairs
///   (DNG with an embedded preview), one portrait (EXIF orientation 6), one protected-looking
///   name, and one small `.MOV` placeholder.
/// - `SD card/DCIM/101RICOH/`: ~6 JPEGs.
/// Files get EXIF (Make "RICOH IMAGING COMPANY, LTD.", Model "GR IV", exposure values,
/// DateTimeOriginal) and matching file modification times. Images are ~3000x2000 so crops
/// and previews are realistic, generated quickly (well under 5 s total in release builds).
/// Returns `Ok(())` without touching anything when demo content already exists.
pub fn ensure_demo_assets(dir: &Path) -> CoreResult<()> {
    let _ = dir;
    todo!("mock-catalog agent")
}
