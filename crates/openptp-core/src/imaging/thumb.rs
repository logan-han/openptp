//! Thumbnails and previews.

use image::{DynamicImage, GenericImageView, RgbImage};

use super::dng::{self, jpeg_location, stream_at};
use super::exif_summary::{orientation_of, valid_orientation};
use super::jpeg_meta::{self, FrameInfo};
use super::raster::{self, SourceKind, Transform};
use super::raw;
use super::tiff::{tag, Ifd, Tiff};
use super::THUMB_MAX_EDGE;
use crate::error::{CoreError, CoreResult};

/// Uncompressed thumbnails we re-encode; real ones are at most 256x256.
const MAX_RGB_THUMB_PIXELS: u64 = 1024 * 1024;
const MAX_STRIPS: usize = 4096;
const RGB_THUMB_QUALITY: u8 = 90;
/// ICC profiles up to this size are carried into rendered previews so colours stay right;
/// typical display profiles are a few KiB, and the cap keeps a giant print profile from
/// bloating every cached thumbnail.
const MAX_PREVIEW_ICC_LEN: usize = 64 * 1024;
/// The biggest picture shown at full size. A webview takes four bytes for each pixel, so this is
/// about 500 MB; the largest cameras that save JPEGs make about 100 megapixels.
const MAX_FULL_PIXELS: u64 = 125_000_000;

/// Extract the embedded thumbnail from the *start* of a file: the EXIF IFD1 JPEG thumbnail
/// of a JPEG, or a small JPEG preview in a DNG's IFD0/SubIFDs when it lies within `head`, or the
/// one other RAW files keep elsewhere (`raw::thumbnail_source`).
/// Returns the JPEG bytes as stored (not rotated). `None` if not present in `head`.
///
/// For TIFF/DNG, the smallest complete JPEG in `head` that still fills a grid tile
/// (`THUMB_MAX_EDGE`) wins, else the largest one there. Without any, an uncompressed 8-bit RGB
/// thumbnail (IFD0's in a DNG) is encoded as JPEG; JPEGs with an uncompressed IFD1 thumbnail
/// get the same treatment.
pub fn embedded_thumbnail(head: &[u8]) -> Option<Vec<u8>> {
    if jpeg_meta::is_jpeg(head) {
        let tiff = Tiff::parse(jpeg_meta::exif_tiff(head)?)?;
        let ifd0 = tiff.ifd(tiff.ifd0_offset())?;
        let ifd1 = tiff.ifd(ifd0.next.filter(|&o| o != 0)?)?;
        let jpeg = jpeg_location(&tiff, &ifd1)
            .and_then(|loc| stream_at(tiff.data(), loc.offset, loc.length));
        return match jpeg {
            Some((stream, _)) => Some(stream.to_vec()),
            None => rgb_thumbnail(&tiff, &ifd1),
        };
    }

    tiff_thumbnail(head).or_else(|| {
        let jpeg = raw::thumbnail_source(head)?;
        // A small picture by itself, or a big one with a thumbnail in its EXIF.
        match dng::validated_stream(jpeg) {
            Some((stream, frame)) if !fills_tile(&frame) => Some(stream.to_vec()),
            _ => embedded_thumbnail(jpeg),
        }
    })
}

/// Whether a picture is big enough for a grid tile.
fn fills_tile(frame: &FrameInfo) -> bool {
    frame.width.max(frame.height) >= THUMB_MAX_EDGE
}

fn tiff_thumbnail(head: &[u8]) -> Option<Vec<u8>> {
    let tiff = Tiff::parse(head)?;
    let ifds = tiff.image_ifds();
    let jpegs: Vec<(&[u8], FrameInfo)> = ifds
        .iter()
        .filter_map(|ifd| jpeg_location(&tiff, ifd))
        .filter_map(|loc| stream_at(head, loc.offset, loc.length))
        .collect();
    let best = jpegs
        .iter()
        .filter(|(_, f)| fills_tile(f))
        .min_by_key(|(s, f)| (f.pixels(), s.len()))
        .or_else(|| jpegs.iter().max_by_key(|(s, f)| (f.pixels(), s.len())));
    match best {
        Some((stream, _)) => Some(stream.to_vec()),
        None => ifds.iter().find_map(|ifd| rgb_thumbnail(&tiff, ifd)),
    }
}

