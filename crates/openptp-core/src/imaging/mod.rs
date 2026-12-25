//! Pure image functions: no camera, no disk. Everything takes and returns bytes so it is
//! easy to test with `fixtures`.
//!
//! Orientation convention: EXIF orientation values 1..=8. "Oriented" means the pixels have
//! been transformed so the image displays correctly with orientation 1.
//!
//! Everything here is synchronous and CPU-bound (decoding a 26 MP JPEG takes a good fraction
//! of a second), so async callers run it under `spawn_blocking`. Parsers never panic on
//! damaged or hostile input and do bounded work.

#![forbid(unsafe_code)]

pub mod crop;
pub mod dng;
pub mod exif_summary;
pub mod fixtures;
pub mod jpeg_meta;
pub mod raw;
pub mod thumb;

mod raster;
mod tiff;
mod tiff_writer;

pub use crop::{crop_image, crop_source_size, CropParams, CroppedImage};
pub use dng::PreviewLocation;
pub use exif_summary::{exif_summary, orientation_of};
pub use raw::{locate_previews, raw_preview, RawPreview};
pub use thumb::{embedded_thumbnail, full_size_jpeg, render_jpeg};

/// Long edge (px) of grid thumbnails produced by the media pipeline.
pub const THUMB_MAX_EDGE: u32 = 320;
/// Long edge (px) of the preview shown in the viewer and crop editor.
pub const PREVIEW_MAX_EDGE: u32 = 3200;
