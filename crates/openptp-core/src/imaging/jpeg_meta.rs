//! Low-level JPEG marker segment handling and in-place EXIF patching.
//! Its API is internal to `imaging` and may change.
//!
//! Everything here works on untrusted bytes that may be a prefix of a file: walks are bounded
//! by the buffer and by a segment limit, and a truncated segment is reported as such rather
//! than read past the end.

use std::ops::Range;

use super::tiff::{field, tag, ByteOrder, Entry, Tiff};
use super::tiff_writer::{self, IfdBuilder};

pub(crate) const SOI: u8 = 0xD8;
pub(crate) const EOI: u8 = 0xD9;
pub(crate) const SOS: u8 = 0xDA;
pub(crate) const DQT: u8 = 0xDB;
pub(crate) const APP1: u8 = 0xE1;
pub(crate) const APP2: u8 = 0xE2;

const EXIF_HEADER: &[u8] = b"Exif\0";
const ICC_HEADER: &[u8] = b"ICC_PROFILE\0";
const MPF_HEADER: &[u8] = b"MPF\0";
/// Largest TIFF block that fits in one APP1 segment after the "Exif\0\0" header.
pub(crate) const MAX_EXIF_TIFF_LEN: usize = 65535 - 2 - 6;

/// Header segments examined before giving up. Real files have a few dozen (multi-chunk ICC
/// profiles included); the cap keeps a run of tiny bogus segments from costing much.
const MAX_SEGMENTS: usize = 1024;
/// Stray bytes tolerated between segments, like libjpeg's "extraneous bytes" warning.
const MAX_JUNK_BETWEEN_SEGMENTS: usize = 256;

pub(crate) fn is_jpeg(data: &[u8]) -> bool {
    data.len() >= 3 && data[0] == 0xFF && data[1] == SOI && data[2] == 0xFF
}

/// A marker segment of the JPEG header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Segment<'a> {
    pub marker: u8,
    /// Offset of the payload (after the two length bytes) from the start of the stream.
    pub payload_start: usize,
    /// The payload, cut short when the buffer ends inside the segment.
    pub payload: &'a [u8],
    /// The whole declared payload is in the buffer.
    pub complete: bool,
}

/// Iterates the header segments of the JPEG stream at the start of `data`, from the first
/// marker after SOI up to and including SOS. Stops at EOI, at anything that isn't a marker,
/// at a truncated segment and after `MAX_SEGMENTS` segments.
pub(crate) fn segments(data: &[u8]) -> Segments<'_> {
    let valid = data.len() >= 2 && data[0] == 0xFF && data[1] == SOI;
    Segments {
        data,
        pos: 2,
        done: !valid,
        seen: 0,
    }
}

pub(crate) struct Segments<'a> {
    data: &'a [u8],
    pos: usize,
    done: bool,
    seen: usize,
}

impl<'a> Iterator for Segments<'a> {
    type Item = Segment<'a>;

    fn next(&mut self) -> Option<Segment<'a>> {
        let marker_pos = loop {
            if self.done {
                return None;
            }
            self.seen += 1;
            if self.seen > MAX_SEGMENTS {
                self.done = true;
                return None;
            }
            let Some(marker_pos) = next_marker(self.data, self.pos) else {
                self.done = true;
                return None;
            };
            let marker = self.data[marker_pos];
            if marker == EOI || marker == SOI || marker == 0x00 {
                self.done = true;
                return None;
            }
            if !is_standalone(marker) {
                break marker_pos;
            }
            self.pos = marker_pos + 1;
        };
        let marker = self.data[marker_pos];
        let Some(len_bytes) = self.data.get(marker_pos + 1..marker_pos + 3) else {
            self.done = true;
            return None;
        };
        let len = usize::from(u16::from_be_bytes([len_bytes[0], len_bytes[1]]));
        if len < 2 {
            self.done = true;
            return None;
        }
        let payload_start = marker_pos + 3;
        let declared_end = payload_start + len - 2;
        let end = declared_end.min(self.data.len());
        let complete = declared_end <= self.data.len();
        if marker == SOS || !complete {
            self.done = true;
        }
        self.pos = declared_end;
        Some(Segment {
            marker,
            payload_start,
            payload: &self.data[payload_start.min(end)..end],
            complete,
        })
    }
}