/// An uncompressed 8-bit RGB image (Compression 1, Photometric 2, 3 samples, chunky) whose
/// strips all lie in the buffer, encoded as JPEG.
fn rgb_thumbnail(tiff: &Tiff, ifd: &Ifd) -> Option<Vec<u8>> {
    let u = |t: u16| tiff.first_uint(ifd, t);
    let plain = u(tag::COMPRESSION).unwrap_or(1) == 1
        && u(tag::PHOTOMETRIC)? == 2
        && u(tag::SAMPLES_PER_PIXEL)? == 3
        && u(tag::PLANAR_CONFIGURATION).unwrap_or(1) == 1;
    if !plain
        || !tiff
            .uints(&ifd.find(tag::BITS_PER_SAMPLE)?, 4)?
            .iter()
            .all(|&b| b == 8)
    {
        return None;
    }
    let (w, h) = (u(tag::IMAGE_WIDTH)?, u(tag::IMAGE_LENGTH)?);
    if w == 0 || h == 0 || u64::from(w) * u64::from(h) > MAX_RGB_THUMB_PIXELS {
        return None;
    }
    let rows_per_strip = u(tag::ROWS_PER_STRIP).unwrap_or(h).clamp(1, h);
    let offsets = tiff.uints(&ifd.find(tag::STRIP_OFFSETS)?, MAX_STRIPS)?;
    let counts = tiff.uints(&ifd.find(tag::STRIP_BYTE_COUNTS)?, MAX_STRIPS)?;
    let strips = h.div_ceil(rows_per_strip) as usize;
    if offsets.len() < strips || counts.len() < strips {
        return None;
    }
    let row_bytes = w as usize * 3;
    let mut pixels = Vec::with_capacity(row_bytes * h as usize);
    for (i, (&offset, &count)) in offsets.iter().zip(&counts).take(strips).enumerate() {
        let rows = rows_per_strip.min(h - i as u32 * rows_per_strip) as usize;
        let need = rows * row_bytes;
        if (count as usize) < need {
            return None;
        }
        let start = offset as usize;
        pixels.extend_from_slice(tiff.data().get(start..start.checked_add(need)?)?);
    }
    let img = RgbImage::from_raw(w, h, pixels)?;
    raster::encode_jpeg(&DynamicImage::ImageRgb8(img), RGB_THUMB_QUALITY, None, None).ok()
}

/// Decode an image (JPEG or PNG), apply `orientation` (1..=8; 1 = none), downscale so the
/// long edge is at most `max_edge` (never upscale) with a good-quality filter, and encode a
/// JPEG at `quality` without metadata. Fast path: when no rotation and no downscale is
/// needed and the input is a JPEG, the input may be returned unchanged.
/// Performance target: a 26 MP JPEG to a 3200 px preview in < 600 ms (release, Apple M1).
///
/// The filter is Lanczos3, applied before the rotation so the rotation moves fewer pixels.
/// "Without metadata" means no EXIF, XMP or thumbnails; the source's ICC profile (a JPEG's
/// APP2 segments or a PNG's iCCP chunk, up to 64 KiB) is kept so wide-gamut pictures keep
/// their colours. The fast path applies only to complete baseline/progressive JPEGs with one
/// or three components and no EXIF rotation of their own. Orientation values outside 1..=8
/// are treated as 1. A picture too big to decode is `Err(Unsupported)` saying so.
pub fn render_jpeg(
    source: &[u8],
    orientation: u16,
    max_edge: u32,
    quality: u8,
) -> CoreResult<Vec<u8>> {
    let kind = raster::sniff(source).ok_or_else(|| {
        CoreError::unsupported("This file type can't be previewed.")
            .with_detail("not a JPEG or PNG stream")
    })?;
    let transform = Transform::from_exif(orientation);
    let max_edge = max_edge.max(1);
    if kind == SourceKind::Jpeg
        && transform == Transform::IDENTITY
        && can_pass_through(source, max_edge)
    {
        return Ok(source.to_vec());
    }

    let (img, icc) = raster::decode_with_icc(source, kind)?;
    let icc = icc.filter(|p| p.len() <= MAX_PREVIEW_ICC_LEN);
    let img = raster::flatten(img);
    let (w, h) = raster::fit_within(img.width(), img.height(), max_edge);
    let img = if (w, h) == img.dimensions() {
        img
    } else {
        raster::resize(&img, w, h)?
    };
    raster::encode_jpeg(&transform.apply(img), quality, None, icc.as_deref())
}

/// The JPEG at the start of `source`, for showing every pixel of it: the picture data is as it
/// was, and in place of its own EXIF it says only `orientation` (1..=8), by which a viewer turns
/// it upright. A stream that viewers don't decode is `Err(Image)`, and a picture that would take
/// them too much memory `Err(Unsupported)`.
pub fn full_size_jpeg(source: &[u8], orientation: u16) -> CoreResult<Vec<u8>> {
    let (stream, frame) = dng::validated_stream(source).ok_or_else(|| {
        CoreError::image("This photo can't be shown at full size.")
            .with_detail("not a complete baseline or progressive 8-bit JPEG stream")
    })?;
    if frame.pixels() > MAX_FULL_PIXELS {
        return Err(
            CoreError::unsupported("This photo is too large to show at full size.").with_detail(
                format!(
                    "{}x{} is over {MAX_FULL_PIXELS} pixels",
                    frame.width, frame.height
                ),
            ),
        );
    }
    let orientation = valid_orientation(u32::from(orientation)).unwrap_or(1);
    Ok(jpeg_meta::with_only_orientation(stream, orientation))
}

/// A JPEG can be served as it is when it already fits, displays upright without help, and is
/// a complete stream of a kind every viewer decodes.
fn can_pass_through(source: &[u8], max_edge: u32) -> bool {
    jpeg_meta::frame_info(source).is_some_and(|f| {
        f.is_decodable() && matches!(f.components, 1 | 3) && f.width.max(f.height) <= max_edge
    }) && orientation_of(source).unwrap_or(1) == 1
        && jpeg_meta::stream_len(source).is_some()
}
