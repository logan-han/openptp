//! RAW files of every kind: where they keep the JPEG previews a viewer can show, which way up those
//! go, and where their EXIF is.
//!
//! Most RAW files are TIFF files with a DNG's structure, whose previews `dng` finds by the usual
//! tags. The rest, each written up where it is read:
//! - RAF starts with a fixed header that points at a complete JPEG.
//! - CR3 is made of boxes, like an MP4 file.
//! - RW2 and RWL are TIFF, with a tag of their own for the JPEG.
//! - ORF is TIFF, with the preview's place in the maker note.
//!
//! Like the rest of `imaging`, everything here also works on the start of a file, reads nothing
//! beyond the buffer, never panics on damaged input and does bounded work.

use std::cmp::Reverse;

use super::dng::{self, PreviewLocation};
use super::exif_summary::orientation_of;
use super::jpeg_meta::{self, FrameInfo};
use super::tiff::{tag, ByteOrder, Tiff};

/// A JPEG from inside a RAW file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawPreview {
    /// A complete JPEG stream (SOI..EOI).
    pub jpeg: Vec<u8>,
    pub width: u32,
    pub height: u32,
    /// How the RAW file says its picture goes (1 when it doesn't say). The preview JPEG itself
    /// often has no EXIF, so callers must apply this.
    pub orientation: u16,
}

/// The JPEG previews that the start of a RAW file (its first 256 KiB, say) points at, largest
/// first, plus the orientation to show them in (1 when the file doesn't say). Previews may lie
/// beyond `head`; the caller fetches them with a ranged read, so a 40 MB file doesn't have to be
/// downloaded to show its preview. Empty when nothing is found or `head` isn't a RAW file.
///
/// "Largest" is by pixel size, then by byte length. The size is the one in the preview's own header
/// when that is in `head`, else the tagged one, which some files get wrong. When any preview's size
/// isn't known, all go by byte length: the one that says nothing may well be the biggest. The
/// locations are not validated, as the data usually isn't in `head`; `raw_preview` on the fetched
/// bytes is.
pub fn locate_previews(head: &[u8]) -> (Vec<PreviewLocation>, u16) {
    let mut found = locations(head);
    if found.is_empty() {
        return (found, container_orientation(head).unwrap_or(1));
    }
    for preview in &mut found {
        if let Some(frame) = frame_at(head, preview.offset) {
            (preview.width, preview.height) = (frame.width, frame.height);
        }
    }
    let sized = found.iter().all(|p| p.width > 0 && p.height > 0);
    found.sort_by_key(|p| {
        let pixels = u64::from(p.width) * u64::from(p.height);
        Reverse((if sized { pixels } else { 0 }, p.length))
    });
    let orientation = container_orientation(head).unwrap_or(1);
    (found, orientation)
}

/// Find the largest JPEG preview (by pixel count) in a whole RAW file.
///
/// The previews the file points at come first; without a usable one, the file is searched for
/// JPEG streams and the largest that decodes is taken. Robust against truncated or malicious
/// input: never panics, never reads out of bounds, bounded work. `None` when there is nothing.
///
/// A preview counts when it is a complete, self-contained baseline or progressive 8-bit stream;
/// its size comes from its frame header. When the file doesn't say which way up it goes, the
/// stream's own EXIF does.
pub fn raw_preview(bytes: &[u8]) -> Option<RawPreview> {
    let located = locations(bytes)
        .iter()
        .filter_map(|loc| dng::stream_at(bytes, loc.offset, loc.length))
        .max_by_key(|(stream, frame)| (frame.pixels(), stream.len()));
    let (stream, frame) = match located {
        Some(found) => found,
        None => dng::scan_for_jpeg(bytes)?,
    };
    let orientation = container_orientation(bytes)
        .or_else(|| orientation_of(stream))
        .unwrap_or(1);
    Some(RawPreview {
        jpeg: stream.to_vec(),
        width: frame.width,
        height: frame.height,
        orientation,
    })
}