/// Markers without a length field: TEM and the restart markers.
fn is_standalone(marker: u8) -> bool {
    marker == 0x01 || (0xD0..=0xD7).contains(&marker)
}

/// Position of the marker code byte of the next marker at or after `pos`, skipping fill bytes
/// and a bounded amount of junk.
fn next_marker(data: &[u8], mut pos: usize) -> Option<usize> {
    let junk_limit = pos.saturating_add(MAX_JUNK_BETWEEN_SEGMENTS);
    while *data.get(pos)? != 0xFF {
        pos += 1;
        if pos > junk_limit {
            return None;
        }
    }
    while *data.get(pos)? == 0xFF {
        pos += 1;
    }
    Some(pos)
}

/// The TIFF block of the first APP1 "Exif" segment, cut short when `data` is a prefix that
/// ends inside the segment.
pub(crate) fn exif_tiff(data: &[u8]) -> Option<&[u8]> {
    segments(data)
        .find(|s| s.marker == APP1 && s.payload.len() >= 6 && s.payload.starts_with(EXIF_HEADER))
        .map(|s| &s.payload[6..])
}

/// Copy of a JPEG stream whose only EXIF is `orientation`; the picture data and what decoding it
/// takes (tables, colour profile) stay as they are. The other APP1 segments go too, and so does
/// an APP2 "MPF" index: they describe the file the stream was in, by offsets that no longer hold.
pub(crate) fn with_only_orientation(stream: &[u8], orientation: u16) -> Vec<u8> {
    let mut ifd0 = IfdBuilder::new();
    ifd0.short(tag::ORIENTATION, orientation);
    let block = tiff_writer::build(ByteOrder::Big, &ifd0);
    let mut out = Vec::with_capacity(stream.len() + block.len() + 12);
    out.extend_from_slice(&[0xFF, SOI, 0xFF, APP1]);
    out.extend_from_slice(&(block.len() as u16 + 8).to_be_bytes());
    out.extend_from_slice(b"Exif\0\0");
    out.extend_from_slice(&block);
    let mut kept_to = 2;
    for s in segments(stream).filter(|s| s.complete) {
        if s.marker == APP1 || (s.marker == APP2 && s.payload.starts_with(MPF_HEADER)) {
            // The marker and the length take the four bytes before the payload.
            out.extend_from_slice(&stream[kept_to..s.payload_start - 4]);
            kept_to = s.payload_start + s.payload.len();
        }
    }
    out.extend_from_slice(&stream[kept_to.min(stream.len())..]);
    out
}

/// The ICC profile carried in APP2 "ICC_PROFILE" segments, reassembled in sequence order.
/// `None` when absent, or when the chunks are inconsistent (missing, duplicated, or
/// disagreeing on the total), since a spliced profile would be worse than none.
pub(crate) fn icc_profile(data: &[u8]) -> Option<Vec<u8>> {
    let mut chunks: Vec<(u8, u8, &[u8])> = Vec::new();
    for s in segments(data) {
        if s.marker == APP2
            && s.payload.len() >= ICC_HEADER.len() + 2
            && s.payload.starts_with(ICC_HEADER)
        {
            if !s.complete {
                return None;
            }
            let seq = s.payload[ICC_HEADER.len()];
            let total = s.payload[ICC_HEADER.len() + 1];
            chunks.push((seq, total, &s.payload[ICC_HEADER.len() + 2..]));
        }
    }
    match chunks.as_slice() {
        [] => None,
        // A lone chunk is unambiguous even when a writer numbered it oddly.
        [(_, _, data)] => (!data.is_empty()).then(|| data.to_vec()),
        _ => {
            let total = chunks[0].1;
            if total == 0
                || usize::from(total) != chunks.len()
                || chunks.iter().any(|c| c.1 != total)
            {
                return None;
            }
            chunks.sort_by_key(|c| c.0);
            if chunks
                .iter()
                .enumerate()
                .any(|(i, c)| usize::from(c.0) != i + 1)
            {
                return None;
            }
            Some(chunks.iter().flat_map(|c| c.2.iter().copied()).collect())
        }
    }
}

