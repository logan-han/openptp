//! Bounded reader for TIFF structures: the TIFF block inside a JPEG's APP1 Exif segment, and
//! TIFF-based RAW files such as DNG.
//!
//! The buffer is often only a prefix of the file, and files can be damaged or hostile, so every
//! read is bounds-checked: an IFD or value that lies (partly) beyond the buffer reads as `None`
//! and the rest of the structure stays usable. Offsets are relative to the start of the TIFF
//! header, as in the TIFF 6.0 and EXIF specifications. Nothing here panics, and nothing
//! allocates in proportion to a count taken from the file.

use std::collections::HashSet;
use std::ops::Range;

/// IFD entry tags used by the imaging code.
pub(crate) mod tag {
    pub const NEW_SUBFILE_TYPE: u16 = 0x00FE;
    pub const IMAGE_WIDTH: u16 = 0x0100;
    pub const IMAGE_LENGTH: u16 = 0x0101;
    pub const BITS_PER_SAMPLE: u16 = 0x0102;
    pub const COMPRESSION: u16 = 0x0103;
    pub const PHOTOMETRIC: u16 = 0x0106;
    pub const MAKE: u16 = 0x010F;
    pub const MODEL: u16 = 0x0110;
    pub const STRIP_OFFSETS: u16 = 0x0111;
    pub const ORIENTATION: u16 = 0x0112;
    pub const SAMPLES_PER_PIXEL: u16 = 0x0115;
    pub const ROWS_PER_STRIP: u16 = 0x0116;
    pub const STRIP_BYTE_COUNTS: u16 = 0x0117;
    pub const X_RESOLUTION: u16 = 0x011A;
    pub const Y_RESOLUTION: u16 = 0x011B;
    pub const PLANAR_CONFIGURATION: u16 = 0x011C;
    pub const RESOLUTION_UNIT: u16 = 0x0128;
    pub const DATE_TIME: u16 = 0x0132;
    pub const TILE_OFFSETS: u16 = 0x0144;
    pub const SUB_IFDS: u16 = 0x014A;
    pub const JPEG_TABLES: u16 = 0x015B;
    pub const JPEG_INTERCHANGE_FORMAT: u16 = 0x0201;
    pub const JPEG_INTERCHANGE_FORMAT_LENGTH: u16 = 0x0202;
    pub const CFA_REPEAT_PATTERN_DIM: u16 = 0x828D;
    pub const CFA_PATTERN: u16 = 0x828E;
    pub const EXPOSURE_TIME: u16 = 0x829A;
    pub const F_NUMBER: u16 = 0x829D;
    pub const EXIF_IFD: u16 = 0x8769;
    pub const PHOTOGRAPHIC_SENSITIVITY: u16 = 0x8827;
    pub const STANDARD_OUTPUT_SENSITIVITY: u16 = 0x8831;
    pub const RECOMMENDED_EXPOSURE_INDEX: u16 = 0x8832;
    pub const ISO_SPEED: u16 = 0x8833;
    pub const EXIF_VERSION: u16 = 0x9000;
    pub const DATE_TIME_ORIGINAL: u16 = 0x9003;
    pub const DATE_TIME_DIGITIZED: u16 = 0x9004;
    pub const OFFSET_TIME: u16 = 0x9010;
    pub const OFFSET_TIME_ORIGINAL: u16 = 0x9011;
    pub const OFFSET_TIME_DIGITIZED: u16 = 0x9012;
    pub const EXPOSURE_BIAS: u16 = 0x9204;
    pub const FOCAL_LENGTH: u16 = 0x920A;
    pub const MAKER_NOTE: u16 = 0x927C;
    pub const COLOR_SPACE: u16 = 0xA001;
    pub const PIXEL_X_DIMENSION: u16 = 0xA002;
    pub const PIXEL_Y_DIMENSION: u16 = 0xA003;
    pub const FOCAL_LENGTH_35MM: u16 = 0xA405;
    pub const LENS_MAKE: u16 = 0xA433;
    pub const LENS_MODEL: u16 = 0xA434;
    pub const DNG_VERSION: u16 = 0xC612;
    /// How a CR2's raw data is cut into slices. Only the IFD of the raw data has it.
    pub const CR2_SLICES: u16 = 0xC640;
    pub const DNG_BACKWARD_VERSION: u16 = 0xC613;
    pub const UNIQUE_CAMERA_MODEL: u16 = 0xC614;
    pub const WHITE_LEVEL: u16 = 0xC61D;
    pub const DEFAULT_CROP_SIZE: u16 = 0xC620;
    pub const COLOR_MATRIX_1: u16 = 0xC621;
    pub const AS_SHOT_NEUTRAL: u16 = 0xC628;
    pub const CALIBRATION_ILLUMINANT_1: u16 = 0xC65A;
    pub const PREVIEW_COLOR_SPACE: u16 = 0xC71A;
}

