//! Small TIFF writer: lays out IFDs, out-of-line values, child IFDs and data blocks with
//! correct offsets in either byte order. Used to build the synthetic fixtures (EXIF blocks and
//! DNG files) and to rebuild a minimal EXIF block when cropping a DNG preview.
//!
//! Layout: header, IFD0 with its out-of-line values, then child IFDs depth first, then the
//! next IFD in the chain, and finally every data block in the order its entry was written.
//! Every offset is word aligned, as TIFF 6.0 requires.

use super::tiff::{field, ByteOrder};

/// The value of one IFD entry.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Value {
    Bytes(Vec<u8>),
    /// Written with a terminating NUL.
    Ascii(String),
    Shorts(Vec<u16>),
    Longs(Vec<u32>),
    Rationals(Vec<(u32, u32)>),
    SRationals(Vec<(i32, i32)>),
    Undefined(Vec<u8>),
    /// Pointers to child IFDs (EXIF IFD, SubIFDs), written as LONG offsets.
    Ifds(Vec<IfdBuilder>),
    /// Offset of a data block (an image strip, a JPEG thumbnail), written as a LONG. The block
    /// goes after all IFDs; the caller records its length in the matching byte-count tag.
    Data(Vec<u8>),
}

impl Value {
    fn field_type(&self) -> u16 {
        match self {
            Value::Bytes(_) => field::BYTE,
            Value::Ascii(_) => field::ASCII,
            Value::Shorts(_) => field::SHORT,
            Value::Longs(_) | Value::Ifds(_) | Value::Data(_) => field::LONG,
            Value::Rationals(_) => field::RATIONAL,
            Value::SRationals(_) => field::SRATIONAL,
            Value::Undefined(_) => field::UNDEFINED,
        }
    }

    fn count(&self) -> usize {
        match self {
            Value::Bytes(v) | Value::Undefined(v) => v.len(),
            Value::Ascii(s) => s.len() + 1,
            Value::Shorts(v) => v.len(),
            Value::Longs(v) => v.len(),
            Value::Rationals(v) => v.len(),
            Value::SRationals(v) => v.len(),
            Value::Ifds(v) => v.len(),
            Value::Data(_) => 1,
        }
    }

    /// Serialised value bytes for plain values (not IFD pointers or data blocks).
    fn encode(&self, order: ByteOrder) -> Vec<u8> {
        let mut out = Vec::new();
        match self {
            Value::Bytes(v) | Value::Undefined(v) => out.extend_from_slice(v),
            Value::Ascii(s) => {
                out.extend_from_slice(s.as_bytes());
                out.push(0);
            }
            Value::Shorts(v) => v
                .iter()
                .for_each(|x| out.extend_from_slice(&order.u16_to(*x))),
            Value::Longs(v) => v
                .iter()
                .for_each(|x| out.extend_from_slice(&order.u32_to(*x))),
            Value::Rationals(v) => v.iter().for_each(|(n, d)| {
                out.extend_from_slice(&order.u32_to(*n));
                out.extend_from_slice(&order.u32_to(*d));
            }),
            Value::SRationals(v) => v.iter().for_each(|(n, d)| {
                out.extend_from_slice(&order.u32_to(n.cast_unsigned()));
                out.extend_from_slice(&order.u32_to(d.cast_unsigned()));
            }),
            Value::Ifds(_) | Value::Data(_) => {}
        }
        out
    }
}

/// An IFD under construction. Entries are written sorted by tag, as TIFF requires.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct IfdBuilder {
    entries: Vec<(u16, Value)>,
    next: Option<Box<IfdBuilder>>,
}

impl IfdBuilder {
    pub(crate) fn new() -> IfdBuilder {
        IfdBuilder::default()
    }

    /// Sets `tag`, replacing any earlier value.
    pub(crate) fn set(&mut self, tag: u16, value: Value) -> &mut IfdBuilder {
        self.entries.retain(|(t, _)| *t != tag);
        self.entries.push((tag, value));
        self
    }

    pub(crate) fn short(&mut self, tag: u16, v: u16) -> &mut IfdBuilder {
        self.set(tag, Value::Shorts(vec![v]))
    }