/// Frame header (SOFn) facts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FrameInfo {
    pub marker: u8,
    pub precision: u8,
    pub width: u32,
    pub height: u32,
    pub components: u8,
}

impl FrameInfo {
    /// Huffman-coded baseline, extended or progressive 8-bit frames: what the decoder and every
    /// viewer handle. Lossless (used for raw data), arithmetic-coded and hierarchical frames
    /// are not.
    pub(crate) fn is_decodable(&self) -> bool {
        matches!(self.marker, 0xC0..=0xC2)
            && self.precision == 8
            && self.width > 0
            && self.height > 0
            && matches!(self.components, 1 | 3 | 4)
    }

    pub(crate) fn pixels(&self) -> u64 {
        u64::from(self.width) * u64::from(self.height)
    }
}

fn is_sof(marker: u8) -> bool {
    matches!(marker, 0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF)
}

/// The first frame header of the JPEG stream at the start of `data`.
pub(crate) fn frame_info(data: &[u8]) -> Option<FrameInfo> {
    let s = segments(data).find(|s| is_sof(s.marker))?;
    let p = s.payload;
    if p.len() < 6 {
        return None;
    }
    Some(FrameInfo {
        marker: s.marker,
        precision: p[0],
        height: u32::from(u16::from_be_bytes([p[1], p[2]])),
        width: u32::from(u16::from_be_bytes([p[3], p[4]])),
        components: p[5],
    })
}

/// Whether the header defines at least one quantisation table, which a self-contained stream
/// must (abbreviated streams inside TIFF files rely on a separate JPEGTables tag).
pub(crate) fn has_quant_tables(data: &[u8]) -> bool {
    segments(data).any(|s| s.marker == DQT)
}

/// Length of the complete JPEG stream at the start of `data` (SOI through EOI inclusive), or
/// `None` when it doesn't end within `data`. Walks the header segments, then the
/// entropy-coded data of each scan (stuffed 0xFF00 bytes and restart markers are data), then
/// any segments between scans, as progressive files have. Linear in the stream length.
pub(crate) fn stream_len(data: &[u8]) -> Option<usize> {
    if data.len() < 4 || data[0] != 0xFF || data[1] != SOI {
        return None;
    }
    let mut pos = 2;
    let mut segments_seen = 0usize;
    loop {
        let m = next_marker(data, pos)?;
        let marker = data[m];
        match marker {
            EOI => return Some(m + 1),
            0x00 | SOI => return None,
            mk if is_standalone(mk) => pos = m + 1,
            _ => {
                segments_seen += 1;
                if segments_seen > MAX_SEGMENTS {
                    return None;
                }
                let len_bytes = data.get(m + 1..m + 3)?;
                let len = usize::from(u16::from_be_bytes([len_bytes[0], len_bytes[1]]));
                if len < 2 {
                    return None;
                }
                pos = m + 1 + len;
                if pos > data.len() {
                    return None;
                }
                if marker == SOS {
                    pos = skip_entropy_coded_data(data, pos)?;
                }
            }
        }
    }
}

/// Position of the first real marker (0xFF followed by anything but 0x00, a restart marker or
/// another 0xFF) at or after `pos`.
fn skip_entropy_coded_data(data: &[u8], mut pos: usize) -> Option<usize> {
    loop {
        pos += data.get(pos..)?.iter().position(|&b| b == 0xFF)?;
        match *data.get(pos + 1)? {
            0x00 | 0xD0..=0xD7 => pos += 2,
            0xFF => pos += 1,
            _ => return Some(pos),
        }
    }
}

