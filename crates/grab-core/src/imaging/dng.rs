//! Embedded JPEG previews inside DNG (and other TIFF-based RAW) files.

use std::cmp::Reverse;

use super::exif_summary::{orientation_of, valid_orientation};
use super::jpeg_meta::{self, FrameInfo};
use super::raster::{self, SourceKind};
use super::tiff::{tag, Ifd, Tiff, PHOTOMETRIC_CFA, PHOTOMETRIC_LINEAR_RAW};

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

/// Previews reported per file; real DNGs have one to three.
const MAX_LOCATIONS: usize = 32;
/// Bounds on the SOI-scanning fallback, so a hostile file can't make it quadratic: SOI
/// signatures examined, streams walked to their end, and full decodes tried.
const MAX_SOI_CANDIDATES: usize = 4096;
const MAX_STREAM_WALKS: usize = 16;
const MAX_DECODE_ATTEMPTS: usize = 4;

/// Parse only the IFD structure from the *start* of a TIFF/DNG file (e.g. the first 256 KiB)
/// and list the JPEG previews it points to, largest first, plus the IFD0 orientation
/// (1 when absent). Previews may lie beyond `head`; the caller fetches them with a ranged
/// read, so a 40 MB DNG doesn't have to be downloaded to show its preview. IFDs that lie
/// beyond `head` are skipped. Empty when `head` isn't TIFF.
///
/// "Largest" is by the tagged pixel size, then by byte length. The locations are not
/// validated (the data usually isn't in `head`); `dng_preview` on the fetched bytes is.
pub fn locate_dng_previews(head: &[u8]) -> (Vec<PreviewLocation>, u16) {
    match Tiff::parse(head) {
        Some(tiff) => (
            preview_locations(&tiff),
            ifd0_orientation(&tiff).unwrap_or(1),
        ),
        None => (Vec::new(), 1),
    }
}

/// Find the largest embedded JPEG preview (by pixel count) in a TIFF/DNG file.
///
/// Walks IFD0 and its chain, SubIFDs (tag 0x014A) and the EXIF IFD, considering
/// JPEG-compressed images (Compression 6 or 7, via StripOffsets/StripByteCounts or
/// JPEGInterchangeFormat/Length) that are not CFA/LinearRaw data. Falls back to scanning for
/// SOI markers and taking the largest stream that decodes. Robust against truncated or
/// malicious input: never panics, never reads out of bounds, bounded work.
/// Returns `None` if nothing usable is found.
///
/// A tagged preview counts when it is a complete, self-contained baseline or progressive
/// 8-bit stream; its size comes from its frame header. For input that isn't TIFF at all, the
/// orientation is the found stream's own EXIF orientation.
pub fn dng_preview(bytes: &[u8]) -> Option<DngPreview> {
    let tiff = Tiff::parse(bytes);
    let tagged = tiff.as_ref().and_then(|t| {
        preview_locations(t)
            .iter()
            .filter_map(|loc| stream_at(bytes, loc.offset, loc.length))
            .max_by_key(|(stream, frame)| (frame.pixels(), stream.len()))
    });
    let (stream, frame) = match tagged {
        Some(found) => found,
        None => scan_for_jpeg(bytes)?,
    };
    let orientation = match &tiff {
        Some(t) => ifd0_orientation(t).unwrap_or(1),
        None => orientation_of(stream).unwrap_or(1),
    };
    Some(DngPreview {
        jpeg: stream.to_vec(),
        width: frame.width,
        height: frame.height,
        orientation,
    })
}

pub(crate) fn ifd0_orientation(tiff: &Tiff) -> Option<u16> {
    let ifd0 = tiff.ifd(tiff.ifd0_offset())?;
    tiff.first_uint(&ifd0, tag::ORIENTATION)
        .and_then(valid_orientation)
}

/// JPEG previews of every image IFD, largest first, without duplicates.
pub(crate) fn preview_locations(tiff: &Tiff) -> Vec<PreviewLocation> {
    let mut out: Vec<PreviewLocation> = Vec::new();
    for ifd in tiff.image_ifds() {
        if let Some(loc) = jpeg_location(tiff, &ifd) {
            if !out.iter().any(|o| o.offset == loc.offset) {
                out.push(loc);
            }
            if out.len() >= MAX_LOCATIONS {
                break;
            }
        }
    }
    out.sort_by_key(|l| Reverse((u64::from(l.width) * u64::from(l.height), l.length)));
    out
}