    pub(crate) fn long(&mut self, tag: u16, v: u32) -> &mut IfdBuilder {
        self.set(tag, Value::Longs(vec![v]))
    }

    pub(crate) fn ascii(&mut self, tag: u16, v: &str) -> &mut IfdBuilder {
        self.set(tag, Value::Ascii(v.to_string()))
    }

    pub(crate) fn rational(&mut self, tag: u16, num: u32, den: u32) -> &mut IfdBuilder {
        self.set(tag, Value::Rationals(vec![(num, den)]))
    }

    pub(crate) fn has(&self, tag: u16) -> bool {
        self.entries.iter().any(|(t, _)| *t == tag)
    }

    /// Links `next` as the following IFD in the chain (IFD1 after IFD0).
    pub(crate) fn set_next(&mut self, next: IfdBuilder) -> &mut IfdBuilder {
        self.next = Some(Box::new(next));
        self
    }
}

/// Serialises a complete TIFF structure (header included) rooted at `ifd0`.
pub(crate) fn build(order: ByteOrder, ifd0: &IfdBuilder) -> Vec<u8> {
    let mut w = Writer {
        order,
        out: Vec::new(),
        data_patches: Vec::new(),
    };
    match order {
        ByteOrder::Little => w.out.extend_from_slice(b"II*\0"),
        ByteOrder::Big => w.out.extend_from_slice(b"MM\0*"),
    }
    w.out.extend_from_slice(&order.u32_to(8));
    w.write_ifd(ifd0);
    let patches = std::mem::take(&mut w.data_patches);
    for (patch_at, data) in patches {
        w.align();
        let at = w.offset();
        w.out.extend_from_slice(data);
        w.patch_u32(patch_at, at);
    }
    w.out
}

struct Writer<'a> {
    order: ByteOrder,
    out: Vec<u8>,
    /// Entry positions waiting for the offset of their data block.
    data_patches: Vec<(usize, &'a [u8])>,
}

impl<'a> Writer<'a> {
    fn align(&mut self) {
        if self.out.len() % 2 == 1 {
            self.out.push(0);
        }
    }

    fn offset(&self) -> u32 {
        u32::try_from(self.out.len()).expect("TIFF structures written here stay far below 4 GiB")
    }

    fn patch_u32(&mut self, at: usize, value: u32) {
        self.out[at..at + 4].copy_from_slice(&self.order.u32_to(value));
    }

    /// Writes `ifd` and everything it references; returns its offset.
    fn write_ifd(&mut self, ifd: &'a IfdBuilder) -> u32 {
        self.align();
        let ifd_offset = self.offset();
        let mut entries: Vec<&(u16, Value)> = ifd.entries.iter().collect();
        entries.sort_by_key(|(tag, _)| *tag);

        let count = u16::try_from(entries.len()).expect("IFDs written here have few entries");
        self.out.extend_from_slice(&self.order.u16_to(count));
        let table = self.out.len();
        self.out.resize(table + entries.len() * 12 + 4, 0);

        let mut child_patches: Vec<(usize, &'a IfdBuilder)> = Vec::new();
        for (i, (tag, value)) in entries.iter().enumerate() {
            let pos = table + i * 12;
            let count = u32::try_from(value.count()).expect("value counts stay small");
            self.out[pos..pos + 2].copy_from_slice(&self.order.u16_to(*tag));
            self.out[pos + 2..pos + 4].copy_from_slice(&self.order.u16_to(value.field_type()));
            self.out[pos + 4..pos + 8].copy_from_slice(&self.order.u32_to(count));
            match value {
                Value::Ifds(children) if children.len() == 1 => {
                    child_patches.push((pos + 8, &children[0]))
                }
                Value::Ifds(children) => {
                    self.align();
                    let array = self.out.len();
                    self.out.resize(array + children.len() * 4, 0);
                    let array_offset = u32::try_from(array).expect("small structure");
                    self.patch_u32(pos + 8, array_offset);
                    for (j, child) in children.iter().enumerate() {
                        child_patches.push((array + j * 4, child));
                    }
                }
                Value::Data(data) => self.data_patches.push((pos + 8, data)),
                plain => {
                    let bytes = plain.encode(self.order);
                    if bytes.len() <= 4 {
                        self.out[pos + 8..pos + 8 + bytes.len()].copy_from_slice(&bytes);
                    } else {
                        self.align();
                        let at = self.offset();
                        self.out.extend_from_slice(&bytes);
                        self.patch_u32(pos + 8, at);
                    }
                }
            }
        }

        for (patch_at, child) in child_patches {
            let child_offset = self.write_ifd(child);
            self.patch_u32(patch_at, child_offset);
        }
        if let Some(next) = &ifd.next {
            let next_offset = self.write_ifd(next);
            self.patch_u32(table + entries.len() * 12, next_offset);
        }
        ifd_offset
    }
}

#[cfg(test)]
mod tests {
    use super::super::tiff::{tag, Tiff};
    use super::*;