/// Field types: TIFF 6.0 section 2, plus IFD (13) from TIFF Technical Note 1.
pub(crate) mod field {
    pub const BYTE: u16 = 1;
    pub const ASCII: u16 = 2;
    pub const SHORT: u16 = 3;
    pub const LONG: u16 = 4;
    pub const RATIONAL: u16 = 5;
    pub const SBYTE: u16 = 6;
    pub const UNDEFINED: u16 = 7;
    pub const SSHORT: u16 = 8;
    pub const SLONG: u16 = 9;
    pub const SRATIONAL: u16 = 10;
    pub const FLOAT: u16 = 11;
    pub const DOUBLE: u16 = 12;
    pub const IFD: u16 = 13;
}

/// PhotometricInterpretation values for raw sensor data (never a viewable preview).
pub(crate) const PHOTOMETRIC_CFA: u32 = 32803;
pub(crate) const PHOTOMETRIC_LINEAR_RAW: u32 = 34892;

/// Entries accepted in one IFD. Real files stay far below this (maker notes included); a
/// larger count means the offset points at garbage.
const MAX_IFD_ENTRIES: u16 = 2048;
/// IFDs visited by `image_ifds`, and how deep SubIFDs may nest. Real DNGs have a handful.
const MAX_WALK_IFDS: usize = 64;
const MAX_SUBIFD_DEPTH: u8 = 4;
/// SubIFD pointers followed per IFD.
const MAX_SUBIFDS_PER_IFD: usize = 16;

/// Size in bytes of one value of a field type; `None` for types we don't understand (the
/// TIFF spec says readers must skip those).
pub(crate) fn type_size(typ: u16) -> Option<u64> {
    match typ {
        field::BYTE | field::ASCII | field::SBYTE | field::UNDEFINED => Some(1),
        field::SHORT | field::SSHORT => Some(2),
        field::LONG | field::SLONG | field::FLOAT | field::IFD => Some(4),
        field::RATIONAL | field::SRATIONAL | field::DOUBLE => Some(8),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ByteOrder {
    Little,
    Big,
}

impl ByteOrder {
    pub(crate) fn u16_from(self, b: [u8; 2]) -> u16 {
        match self {
            ByteOrder::Little => u16::from_le_bytes(b),
            ByteOrder::Big => u16::from_be_bytes(b),
        }
    }

    pub(crate) fn u32_from(self, b: [u8; 4]) -> u32 {
        match self {
            ByteOrder::Little => u32::from_le_bytes(b),
            ByteOrder::Big => u32::from_be_bytes(b),
        }
    }

    pub(crate) fn u16_to(self, v: u16) -> [u8; 2] {
        match self {
            ByteOrder::Little => v.to_le_bytes(),
            ByteOrder::Big => v.to_be_bytes(),
        }
    }

    pub(crate) fn u32_to(self, v: u32) -> [u8; 4] {
        match self {
            ByteOrder::Little => v.to_le_bytes(),
            ByteOrder::Big => v.to_be_bytes(),
        }
    }
}

/// One 12-byte IFD entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Entry {
    pub tag: u16,
    pub typ: u16,
    pub count: u32,
    /// Offset of the entry record; its value or value offset sits at `pos + 8`.
    pub pos: usize,
}

/// A parsed image file directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Ifd {
    pub offset: usize,
    /// The entries that fit in the buffer, in file order.
    pub entries: Vec<Entry>,
    /// Offset of the next IFD (0 = none). `None` when the table was cut off by the buffer.
    pub next: Option<u32>,
    /// Where the next-IFD offset is stored, when the whole table is in the buffer.
    pub next_pos: Option<usize>,
}