fn locations(bytes: &[u8]) -> Vec<PreviewLocation> {
    if let Some(jpeg) = raf_jpeg(bytes) {
        return vec![jpeg];
    }
    if let Some(cr3) = Cr3::parse(bytes) {
        return cr3.previews;
    }
    let Some(tiff) = Tiff::parse(bytes) else {
        return Vec::new();
    };
    let mut found = dng::preview_locations(&tiff);
    found.extend(rw2_jpeg(&tiff));
    found.extend(OlympusNote::read(&tiff).and_then(|note| note.preview));
    found
}

/// The orientation a RAW file gives for its picture.
fn container_orientation(bytes: &[u8]) -> Option<u16> {
    // A plain JPEG isn't a RAW file, whatever its EXIF says.
    (!jpeg_meta::is_jpeg(bytes)).then(|| orientation_of(bytes))?
}

/// The frame header of a JPEG that starts at `offset`, when the buffer reaches it.
fn frame_at(bytes: &[u8], offset: u64) -> Option<FrameInfo> {
    let stream = bytes.get(usize::try_from(offset).ok()?..)?;
    jpeg_meta::is_jpeg(stream).then(|| jpeg_meta::frame_info(stream))?
}

/// A TIFF block with EXIF in it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ExifBlock<'a> {
    pub tiff: Tiff<'a>,
    /// It belongs to a preview inside the file, so its pixel size isn't the picture's.
    pub of_preview: bool,
}

/// Where a JPEG, TIFF or RAW file (or the start of one) keeps its EXIF, the block that describes
/// the file itself first.
pub(crate) fn exif_blocks(bytes: &[u8]) -> Vec<ExifBlock<'_>> {
    if jpeg_meta::is_jpeg(bytes) {
        return jpeg_meta::exif_tiff(bytes)
            .and_then(own_block)
            .into_iter()
            .collect();
    }
    if let Some(jpeg) = raf_jpeg(bytes) {
        return preview_block(bytes, &jpeg).into_iter().collect();
    }
    if let Some(cr3) = Cr3::parse(bytes) {
        return cr3.exif.into_iter().filter_map(own_block).collect();
    }
    let Some(file) = own_block(bytes) else {
        return Vec::new();
    };
    let jpeg = rw2_jpeg(&file.tiff).and_then(|jpeg| preview_block(bytes, &jpeg));
    std::iter::once(file).chain(jpeg).collect()
}

fn own_block(block: &[u8]) -> Option<ExifBlock<'_>> {
    Some(ExifBlock {
        tiff: Tiff::parse(block)?,
        of_preview: false,
    })
}

fn preview_block<'a>(bytes: &'a [u8], jpeg: &PreviewLocation) -> Option<ExifBlock<'a>> {
    let stream = bytes.get(usize::try_from(jpeg.offset).ok()?..)?;
    Some(ExifBlock {
        tiff: Tiff::parse(jpeg_meta::exif_tiff(stream)?)?,
        of_preview: true,
    })
}

/// A small JPEG for the grid that a RAW file keeps where the usual tags don't lead: the stream
/// itself, or one whose EXIF has a thumbnail. Cut short when `head` ends inside it.
pub(crate) fn thumbnail_source(head: &[u8]) -> Option<&[u8]> {
    if let Some(jpeg) = raf_jpeg(head) {
        return head.get(usize::try_from(jpeg.offset).ok()?..);
    }
    if let Some(cr3) = Cr3::parse(head) {
        return cr3.thumbnail;
    }
    let tiff = Tiff::parse(head)?;
    if let Some(jpeg) = rw2_jpeg(&tiff) {
        return head.get(usize::try_from(jpeg.offset).ok()?..);
    }
    OlympusNote::read(&tiff)?.thumbnail
}

// ---------------------------------------------------------------------------------------------
// RAF
// ---------------------------------------------------------------------------------------------