    #[test]
    fn round_trips_through_the_reader_in_both_orders() {
        for order in [ByteOrder::Little, ByteOrder::Big] {
            let mut exif = IfdBuilder::new();
            exif.rational(tag::EXPOSURE_TIME, 1, 250)
                .set(tag::EXPOSURE_BIAS, Value::SRationals(vec![(-2, 3)]))
                .short(tag::PIXEL_X_DIMENSION, 4000);
            let mut sub_a = IfdBuilder::new();
            sub_a.long(tag::NEW_SUBFILE_TYPE, 0);
            let mut sub_b = IfdBuilder::new();
            sub_b
                .long(tag::NEW_SUBFILE_TYPE, 1)
                .set(tag::STRIP_OFFSETS, Value::Data(vec![0xAB; 5]));
            let mut ifd1 = IfdBuilder::new();
            ifd1.short(tag::COMPRESSION, 6);
            let mut ifd0 = IfdBuilder::new();
            ifd0.ascii(tag::MAKE, "Example Camera Makers, Ltd.")
                .short(tag::ORIENTATION, 8)
                .set(tag::EXIF_IFD, Value::Ifds(vec![exif]))
                .set(tag::SUB_IFDS, Value::Ifds(vec![sub_a, sub_b]))
                .set_next(ifd1);
            let bytes = build(order, &ifd0);

            let t = Tiff::parse(&bytes).unwrap();
            assert_eq!(t.order(), order);
            let ifd0 = t.ifd(t.ifd0_offset()).unwrap();
            let tags: Vec<u16> = ifd0.entries.iter().map(|e| e.tag).collect();
            let mut sorted = tags.clone();
            sorted.sort_unstable();
            assert_eq!(tags, sorted, "entries must be sorted");
            assert_eq!(
                t.ascii(&ifd0.find(tag::MAKE).unwrap()).as_deref(),
                Some("Example Camera Makers, Ltd.")
            );
            assert_eq!(t.first_uint(&ifd0, tag::ORIENTATION), Some(8));

            let exif = t.child(&ifd0, tag::EXIF_IFD).unwrap();
            assert_eq!(
                t.rational(&exif.find(tag::EXPOSURE_TIME).unwrap(), 0),
                Some((1, 250))
            );
            assert_eq!(
                t.srational(&exif.find(tag::EXPOSURE_BIAS).unwrap(), 0),
                Some((-2, 3))
            );
            assert_eq!(t.first_uint(&exif, tag::PIXEL_X_DIMENSION), Some(4000));

            let subs = t.uints(&ifd0.find(tag::SUB_IFDS).unwrap(), 4).unwrap();
            assert_eq!(subs.len(), 2);
            let sub_b = t.ifd(subs[1]).unwrap();
            let strip = t.first_uint(&sub_b, tag::STRIP_OFFSETS).unwrap() as usize;
            assert_eq!(&bytes[strip..strip + 5], &[0xAB; 5]);
            assert_eq!(strip % 2, 0);

            let ifd1 = t.ifd(ifd0.next.unwrap()).unwrap();
            assert_eq!(t.first_uint(&ifd1, tag::COMPRESSION), Some(6));
            assert_eq!(ifd1.next, Some(0));
            assert_eq!(t.image_ifds().len(), 5);
        }
    }
}