impl Ifd {
    pub(crate) fn find(&self, tag: u16) -> Option<Entry> {
        self.entries.iter().find(|e| e.tag == tag).copied()
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Tiff<'a> {
    data: &'a [u8],
    order: ByteOrder,
    ifd0: u32,
}

impl<'a> Tiff<'a> {
    /// Reads the 8-byte header. Besides the standard magic number 42 this accepts the variants
    /// used by TIFF-based RAW formats (Olympus "RO"/"RS", Panasonic 0x55), whose IFDs are
    /// standard.
    pub(crate) fn parse(data: &'a [u8]) -> Option<Tiff<'a>> {
        let order = match data.get(..2)? {
            b"II" => ByteOrder::Little,
            b"MM" => ByteOrder::Big,
            _ => return None,
        };
        let tiff = Tiff {
            data,
            order,
            ifd0: 0,
        };
        let magic = tiff.read_u16(2)?;
        if !matches!(magic, 42 | 0x4F52 | 0x5352 | 0x55) {
            return None;
        }
        let ifd0 = tiff.read_u32(4)?;
        Some(Tiff { ifd0, ..tiff })
    }

    /// A TIFF structure without a header of its own, as some maker notes are: offsets count from
    /// the start of `data`, and the first IFD is at `ifd0`.
    pub(crate) fn at(data: &'a [u8], order: ByteOrder, ifd0: u32) -> Tiff<'a> {
        Tiff { data, order, ifd0 }
    }

    pub(crate) fn data(&self) -> &'a [u8] {
        self.data
    }

    pub(crate) fn order(&self) -> ByteOrder {
        self.order
    }

    pub(crate) fn ifd0_offset(&self) -> u32 {
        self.ifd0
    }

    pub(crate) fn read_u16(&self, pos: usize) -> Option<u16> {
        let b = self.data.get(pos..pos.checked_add(2)?)?;
        Some(self.order.u16_from([b[0], b[1]]))
    }

    pub(crate) fn read_u32(&self, pos: usize) -> Option<u32> {
        let b = self.data.get(pos..pos.checked_add(4)?)?;
        Some(self.order.u32_from([b[0], b[1], b[2], b[3]]))
    }

    /// The IFD at `offset`, or `None` when its entry count isn't in the buffer or is
    /// implausible. A table cut off by the end of the buffer yields the entries that fit.
    pub(crate) fn ifd(&self, offset: u32) -> Option<Ifd> {
        let start = usize::try_from(offset).ok()?;
        if start < 8 {
            // Offset 0 means "none"; anything else inside the header is corrupt.
            return None;
        }
        let count = self.read_u16(start)?;
        if count > MAX_IFD_ENTRIES {
            return None;
        }
        let first = start.checked_add(2)?;
        let mut entries = Vec::with_capacity(usize::from(count).min(64));
        let mut complete = true;
        for i in 0..usize::from(count) {
            let pos = first.checked_add(i * 12)?;
            let Some(rec) = pos.checked_add(12).and_then(|end| self.data.get(pos..end)) else {
                complete = false;
                break;
            };
            entries.push(Entry {
                tag: self.order.u16_from([rec[0], rec[1]]),
                typ: self.order.u16_from([rec[2], rec[3]]),
                count: self.order.u32_from([rec[4], rec[5], rec[6], rec[7]]),
                pos,
            });
        }
        let next_pos = first.checked_add(usize::from(count) * 12)?;
        let next = if complete {
            self.read_u32(next_pos)
        } else {
            None
        };
        Some(Ifd {
            offset: start,
            entries,
            next_pos: next.map(|_| next_pos),
            next,
        })
    }

    /// Byte range of an entry's value: inline in the entry, or at the offset it stores.
    /// `None` when the type is unknown or the value doesn't fit in the buffer.
    pub(crate) fn value_range(&self, e: &Entry) -> Option<Range<usize>> {
        let size = type_size(e.typ)?.checked_mul(u64::from(e.count))?;
        let start = if size <= 4 {
            e.pos.checked_add(8)?
        } else {
            usize::try_from(self.read_u32(e.pos + 8)?).ok()?
        };
        let end = start.checked_add(usize::try_from(size).ok()?)?;
        (end <= self.data.len()).then_some(start..end)
    }

    pub(crate) fn value_bytes(&self, e: &Entry) -> Option<&'a [u8]> {
        self.value_range(e).map(|r| &self.data[r])
    }

