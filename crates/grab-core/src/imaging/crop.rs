//! Crop / rotate / flip at full resolution and re-encode as JPEG.

use crate::error::CoreResult;
use crate::model::{FileFormat, NormRect};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CropParams {
    /// In the displayed frame: after EXIF orientation, rotation, flip.
    pub rect: NormRect,
    /// Clockwise quarter turns 0..=3 (values >3 are taken modulo 4).
    pub rotate_quarter_turns: u8,
    pub flip_horizontal: bool,
    /// JPEG quality 1..=100 (clamped).
    pub quality: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CroppedImage {
    pub jpeg: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

/// Decode `source`, apply its EXIF orientation, then rotation, then flip, then crop to
/// `params.rect` (clamped to the image, at least 1x1 px), and encode a baseline JPEG.
///
/// - `FileFormat::Jpeg`: metadata is carried over. EXIF is copied with Orientation set to 1,
///   PixelXDimension/PixelYDimension updated and the IFD1 thumbnail dropped (it would show
///   the uncropped picture); an ICC profile (APP2 ICC_PROFILE) is copied verbatim. XMP and
///   MPF segments are dropped.
/// - `FileFormat::Dng`: crops the largest embedded preview (see `dng::dng_preview`), using
///   the DNG's IFD0 orientation. EXIF is rebuilt minimally if practical (Make, Model,
///   DateTimeOriginal), otherwise omitted.
/// - `FileFormat::Png`: decoded and cropped, no metadata.
/// - Anything else: `Err(Unsupported)`.
pub fn crop_image(source: &[u8], format: FileFormat, params: &CropParams) -> CoreResult<CroppedImage> {
    let _ = (source, format, params);
    todo!("imaging agent")
}