/// Copy of an EXIF TIFF block adjusted for a re-encoded picture of `width` x `height` whose
/// pixels are already oriented:
/// - Orientation becomes 1 (written in its stored type);
/// - PixelXDimension/PixelYDimension, and IFD0 ImageWidth/ImageLength when present, get the
///   new size, honouring SHORT vs LONG;
/// - IFD0's next-IFD offset becomes 0, dropping the IFD1 thumbnail (it shows the uncropped
///   picture), and the thumbnail bytes are zeroed so it can't be recovered from the file.
///
/// Every change is made in place: no entry is added, removed or moved, so maker notes and
/// other offset-based data stay valid. Returns `None` when IFD0 can't be read completely or
/// the orientation can't be reset, so the caller drops EXIF instead of copying an
/// orientation that would rotate the new pixels a second time.
pub(crate) fn exif_for_output(tiff_block: &[u8], width: u32, height: u32) -> Option<Vec<u8>> {
    if tiff_block.len() > MAX_EXIF_TIFF_LEN {
        return None;
    }
    let tiff = Tiff::parse(tiff_block)?;
    let ifd0 = tiff.ifd(tiff.ifd0_offset())?;
    let next_pos = ifd0.next_pos?;
    let exif = tiff.child(&ifd0, tag::EXIF_IFD);
    let mut out = tiff_block.to_vec();

    // Damaged files can repeat a tag; readers disagree on which copy wins, so reset them all.
    for e in ifd0.entries.iter().filter(|e| e.tag == tag::ORIENTATION) {
        if !write_uint(&tiff, &mut out, e, 1) {
            return None;
        }
    }
    let dimensions = [(tag::IMAGE_WIDTH, width), (tag::IMAGE_LENGTH, height)];
    for e in &ifd0.entries {
        if let Some((_, v)) = dimensions.iter().find(|(t, _)| *t == e.tag) {
            write_uint(&tiff, &mut out, e, *v);
        }
    }
    if let Some(exif) = &exif {
        let dimensions = [
            (tag::PIXEL_X_DIMENSION, width),
            (tag::PIXEL_Y_DIMENSION, height),
        ];
        for e in &exif.entries {
            if let Some((_, v)) = dimensions.iter().find(|(t, _)| *t == e.tag) {
                write_uint(&tiff, &mut out, e, *v);
            }
        }
    }

    if let Some(ifd1) = ifd0.next.filter(|&o| o != 0).and_then(|o| tiff.ifd(o)) {
        // Never blank the tables just patched, whatever a damaged IFD1 claims.
        let tables: Vec<Range<usize>> = std::iter::once(&ifd0)
            .chain(exif.as_ref())
            .map(|i| i.offset..i.offset + 2 + i.entries.len() * 12 + 4)
            .collect();
        for range in thumbnail_ranges(&tiff, &ifd1) {
            if !tables
                .iter()
                .any(|t| t.start < range.end && range.start < t.end)
            {
                out[range].fill(0);
            }
        }
    }
    out[next_pos..next_pos + 4].fill(0);
    Some(out)
}

/// Byte ranges (clipped to the block) of the thumbnail image data an IFD1 points at: a JPEG
/// thumbnail (only when the bytes there really start one) or uncompressed strips.
fn thumbnail_ranges(tiff: &Tiff, ifd1: &super::tiff::Ifd) -> Vec<Range<usize>> {
    let len = tiff.data().len();
    let clip = |offset: u32, size: u32| {
        let start = usize::try_from(offset).ok()?.min(len);
        let end = start.saturating_add(usize::try_from(size).ok()?).min(len);
        (start >= 8 && end > start).then_some(start..end)
    };
    let mut ranges = Vec::new();
    if let (Some(off), Some(size)) = (
        tiff.first_uint(ifd1, tag::JPEG_INTERCHANGE_FORMAT),
        tiff.first_uint(ifd1, tag::JPEG_INTERCHANGE_FORMAT_LENGTH),
    ) {
        ranges.extend(clip(off, size).filter(|r| tiff.data()[r.clone()].starts_with(&[0xFF, SOI])));
    }
    if let (Some(offsets), Some(sizes)) = (
        ifd1.find(tag::STRIP_OFFSETS),
        ifd1.find(tag::STRIP_BYTE_COUNTS),
    ) {
        if let (Some(offsets), Some(sizes)) = (tiff.uints(&offsets, 1024), tiff.uints(&sizes, 1024))
        {
            ranges.extend(offsets.iter().zip(&sizes).filter_map(|(&o, &s)| clip(o, s)));
        }
    }
    ranges
}