    /// Unsigned integer value `index` of a BYTE, SHORT, LONG or IFD entry.
    pub(crate) fn uint(&self, e: &Entry, index: u32) -> Option<u32> {
        if index >= e.count {
            return None;
        }
        let r = self.value_range(e)?;
        let i = usize::try_from(index).ok()?;
        match e.typ {
            field::BYTE => self.data.get(r.start + i).map(|&b| u32::from(b)),
            field::SHORT => self.read_u16(r.start + i * 2).map(u32::from),
            field::LONG | field::IFD => self.read_u32(r.start + i * 4),
            _ => None,
        }
    }

    pub(crate) fn first_uint(&self, ifd: &Ifd, tag: u16) -> Option<u32> {
        ifd.find(tag).and_then(|e| self.uint(&e, 0))
    }

    /// Up to `max` unsigned values of an entry; `None` if the entry has more, so callers never
    /// work on a silently shortened list.
    pub(crate) fn uints(&self, e: &Entry, max: usize) -> Option<Vec<u32>> {
        let count = usize::try_from(e.count).ok()?;
        if count == 0 || count > max {
            return None;
        }
        (0..e.count).map(|i| self.uint(e, i)).collect()
    }

    pub(crate) fn rational(&self, e: &Entry, index: u32) -> Option<(u32, u32)> {
        if e.typ != field::RATIONAL || index >= e.count {
            return None;
        }
        let r = self.value_range(e)?;
        let at = r.start + usize::try_from(index).ok()? * 8;
        Some((self.read_u32(at)?, self.read_u32(at + 4)?))
    }

    pub(crate) fn srational(&self, e: &Entry, index: u32) -> Option<(i32, i32)> {
        if e.typ != field::SRATIONAL || index >= e.count {
            return None;
        }
        let r = self.value_range(e)?;
        let at = r.start + usize::try_from(index).ok()? * 8;
        let num = self.read_u32(at)?.cast_signed();
        let den = self.read_u32(at + 4)?.cast_signed();
        Some((num, den))
    }

    /// The first value of a numeric entry as a real number (rationals divided out). `None`
    /// for non-numeric types, zero denominators and non-finite floats.
    pub(crate) fn real(&self, e: &Entry) -> Option<f64> {
        let v = match e.typ {
            field::RATIONAL => {
                let (n, d) = self.rational(e, 0)?;
                (d != 0).then(|| f64::from(n) / f64::from(d))?
            }
            field::SRATIONAL => {
                let (n, d) = self.srational(e, 0)?;
                (d != 0).then(|| f64::from(n) / f64::from(d))?
            }
            field::BYTE | field::SHORT | field::LONG => f64::from(self.uint(e, 0)?),
            field::SSHORT => {
                let r = self.value_range(e)?;
                f64::from(self.read_u16(r.start)?.cast_signed())
            }
            field::SLONG => {
                let r = self.value_range(e)?;
                f64::from(self.read_u32(r.start)?.cast_signed())
            }
            field::FLOAT => {
                let r = self.value_range(e)?;
                f64::from(f32::from_bits(self.read_u32(r.start)?))
            }
            field::DOUBLE => {
                let r = self.value_range(e)?;
                let hi_lo = (
                    u64::from(self.read_u32(r.start)?),
                    u64::from(self.read_u32(r.start + 4)?),
                );
                let bits = match self.order {
                    ByteOrder::Little => (hi_lo.1 << 32) | hi_lo.0,
                    ByteOrder::Big => (hi_lo.0 << 32) | hi_lo.1,
                };
                f64::from_bits(bits)
            }
            _ => return None,
        };
        v.is_finite().then_some(v)
    }

    /// Text of an ASCII entry (also accepted as BYTE or UNDEFINED, which some writers use):
    /// up to the first NUL, without control characters, surrounding whitespace trimmed.
    /// `None` when empty. The text ends up in the UI, so damaged values can't smuggle in
    /// escape sequences.
    pub(crate) fn ascii(&self, e: &Entry) -> Option<String> {
        if !matches!(e.typ, field::ASCII | field::BYTE | field::UNDEFINED) {
            return None;
        }
        let bytes = self.value_bytes(e)?;
        let text = bytes.split(|&b| b == 0).next().unwrap_or_default();
        let text: String = String::from_utf8_lossy(text)
            .chars()
            .filter(|c| !c.is_control())
            .collect();
        let text = text.trim();
        (!text.is_empty()).then(|| text.to_string())
    }

