//! Pure image functions: no camera, no disk. Everything takes and returns bytes so it is
//! easy to test with `fixtures`.
//!
//! Orientation convention: EXIF orientation values 1..=8. "Oriented" means the pixels have
//! been transformed so the image displays correctly with orientation 1.

pub mod crop;
pub mod dng;
pub mod exif_summary;
pub mod fixtures;
pub mod jpeg_meta;
pub mod thumb;

pub use crop::{crop_image, CropParams, CroppedImage};
pub use dng::{dng_preview, locate_dng_previews, DngPreview, PreviewLocation};
pub use exif_summary::{exif_summary, orientation_of};
pub use thumb::{embedded_thumbnail, render_jpeg};

/// Long edge (px) of grid thumbnails produced by the media pipeline.
pub const THUMB_MAX_EDGE: u32 = 320;
/// Long edge (px) of the preview shown in the viewer and crop editor.
pub const PREVIEW_MAX_EDGE: u32 = 3200;
