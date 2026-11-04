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

/// Where an embedded JPEG preview lives inside a TIFF/DNG file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PreviewLocation {
    /// Absolute byte offset of the JPEG stream in the file.
    pub offset: u64,
    pub length: u64,
    /// From the IFD tags; 0 when unknown.
    pub width: u32,
    pub height: u32,
}

/// Parse only the IFD structure from the *start* of a TIFF/DNG file (e.g. the first 256 KiB)
/// and list the JPEG previews it points to, largest first, plus the IFD0 orientation
/// (1 when absent). Previews may lie beyond `head`; the caller fetches them with a ranged
/// read, so a 40 MB DNG doesn't have to be downloaded to show its preview. IFDs that lie
/// beyond `head` are skipped. Empty when `head` isn't TIFF.
pub fn locate_dng_previews(head: &[u8]) -> (Vec<PreviewLocation>, u16) {
    let _ = head;
    todo!("imaging agent")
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