    /// The child IFD an IFD-pointer entry (EXIF, GPS, Interop) points at.
    pub(crate) fn child(&self, ifd: &Ifd, tag: u16) -> Option<Ifd> {
        let offset = self.first_uint(ifd, tag)?;
        if usize::try_from(offset).ok()? == ifd.offset {
            return None;
        }
        self.ifd(offset)
    }

    /// Every IFD that can describe an image: IFD0 and its chain, SubIFDs (nested at most
    /// `MAX_SUBIFD_DEPTH` deep) and the EXIF IFD, in discovery order. Each offset is visited
    /// once, so cyclic links terminate, and at most `MAX_WALK_IFDS` IFDs are returned. IFDs
    /// beyond the buffer are skipped.
    pub(crate) fn image_ifds(&self) -> Vec<Ifd> {
        let mut out = Vec::new();
        let mut visited = HashSet::new();
        let mut queue = std::collections::VecDeque::from([(self.ifd0, 0u8)]);
        while let Some((offset, depth)) = queue.pop_front() {
            if out.len() >= MAX_WALK_IFDS || visited.len() >= MAX_WALK_IFDS * 4 {
                break;
            }
            if offset == 0 || !visited.insert(offset) {
                continue;
            }
            let Some(ifd) = self.ifd(offset) else {
                continue;
            };
            if depth < MAX_SUBIFD_DEPTH {
                if let Some(e) = ifd.find(tag::SUB_IFDS) {
                    let n = e.count.min(MAX_SUBIFDS_PER_IFD as u32);
                    for i in 0..n {
                        if let Some(child) = self.uint(&e, i) {
                            queue.push_back((child, depth + 1));
                        }
                    }
                }
                if let Some(exif) = self.first_uint(&ifd, tag::EXIF_IFD) {
                    queue.push_back((exif, depth + 1));
                }
            }
            if let Some(next) = ifd.next {
                queue.push_back((next, depth));
            }
            out.push(ifd);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn le_header(ifd0: u32) -> Vec<u8> {
        let mut v = b"II*\0".to_vec();
        v.extend_from_slice(&ifd0.to_le_bytes());
        v
    }

    fn push_entry(
        v: &mut Vec<u8>,
        order: ByteOrder,
        tag: u16,
        typ: u16,
        count: u32,
        value: [u8; 4],
    ) {
        v.extend_from_slice(&order.u16_to(tag));
        v.extend_from_slice(&order.u16_to(typ));
        v.extend_from_slice(&order.u32_to(count));
        v.extend_from_slice(&value);
    }

    #[test]
    fn rejects_non_tiff_and_short_input() {
        assert!(Tiff::parse(b"").is_none());
        assert!(Tiff::parse(b"II*").is_none());
        assert!(Tiff::parse(b"II+\0\x08\0\0\0").is_none());
        assert!(Tiff::parse(b"\xFF\xD8\xFF\xE1\0\0\0\0").is_none());
        assert!(Tiff::parse(b"II*\0\x08\0\0\0").is_some());
        assert!(Tiff::parse(b"MM\0*\0\0\0\x08").is_some());
    }

    #[test]
    fn reads_inline_and_out_of_line_values_in_both_orders() {
        for order in [ByteOrder::Little, ByteOrder::Big] {
            let mut v = match order {
                ByteOrder::Little => b"II*\0".to_vec(),
                ByteOrder::Big => b"MM\0*".to_vec(),
            };
            v.extend_from_slice(&order.u32_to(8));
            v.extend_from_slice(&order.u16_to(3));
            let short = order.u16_to(6);
            push_entry(
                &mut v,
                order,
                tag::ORIENTATION,
                field::SHORT,
                1,
                [short[0], short[1], 0, 0],
            );
            // "Maker" (6 bytes with NUL) lives out of line at offset 50.
            push_entry(&mut v, order, tag::MAKE, field::ASCII, 6, order.u32_to(50));
            push_entry(
                &mut v,
                order,
                tag::F_NUMBER,
                field::RATIONAL,
                1,
                order.u32_to(56),
            );
            v.extend_from_slice(&order.u32_to(0));
            assert_eq!(v.len(), 50);
            v.extend_from_slice(b"Maker\0");
            v.extend_from_slice(&order.u32_to(28));
            v.extend_from_slice(&order.u32_to(10));

            let t = Tiff::parse(&v).unwrap();
            assert_eq!(t.order(), order);
            let ifd = t.ifd(t.ifd0_offset()).unwrap();
            assert_eq!(ifd.entries.len(), 3);
            assert_eq!(ifd.next, Some(0));
            assert_eq!(t.first_uint(&ifd, tag::ORIENTATION), Some(6));
            assert_eq!(
                t.ascii(&ifd.find(tag::MAKE).unwrap()).as_deref(),
                Some("Maker")
            );
            let f = ifd.find(tag::F_NUMBER).unwrap();
            assert_eq!(t.rational(&f, 0), Some((28, 10)));
            assert!((t.real(&f).unwrap() - 2.8).abs() < 1e-9);

            // A prefix that ends inside the out-of-line values keeps the inline ones.
            let short_buf = &v[..52];
            let t = Tiff::parse(short_buf).unwrap();
            let ifd = t.ifd(t.ifd0_offset()).unwrap();
            assert_eq!(t.first_uint(&ifd, tag::ORIENTATION), Some(6));
            assert_eq!(t.ascii(&ifd.find(tag::MAKE).unwrap()), None);
            assert_eq!(t.real(&ifd.find(tag::F_NUMBER).unwrap()), None);
        }
    }

    #[test]
    fn truncated_table_keeps_complete_entries() {
        let order = ByteOrder::Little;
        let mut v = le_header(8);
        v.extend_from_slice(&order.u16_to(2));
        push_entry(
            &mut v,
            order,
            tag::ORIENTATION,
            field::SHORT,
            1,
            [3, 0, 0, 0],
        );
        push_entry(
            &mut v,
            order,
            tag::IMAGE_WIDTH,
            field::LONG,
            1,
            order.u32_to(640),
        );
        v.extend_from_slice(&order.u32_to(0));
        let cut = &v[..8 + 2 + 12 + 5];
        let t = Tiff::parse(cut).unwrap();
        let ifd = t.ifd(8).unwrap();
        assert_eq!(ifd.entries.len(), 1);
        assert_eq!(ifd.next, None);
        assert_eq!(ifd.next_pos, None);
        assert_eq!(t.first_uint(&ifd, tag::ORIENTATION), Some(3));
    }

    #[test]
    fn hostile_counts_and_offsets_are_rejected_without_panicking() {
        let order = ByteOrder::Little;
        let mut v = le_header(8);
        v.extend_from_slice(&order.u16_to(3));
        // Count so large that type size * count overflows u32.
        push_entry(
            &mut v,
            order,
            tag::STRIP_OFFSETS,
            field::LONG,
            u32::MAX,
            order.u32_to(16),
        );
        // Offset at the very end of the address space.
        push_entry(
            &mut v,
            order,
            tag::MAKE,
            field::ASCII,
            100,
            order.u32_to(u32::MAX - 10),
        );
        // Unknown type.
        push_entry(&mut v, order, tag::MODEL, 99, 1, [0; 4]);
        v.extend_from_slice(&order.u32_to(u32::MAX));
        let t = Tiff::parse(&v).unwrap();
        let ifd = t.ifd(8).unwrap();
        for e in &ifd.entries {
            assert!(t.value_range(e).is_none());
            assert!(t.uint(e, 0).is_none());
            assert!(t.ascii(e).is_none());
            assert!(t.uints(e, 16).is_none());
        }
        assert!(t.ifd(u32::MAX).is_none());
        assert!(t.ifd(4).is_none());
        // Entry count beyond the sanity limit.
        let mut v = le_header(8);
        v.extend_from_slice(&order.u16_to(u16::MAX));
        assert!(Tiff::parse(&v).unwrap().ifd(8).is_none());
    }

    #[test]
    fn image_ifds_terminates_on_cycles() {
        let order = ByteOrder::Little;
        let mut v = le_header(8);
        // IFD0 at 8 with a SubIFD pointing at itself and a next pointer back to itself.
        v.extend_from_slice(&order.u16_to(2));
        push_entry(
            &mut v,
            order,
            tag::SUB_IFDS,
            field::LONG,
            1,
            order.u32_to(8),
        );
        push_entry(
            &mut v,
            order,
            tag::EXIF_IFD,
            field::LONG,
            1,
            order.u32_to(8),
        );
        v.extend_from_slice(&order.u32_to(8));
        let t = Tiff::parse(&v).unwrap();
        let ifds = t.image_ifds();
        assert_eq!(ifds.len(), 1);
        assert_eq!(ifds[0].offset, 8);
    }
}