/// Bytes 84 to 92 of a RAF file are the offset and the length of a JPEG, big-endian. It is a
/// picture as the camera would have saved it, with all of its EXIF, orientation included.
fn raf_jpeg(bytes: &[u8]) -> Option<PreviewLocation> {
    if !bytes.starts_with(b"FUJIFILMCCD-RAW") {
        return None;
    }
    let (offset, length) = (be32(bytes, 84)?, be32(bytes, 88)?);
    (offset >= 92 && length >= 4).then_some(PreviewLocation {
        offset: u64::from(offset),
        length: u64::from(length),
        width: 0,
        height: 0,
    })
}

// ---------------------------------------------------------------------------------------------
// RW2, RWL
// ---------------------------------------------------------------------------------------------

/// TIFF with 0x55 for a magic number. Tag 0x2E of IFD0 is a whole JPEG, stored as the tag's own
/// value, which also has the exposure values that IFD0 lacks.
fn rw2_jpeg(tiff: &Tiff) -> Option<PreviewLocation> {
    const MAGIC: u16 = 0x55;
    const JPEG_FROM_RAW: u16 = 0x002E;
    if tiff.read_u16(2)? != MAGIC {
        return None;
    }
    let entry = tiff.ifd(tiff.ifd0_offset())?.find(JPEG_FROM_RAW)?;
    // The value usually ends beyond the buffer, so its offset is read rather than the value.
    let offset = tiff.read_u32(entry.pos.checked_add(8)?)?;
    (offset >= 8 && entry.count > 4).then_some(PreviewLocation {
        offset: u64::from(offset),
        length: u64::from(entry.count),
        width: 0,
        height: 0,
    })
}

// ---------------------------------------------------------------------------------------------
// ORF
// ---------------------------------------------------------------------------------------------

/// What the maker note of an ORF file points at. The note starts with a name and a byte order,
/// then is laid out like a TIFF file whose offsets count from the start of the note.
#[derive(Debug, Default)]
struct OlympusNote<'a> {
    preview: Option<PreviewLocation>,
    thumbnail: Option<&'a [u8]>,
}

impl<'a> OlympusNote<'a> {
    fn read(tiff: &Tiff<'a>) -> Option<OlympusNote<'a>> {
        const THUMBNAIL: u16 = 0x0100;
        const CAMERA_SETTINGS: u16 = 0x2020;
        const PREVIEW_START: u16 = 0x0101;
        const PREVIEW_LENGTH: u16 = 0x0102;
        let ifd0 = tiff.ifd(tiff.ifd0_offset())?;
        let entry = tiff.child(&ifd0, tag::EXIF_IFD)?.find(tag::MAKER_NOTE)?;
        // The note can hold the preview itself and so end beyond the buffer.
        let start = tiff.read_u32(entry.pos.checked_add(8)?)?;
        let note = tiff.data().get(usize::try_from(start).ok()?..)?;
        let name_len = [&b"OLYMPUS\0"[..], b"OM SYSTEM\0\0\0"]
            .into_iter()
            .find(|name| note.starts_with(name))?
            .len();
        let order = match note.get(name_len..name_len + 2)? {
            b"II" => ByteOrder::Little,
            b"MM" => ByteOrder::Big,
            _ => return None,
        };
        // After the byte order, two bytes of version come before the first IFD.
        let first = u32::try_from(name_len + 4).ok()?;
        let note_tiff = Tiff::at(note, order, first);
        let main = note_tiff.ifd(first)?;
        let preview = note_tiff
            .child(&main, CAMERA_SETTINGS)
            .and_then(|settings| {
                let offset = note_tiff.first_uint(&settings, PREVIEW_START)?;
                let length = note_tiff.first_uint(&settings, PREVIEW_LENGTH)?;
                (offset > 0 && length > 4).then_some(PreviewLocation {
                    offset: u64::from(start) + u64::from(offset),
                    length: u64::from(length),
                    width: 0,
                    height: 0,
                })
            });
        let thumbnail = main
            .find(THUMBNAIL)
            .and_then(|entry| note_tiff.value_bytes(&entry))
            .filter(|bytes| jpeg_meta::is_jpeg(bytes));
        Some(OlympusNote { preview, thumbnail })
    }
}

// ---------------------------------------------------------------------------------------------
// CR3
// ---------------------------------------------------------------------------------------------

/// Boxes looked at on each level of a CR3 file. Real ones have a handful.
const MAX_BOXES: usize = 64;

/// What the start of a CR3 file shows. The `moov` box comes first and has all of it but the
/// pictures: the EXIF as TIFF blocks (`CMT1` is IFD0 and `CMT2` the EXIF IFD), a thumbnail, and
/// a track for each picture, of which one is a full-size JPEG. A box after it has a smaller one.
#[derive(Debug, Default)]
struct Cr3<'a> {
    previews: Vec<PreviewLocation>,
    exif: Vec<&'a [u8]>,
    thumbnail: Option<&'a [u8]>,
}