/// The JPEG stream an IFD points at, when the IFD describes a viewable picture rather than
/// raw sensor data, a transparency mask, a depth map or an abbreviated stream that needs
/// shared tables.
pub(crate) fn jpeg_location(tiff: &Tiff, ifd: &Ifd) -> Option<PreviewLocation> {
    if tiff
        .first_uint(ifd, tag::PHOTOMETRIC)
        .is_some_and(|p| p == PHOTOMETRIC_CFA || p == PHOTOMETRIC_LINEAR_RAW)
    {
        return None;
    }
    // NewSubFileType bits 2..4: transparency mask, depth map, enhanced image data.
    if tiff.first_uint(ifd, tag::NEW_SUBFILE_TYPE).unwrap_or(0) & 0b1_1100 != 0 {
        return None;
    }
    if tiff
        .first_uint(ifd, tag::BITS_PER_SAMPLE)
        .is_some_and(|b| b > 8)
        || ifd.find(tag::JPEG_TABLES).is_some()
    {
        return None;
    }
    let interchange = tiff
        .first_uint(ifd, tag::JPEG_INTERCHANGE_FORMAT)
        .zip(tiff.first_uint(ifd, tag::JPEG_INTERCHANGE_FORMAT_LENGTH));
    let (offset, length) = match interchange {
        Some(found) => found,
        None => {
            if !matches!(tiff.first_uint(ifd, tag::COMPRESSION), Some(6 | 7))
                || ifd.find(tag::TILE_OFFSETS).is_some()
            {
                return None;
            }
            // A JPEG preview is a single stream; several strips would be several streams.
            let offsets = ifd.find(tag::STRIP_OFFSETS)?;
            let counts = ifd.find(tag::STRIP_BYTE_COUNTS)?;
            if offsets.count != 1 || counts.count != 1 {
                return None;
            }
            (tiff.uint(&offsets, 0)?, tiff.uint(&counts, 0)?)
        }
    };
    if offset < 8 || length < 4 {
        return None;
    }
    Some(PreviewLocation {
        offset: u64::from(offset),
        length: u64::from(length),
        width: tiff.first_uint(ifd, tag::IMAGE_WIDTH).unwrap_or(0),
        height: tiff.first_uint(ifd, tag::IMAGE_LENGTH).unwrap_or(0),
    })
}

/// The complete JPEG stream of a decodable kind at `offset..offset + length` of `data`,
/// trimmed to its EOI (strips are often padded).
pub(crate) fn stream_at(data: &[u8], offset: u64, length: u64) -> Option<(&[u8], FrameInfo)> {
    let start = usize::try_from(offset).ok()?;
    let end = start.checked_add(usize::try_from(length).ok()?)?;
    validated_stream(data.get(start..end)?)
}

/// `data` starts with a self-contained baseline or progressive 8-bit JPEG stream that ends
/// within it; returns the stream and its frame header.
pub(crate) fn validated_stream(data: &[u8]) -> Option<(&[u8], FrameInfo)> {
    if !jpeg_meta::is_jpeg(data) {
        return None;
    }
    let frame = jpeg_meta::frame_info(data).filter(FrameInfo::is_decodable)?;
    if !jpeg_meta::has_quant_tables(data) {
        return None;
    }
    let len = jpeg_meta::stream_len(data)?;
    Some((&data[..len], frame))
}

/// Fallback for files whose tags lead nowhere useful: every SOI signature is a candidate,
/// complete decodable streams are collected (skipping past each one, so thumbnails nested in
/// a preview's EXIF aren't counted), and the largest that actually decodes wins.
fn scan_for_jpeg(bytes: &[u8]) -> Option<(&[u8], FrameInfo)> {
    let mut found: Vec<(usize, usize, FrameInfo)> = Vec::new();
    let (mut pos, mut candidates, mut walks) = (0usize, 0usize, 0usize);
    while let Some(start) = find_soi(bytes, pos) {
        candidates += 1;
        if candidates > MAX_SOI_CANDIDATES || walks >= MAX_STREAM_WALKS {
            break;
        }
        let rest = &bytes[start..];
        let frame = jpeg_meta::frame_info(rest).filter(FrameInfo::is_decodable);
        if let Some(frame) = frame.filter(|_| jpeg_meta::has_quant_tables(rest)) {
            walks += 1;
            if let Some(len) = jpeg_meta::stream_len(rest) {
                found.push((start, len, frame));
                pos = start + len;
                continue;
            }
        }
        pos = start + 2;
    }
    found.sort_by_key(|(_, len, frame)| Reverse((frame.pixels(), *len)));
    found
        .into_iter()
        .take(MAX_DECODE_ATTEMPTS)
        .map(|(start, len, frame)| (&bytes[start..start + len], frame))
        .find(|(stream, _)| raster::decode(stream, SourceKind::Jpeg).is_ok())
}

