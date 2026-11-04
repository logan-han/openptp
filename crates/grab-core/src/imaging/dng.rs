//! Embedded JPEG previews inside DNG (and other TIFF-based RAW) files.

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DngPreview {
    /// A complete JPEG stream (SOI..EOI).
    pub jpeg: Vec<u8>,
    pub width: u32,
    pub height: u32,
    /// Orientation from the DNG's IFD0 (1 when absent); the preview JPEG itself usually has
    /// no EXIF, so callers must apply this.
    pub orientation: u16,
}

/// Find the largest embedded JPEG preview (by pixel count) in a TIFF/DNG file.
///
/// Walks IFD0 and its chain, SubIFDs (tag 0x014A) and the EXIF IFD, considering
/// JPEG-compressed images (Compression 6 or 7, via StripOffsets/StripByteCounts or
/// JPEGInterchangeFormat/Length) that are not CFA/LinearRaw data. Falls back to scanning for
/// SOI markers and taking the largest stream that decodes. Robust against truncated or
/// malicious input: never panics, never reads out of bounds, bounded work.
/// Returns `None` if nothing usable is found.
pub fn dng_preview(bytes: &[u8]) -> Option<DngPreview> {
    let _ = bytes;
    todo!("imaging agent")
}
