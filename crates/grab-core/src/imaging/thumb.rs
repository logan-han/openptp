//! Thumbnails and previews.

use crate::error::CoreResult;

/// Extract the embedded thumbnail from the *start* of a file: the EXIF IFD1 JPEG thumbnail
/// of a JPEG, or a small JPEG preview in a DNG's IFD0/SubIFDs when it lies within `head`.
/// Returns the JPEG bytes as stored (not rotated). `None` if not present in `head`.
pub fn embedded_thumbnail(head: &[u8]) -> Option<Vec<u8>> {
    let _ = head;
    todo!("imaging agent")
}

/// Decode an image (JPEG or PNG), apply `orientation` (1..=8; 1 = none), downscale so the
/// long edge is at most `max_edge` (never upscale) with a good-quality filter, and encode a
/// JPEG at `quality` without metadata. Fast path: when no rotation and no downscale is
/// needed and the input is a JPEG, the input may be returned unchanged.
/// Performance target: a 26 MP JPEG to a 3200 px preview in < 600 ms (release, Apple M1).
pub fn render_jpeg(source: &[u8], orientation: u16, max_edge: u32, quality: u8) -> CoreResult<Vec<u8>> {
    let _ = (source, orientation, max_edge, quality);
    todo!("imaging agent")
}
