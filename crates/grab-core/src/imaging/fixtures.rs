//! Synthetic test/demo images with real metadata. Used by unit tests across the crate and by
//! `demo::ensure_demo_assets`, so it is part of the public API (not `cfg(test)`).

/// EXIF fields to embed in a fixture.
#[derive(Debug, Clone, PartialEq)]
pub struct FixtureExif {
    pub make: String,
    pub model: String,
    /// "YYYY:MM:DD HH:MM:SS" (EXIF format).
    pub date_time_original: String,
    pub orientation: u16,
    pub f_number: f32,
    /// Seconds, e.g. 1.0/250.0.
    pub exposure_time: f64,
    pub iso: u32,
    pub focal_length_mm: f32,
    pub focal_length_35mm: u32,
    /// Embed an IFD1 thumbnail (160x120-ish JPEG) like a real camera does.
    pub with_thumbnail: bool,
}

impl Default for FixtureExif {
    fn default() -> Self {
        Self {
            make: "RICOH IMAGING COMPANY, LTD.".into(),
            model: "RICOH GR IV".into(),
            date_time_original: "2026:11:01 09:30:00".into(),
            orientation: 1,
            f_number: 2.8,
            exposure_time: 1.0 / 250.0,
            iso: 200,
            focal_length_mm: 18.3,
            focal_length_35mm: 28,
            with_thumbnail: true,
        }
    }
}

/// A `width` x `height` JPEG with a deterministic, recognisable pattern derived from `seed`
/// (gradient + shapes + a corner marker so orientation/crop mistakes are detectable in
/// tests: the top-left 1/8 x 1/8 block is pure red, top-right pure green, bottom-left pure
/// blue in the *stored* pixel grid), plus EXIF from `exif`.
pub fn synthetic_jpeg(width: u32, height: u32, seed: u32, exif: &FixtureExif) -> Vec<u8> {
    let _ = (width, height, seed, exif);
    todo!("imaging agent")
}

/// A minimal but valid little-endian DNG: IFD0 with a small uncompressed RGB thumbnail
/// (NewSubFileType 1), Make/Model/Orientation/DateTime, a SubIFD with a tiny fake CFA raw
/// image, and a SubIFD holding `preview_jpeg` (Compression 7, NewSubFileType 1).
pub fn synthetic_dng(preview_jpeg: &[u8], preview_width: u32, preview_height: u32, exif: &FixtureExif) -> Vec<u8> {
    let _ = (preview_jpeg, preview_width, preview_height, exif);
    todo!("imaging agent")
}