/// Writes `value` as the first value of an integer entry, in the entry's own type and byte
/// order. Returns false (changing nothing) when the type isn't an unsigned integer, the value
/// doesn't fit it, or the value lies outside the block.
fn write_uint(tiff: &Tiff, out: &mut [u8], e: &Entry, value: u32) -> bool {
    let Some(range) = tiff.value_range(e) else {
        return false;
    };
    if e.count == 0 {
        return false;
    }
    let order = tiff.order();
    match e.typ {
        field::BYTE => match u8::try_from(value) {
            Ok(v) => out[range.start] = v,
            Err(_) => return false,
        },
        field::SHORT => match u16::try_from(value) {
            Ok(v) => out[range.start..range.start + 2].copy_from_slice(&order.u16_to(v)),
            Err(_) => return false,
        },
        field::LONG => out[range.start..range.start + 4].copy_from_slice(&order.u32_to(value)),
        _ => return false,
    }
    true
}

#[cfg(test)]
mod tests {
    use super::super::tiff::ByteOrder;
    use super::super::tiff_writer::{build, IfdBuilder, Value};
    use super::*;

    fn segment(marker: u8, payload: &[u8]) -> Vec<u8> {
        let mut v = vec![0xFF, marker];
        v.extend_from_slice(&u16::try_from(payload.len() + 2).unwrap().to_be_bytes());
        v.extend_from_slice(payload);
        v
    }

    fn icc_chunk(seq: u8, total: u8, data: &[u8]) -> Vec<u8> {
        let mut p = ICC_HEADER.to_vec();
        p.push(seq);
        p.push(total);
        p.extend_from_slice(data);
        segment(APP2, &p)
    }

    fn stream(header: &[Vec<u8>], scan_data: &[u8]) -> Vec<u8> {
        let mut v = vec![0xFF, SOI];
        for s in header {
            v.extend_from_slice(s);
        }
        v.extend_from_slice(&segment(SOS, &[1, 1, 0, 0, 63, 0]));
        v.extend_from_slice(scan_data);
        v.extend_from_slice(&[0xFF, EOI]);
        v
    }

    #[test]
    fn walks_segments_with_fill_bytes_and_stops_at_sos() {
        let mut v = vec![0xFF, SOI, 0xFF];
        v.extend_from_slice(&segment(0xE0, b"JFIF\0"));
        v.extend_from_slice(&segment(0xFE, b"comment"));
        v.extend_from_slice(&segment(SOS, &[1, 1, 0, 0, 63, 0]));
        v.extend_from_slice(&segment(0xE5, b"after the scan"));
        let markers: Vec<u8> = segments(&v).map(|s| s.marker).collect();
        assert_eq!(markers, vec![0xE0, 0xFE, SOS]);
        assert!(segments(b"\xFF\xD9").next().is_none());
        assert!(segments(b"").next().is_none());
    }

    #[test]
    fn truncated_segment_is_reported_and_ends_the_walk() {
        let mut v = vec![0xFF, SOI];
        v.extend_from_slice(&segment(APP1, &[7; 100]));
        let cut = &v[..50];
        let segs: Vec<Segment> = segments(cut).collect();
        assert_eq!(segs.len(), 1);
        assert!(!segs[0].complete);
        assert_eq!(segs[0].payload.len(), 50 - 6);
    }

    #[test]
    fn reassembles_icc_chunks_in_sequence_order() {
        let header = vec![
            icc_chunk(2, 3, b"BB"),
            icc_chunk(1, 3, b"AA"),
            icc_chunk(3, 3, b"CC"),
        ];
        assert_eq!(
            icc_profile(&stream(&header, &[1, 2, 3])).as_deref(),
            Some(&b"AABBCC"[..])
        );
        let lone = vec![icc_chunk(0, 0, b"ONLY")];
        assert_eq!(
            icc_profile(&stream(&lone, &[])).as_deref(),
            Some(&b"ONLY"[..])
        );
    }