/// A box: its type, and where its contents start and end. The end can lie beyond the buffer.
#[derive(Debug, Clone, Copy)]
struct BoxAt {
    kind: [u8; 4],
    start: usize,
    end: usize,
}

impl<'a> Cr3<'a> {
    const METADATA: [u8; 16] = [
        0x85, 0xC0, 0xB6, 0x87, 0x82, 0x0F, 0x11, 0xE0, 0x81, 0x11, 0xF4, 0xCE, 0x46, 0x2B, 0x6A,
        0x48,
    ];
    const PREVIEW: [u8; 16] = [
        0xEA, 0xF4, 0x2B, 0x5E, 0x1C, 0x98, 0x4B, 0x88, 0xB9, 0xFB, 0xB7, 0xDC, 0x40, 0x6E, 0x4D,
        0x16,
    ];

    fn parse(bytes: &'a [u8]) -> Option<Cr3<'a>> {
        if bytes.get(4..12)? != b"ftypcrx " {
            return None;
        }
        let mut cr3 = Cr3::default();
        for top in boxes(bytes, 0, usize::MAX) {
            match &top.kind {
                b"moov" => {
                    for inner in boxes(bytes, top.start, top.end) {
                        match &inner.kind {
                            b"uuid" if has_id(bytes, &inner, &Self::METADATA) => {
                                cr3.read_metadata(bytes, &inner);
                            }
                            b"trak" => cr3.previews.extend(jpeg_track(bytes, &inner)),
                            _ => {}
                        }
                    }
                }
                b"uuid" if has_id(bytes, &top, &Self::PREVIEW) => {
                    // The id, then eight bytes of version and count.
                    let preview = boxes(bytes, top.start.saturating_add(24), top.end)
                        .into_iter()
                        .find(|b| &b.kind == b"PRVW")
                        .and_then(|b| preview_box(bytes, &b));
                    cr3.previews.extend(preview);
                }
                _ => {}
            }
        }
        Some(cr3)
    }

    fn read_metadata(&mut self, bytes: &'a [u8], uuid: &BoxAt) {
        for inner in boxes(bytes, uuid.start.saturating_add(16), uuid.end) {
            let Some(contents) = bytes.get(inner.start..inner.end.min(bytes.len())) else {
                continue;
            };
            match &inner.kind {
                b"CMT1" | b"CMT2" => self.exif.push(contents),
                b"THMB" => {
                    // A few numbers, whose layout depends on the version, then the JPEG.
                    self.thumbnail = (0..contents.len().min(32))
                        .find(|&at| jpeg_meta::is_jpeg(&contents[at..]))
                        .map(|at| &contents[at..]);
                }
                _ => {}
            }
        }
    }
}

/// The boxes between `start` and `end`, in order, until one doesn't make sense or its header lies
/// beyond the buffer.
fn boxes(bytes: &[u8], start: usize, end: usize) -> Vec<BoxAt> {
    let mut out = Vec::new();
    let mut at = start;
    while out.len() < MAX_BOXES && at < end {
        let Some(short) = be32(bytes, at) else {
            break;
        };
        let Some(kind) = at
            .checked_add(4)
            .and_then(|from| bytes.get(from..from.checked_add(4)?))
            .and_then(|kind| <[u8; 4]>::try_from(kind).ok())
        else {
            break;
        };
        let (header, size) = match short {
            // The last box, which runs to the end of what holds it.
            0 => (8, end - at),
            1 => match be64(bytes, at + 8).and_then(|size| usize::try_from(size).ok()) {
                Some(size) => (16, size),
                None => break,
            },
            size => (8, usize::try_from(size).unwrap_or(usize::MAX)),
        };
        let Some(next) = at.checked_add(size).filter(|_| size >= header) else {
            break;
        };
        out.push(BoxAt {
            kind,
            start: at + header,
            end: next.min(end),
        });
        at = next;
    }
    out
}

fn has_id(bytes: &[u8], uuid: &BoxAt, id: &[u8; 16]) -> bool {
    uuid.start
        .checked_add(16)
        .and_then(|end| bytes.get(uuid.start..end))
        == Some(&id[..])
}

/// The picture of a track whose samples are JPEGs, from its sample tables: how big the first
/// sample is and where it starts.
fn jpeg_track(bytes: &[u8], trak: &BoxAt) -> Option<PreviewLocation> {
    let child = |parent: &BoxAt, kind: &[u8; 4]| {
        boxes(bytes, parent.start, parent.end)
            .into_iter()
            .find(|b| &b.kind == kind)
    };
    let tables = [b"mdia", b"minf", b"stbl"]
        .into_iter()
        .try_fold(*trak, |at, kind| child(&at, kind))?;
    // Version and count, then one entry that describes the samples. Its own fields take 82 bytes,
    // the picture's width and height at 24 among them, and a `JPEG` box follows them.
    let described = child(&tables, b"stsd")?;
    let entry = boxes(bytes, described.start.checked_add(8)?, described.end)
        .into_iter()
        .find(|b| &b.kind == b"CRAW")?;
    boxes(bytes, entry.start.checked_add(82)?, entry.end)
        .iter()
        .find(|b| &b.kind == b"JPEG")?;
    let (width, height) = (
        be16(bytes, entry.start + 24)?,
        be16(bytes, entry.start + 26)?,
    );
    // One size for all samples, or 0 and a list of sizes.
    let sizes = child(&tables, b"stsz")?.start;
    let length = match be32(bytes, sizes.checked_add(4)?)? {
        0 => be32(bytes, sizes.checked_add(12)?)?,
        size => size,
    };
    let offset = match child(&tables, b"co64") {
        Some(offsets) => be64(bytes, offsets.start.checked_add(8)?)?,
        None => u64::from(be32(bytes, child(&tables, b"stco")?.start.checked_add(8)?)?),
    };
    (length > 4).then_some(PreviewLocation {
        offset,
        length: u64::from(length),
        width: u32::from(width),
        height: u32::from(height),
    })
}

/// `PRVW`: 16 bytes, with the width at 6, the height at 8 and the length at 12, then the JPEG.
fn preview_box(bytes: &[u8], at: &BoxAt) -> Option<PreviewLocation> {
    let offset = at.start.checked_add(16)?;
    if !jpeg_meta::is_jpeg(bytes.get(offset..)?) {
        return None;
    }
    Some(PreviewLocation {
        offset: offset as u64,
        length: u64::from(be32(bytes, at.start + 12)?),
        width: u32::from(be16(bytes, at.start + 6)?),
        height: u32::from(be16(bytes, at.start + 8)?),
    })
}

fn be16(bytes: &[u8], at: usize) -> Option<u16> {
    let b = bytes.get(at..at.checked_add(2)?)?;
    Some(u16::from_be_bytes(b.try_into().ok()?))
}

fn be32(bytes: &[u8], at: usize) -> Option<u32> {
    let b = bytes.get(at..at.checked_add(4)?)?;
    Some(u32::from_be_bytes(b.try_into().ok()?))
}

fn be64(bytes: &[u8], at: usize) -> Option<u64> {
    let b = bytes.get(at..at.checked_add(8)?)?;
    Some(u64::from_be_bytes(b.try_into().ok()?))
}