/// Offset of the next "FF D8 FF" at or after `from`.
fn find_soi(bytes: &[u8], mut from: usize) -> Option<usize> {
    loop {
        from += bytes.get(from..)?.iter().position(|&b| b == 0xFF)?;
        match bytes.get(from + 1..from + 3)? {
            [0xD8, 0xFF] => return Some(from),
            _ => from += 1,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tiff::ByteOrder;
    use super::super::tiff_writer::{build, IfdBuilder, Value};
    use super::*;

    fn jpeg_ifd(photometric: u32, subfile: u32) -> IfdBuilder {
        let mut ifd = IfdBuilder::new();
        ifd.long(tag::NEW_SUBFILE_TYPE, subfile)
            .long(tag::IMAGE_WIDTH, 64)
            .long(tag::IMAGE_LENGTH, 48)
            .short(tag::COMPRESSION, 7)
            .long(tag::PHOTOMETRIC, photometric)
            .set(
                tag::STRIP_OFFSETS,
                Value::Data(vec![0xFF, 0xD8, 0xFF, 0xD9]),
            )
            .long(tag::STRIP_BYTE_COUNTS, 4);
        ifd
    }

    fn locations(sub_ifds: Vec<IfdBuilder>) -> Vec<PreviewLocation> {
        let mut ifd0 = IfdBuilder::new();
        ifd0.short(tag::ORIENTATION, 5)
            .set(tag::SUB_IFDS, Value::Ifds(sub_ifds));
        locate_dng_previews(&build(ByteOrder::Little, &ifd0)).0
    }

    #[test]
    fn raw_data_masks_and_abbreviated_streams_are_not_previews() {
        assert_eq!(locations(vec![jpeg_ifd(6, 1)]).len(), 1);
        assert_eq!(
            locations(vec![jpeg_ifd(2, 0x10001)]).len(),
            1,
            "DNG alternative previews count"
        );
        assert!(
            locations(vec![jpeg_ifd(PHOTOMETRIC_CFA, 0)]).is_empty(),
            "lossless JPEG raw data"
        );
        assert!(locations(vec![jpeg_ifd(PHOTOMETRIC_LINEAR_RAW, 0)]).is_empty());
        assert!(
            locations(vec![jpeg_ifd(6, 4)]).is_empty(),
            "transparency mask"
        );
        let mut deep = jpeg_ifd(6, 1);
        deep.set(tag::BITS_PER_SAMPLE, Value::Shorts(vec![16]));
        assert!(locations(vec![deep]).is_empty());
        let mut abbreviated = jpeg_ifd(6, 1);
        abbreviated.set(
            tag::JPEG_TABLES,
            Value::Undefined(vec![0xFF, 0xD8, 0xFF, 0xD9]),
        );
        assert!(locations(vec![abbreviated]).is_empty());
        let mut striped = jpeg_ifd(6, 1);
        striped
            .set(tag::STRIP_OFFSETS, Value::Longs(vec![100, 200]))
            .set(tag::STRIP_BYTE_COUNTS, Value::Longs(vec![50, 50]));
        assert!(
            locations(vec![striped]).is_empty(),
            "several strips are several streams"
        );
        let mut uncompressed = jpeg_ifd(2, 1);
        uncompressed.short(tag::COMPRESSION, 1);
        assert!(locations(vec![uncompressed]).is_empty());
    }

    #[test]
    fn interchange_format_thumbnails_in_the_ifd_chain_are_found() {
        let mut ifd1 = IfdBuilder::new();
        ifd1.short(tag::COMPRESSION, 6)
            .set(
                tag::JPEG_INTERCHANGE_FORMAT,
                Value::Data(vec![0xFF, 0xD8, 0xFF, 0xD9, 0, 0]),
            )
            .long(tag::JPEG_INTERCHANGE_FORMAT_LENGTH, 6);
        let mut ifd0 = IfdBuilder::new();
        ifd0.short(tag::ORIENTATION, 3).set_next(ifd1);
        let file = build(ByteOrder::Big, &ifd0);
        let (locations, orientation) = locate_dng_previews(&file);
        assert_eq!(orientation, 3);
        assert_eq!(locations.len(), 1);
        assert_eq!(
            (locations[0].width, locations[0].height, locations[0].length),
            (0, 0, 6)
        );
        let at = locations[0].offset as usize;
        assert_eq!(&file[at..at + 4], &[0xFF, 0xD8, 0xFF, 0xD9]);
    }

    #[test]
    fn finds_soi_signatures() {
        assert_eq!(find_soi(b"\x00\xFF\xD8\xFF", 0), Some(1));
        assert_eq!(find_soi(b"\xFF\xFF\xD8\xFF", 0), Some(1));
        assert_eq!(find_soi(b"\xFF\xD8\xFE\xFF\xD8\xFF", 0), Some(3));
        assert_eq!(find_soi(b"\xFF\xD8\xFF", 1), None);
        assert_eq!(find_soi(b"\xFF\xD8", 0), None);
        assert_eq!(find_soi(b"", 5), None);
    }
}