    #[test]
    fn rejects_inconsistent_icc_chunks() {
        let missing = vec![icc_chunk(1, 3, b"AA"), icc_chunk(3, 3, b"CC")];
        assert_eq!(icc_profile(&stream(&missing, &[])), None);
        let duplicated = vec![icc_chunk(1, 2, b"AA"), icc_chunk(1, 2, b"AA")];
        assert_eq!(icc_profile(&stream(&duplicated, &[])), None);
        let disagreeing = vec![icc_chunk(1, 2, b"AA"), icc_chunk(2, 3, b"BB")];
        assert_eq!(icc_profile(&stream(&disagreeing, &[])), None);
        assert_eq!(icc_profile(&stream(&[], &[])), None);
    }

    #[test]
    fn finds_the_end_of_streams_with_stuffing_restarts_and_several_scans() {
        let sof = segment(
            0xC2,
            &[8, 0, 16, 0, 32, 3, 1, 0x11, 0, 2, 0x11, 1, 3, 0x11, 1],
        );
        let scan = [0x12, 0xFF, 0x00, 0x34, 0xFF, 0xD3, 0x56, 0xFF, 0xFF, 0x00];
        let mut v = stream(&[segment(DQT, &[0; 65]), sof], &scan);
        // A second scan, as in progressive files, before the real EOI.
        let eoi = v.len() - 2;
        let mut second = segment(0xC4, &[0; 20]);
        second.extend_from_slice(&segment(SOS, &[1, 1, 0, 1, 63, 0]));
        second.extend_from_slice(&[0x99, 0xFF, 0x00]);
        v.splice(eoi..eoi, second);
        let len = v.len();
        v.extend_from_slice(b"trailing padding");
        assert_eq!(stream_len(&v), Some(len));
        assert_eq!(stream_len(&v[..len - 1]), None);
        let frame = frame_info(&v).unwrap();
        assert_eq!((frame.width, frame.height, frame.components), (32, 16, 3));
        assert!(frame.is_decodable());
        assert!(has_quant_tables(&v));
    }

    fn exif_block(order: ByteOrder, long_dims: bool) -> Vec<u8> {
        let mut exif = IfdBuilder::new();
        exif.rational(tag::EXPOSURE_TIME, 1, 250);
        if long_dims {
            exif.long(tag::PIXEL_X_DIMENSION, 6000)
                .long(tag::PIXEL_Y_DIMENSION, 4000);
        } else {
            exif.short(tag::PIXEL_X_DIMENSION, 6000)
                .short(tag::PIXEL_Y_DIMENSION, 4000);
        }
        let mut ifd1 = IfdBuilder::new();
        ifd1.short(tag::COMPRESSION, 6)
            .set(
                tag::JPEG_INTERCHANGE_FORMAT,
                Value::Data(vec![0xFF, 0xD8, 0xFF, 0xDB, 9, 9, 0xFF, 0xD9]),
            )
            .long(tag::JPEG_INTERCHANGE_FORMAT_LENGTH, 8);
        let mut ifd0 = IfdBuilder::new();
        ifd0.ascii(tag::MAKE, "Maker")
            .short(tag::ORIENTATION, 6)
            .set(tag::EXIF_IFD, Value::Ifds(vec![exif]))
            .set_next(ifd1);
        build(order, &ifd0)
    }

    #[test]
    fn patches_exif_in_place_for_both_orders_and_dimension_types() {
        for order in [ByteOrder::Little, ByteOrder::Big] {
            for long_dims in [false, true] {
                let block = exif_block(order, long_dims);
                let thumb_at = block
                    .windows(4)
                    .position(|w| w == [0xFF, 0xD8, 0xFF, 0xDB])
                    .unwrap();
                let out = exif_for_output(&block, 1234, 567).unwrap();
                assert_eq!(out.len(), block.len(), "patching must not move anything");
                let t = Tiff::parse(&out).unwrap();
                let ifd0 = t.ifd(t.ifd0_offset()).unwrap();
                assert_eq!(t.first_uint(&ifd0, tag::ORIENTATION), Some(1));
                assert_eq!(ifd0.next, Some(0));
                assert_eq!(
                    t.ascii(&ifd0.find(tag::MAKE).unwrap()).as_deref(),
                    Some("Maker")
                );
                let exif = t.child(&ifd0, tag::EXIF_IFD).unwrap();
                let x = exif.find(tag::PIXEL_X_DIMENSION).unwrap();
                assert_eq!(x.typ, if long_dims { field::LONG } else { field::SHORT });
                assert_eq!(t.uint(&x, 0), Some(1234));
                assert_eq!(t.first_uint(&exif, tag::PIXEL_Y_DIMENSION), Some(567));
                assert_eq!(
                    t.rational(&exif.find(tag::EXPOSURE_TIME).unwrap(), 0),
                    Some((1, 250))
                );
                assert!(
                    out[thumb_at..thumb_at + 8].iter().all(|&b| b == 0),
                    "thumbnail bytes must be blanked"
                );
            }
        }
    }

    #[test]
    fn resets_repeated_orientation_entries() {
        let mut ifd0 = IfdBuilder::new();
        ifd0.short(tag::ORIENTATION, 6)
            .short(tag::RESOLUTION_UNIT, 8);
        let mut block = build(ByteOrder::Little, &ifd0);
        // Retag the second entry as a second Orientation, as damaged files have.
        let second = 8 + 2 + 12;
        block[second..second + 2].copy_from_slice(&tag::ORIENTATION.to_le_bytes());
        let out = exif_for_output(&block, 10, 10).unwrap();
        let t = Tiff::parse(&out).unwrap();
        let ifd0 = t.ifd(t.ifd0_offset()).unwrap();
        let values: Vec<u32> = ifd0.entries.iter().filter_map(|e| t.uint(e, 0)).collect();
        assert_eq!(values, vec![1, 1]);
    }

    #[test]
    fn a_damaged_ifd1_cannot_blank_other_data() {
        // IFD1 claims its "thumbnail" is IFD0's own table.
        let mut ifd1 = IfdBuilder::new();
        ifd1.long(tag::JPEG_INTERCHANGE_FORMAT, 8)
            .long(tag::JPEG_INTERCHANGE_FORMAT_LENGTH, 64);
        let mut ifd0 = IfdBuilder::new();
        ifd0.ascii(tag::MAKE, "Example Camera Makers, Ltd.")
            .short(tag::ORIENTATION, 3)
            .set_next(ifd1);
        let block = build(ByteOrder::Big, &ifd0);
        let out = exif_for_output(&block, 10, 10).unwrap();
        let t = Tiff::parse(&out).unwrap();
        let ifd0 = t.ifd(t.ifd0_offset()).unwrap();
        assert_eq!(ifd0.entries.len(), 2);
        assert_eq!(
            t.ascii(&ifd0.find(tag::MAKE).unwrap()).as_deref(),
            Some("Example Camera Makers, Ltd.")
        );
        assert_eq!(t.first_uint(&ifd0, tag::ORIENTATION), Some(1));
        assert_eq!(ifd0.next, Some(0));
    }

    #[test]
    fn refuses_exif_whose_orientation_cannot_be_reset() {
        let mut ifd0 = IfdBuilder::new();
        ifd0.set(tag::ORIENTATION, Value::Rationals(vec![(6, 1)]));
        assert!(exif_for_output(&build(ByteOrder::Little, &ifd0), 10, 10).is_none());
        assert!(exif_for_output(b"II*\0\x08\0\0\0", 10, 10).is_none());
        assert!(exif_for_output(b"not tiff", 10, 10).is_none());
    }

    #[test]
    fn short_dimensions_that_do_not_fit_are_left_alone() {
        let block = exif_block(ByteOrder::Little, false);
        let out = exif_for_output(&block, 70_000, 10).unwrap();
        let t = Tiff::parse(&out).unwrap();
        let exif = t
            .child(&t.ifd(t.ifd0_offset()).unwrap(), tag::EXIF_IFD)
            .unwrap();
        assert_eq!(t.first_uint(&exif, tag::PIXEL_X_DIMENSION), Some(6000));
        assert_eq!(t.first_uint(&exif, tag::PIXEL_Y_DIMENSION), Some(10));
    }
}
