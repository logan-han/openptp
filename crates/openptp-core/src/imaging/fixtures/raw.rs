//! Synthetic RAW files other than DNG, laid out the way each kind keeps its previews and EXIF. The
//! raw data itself is junk.

use super::super::tiff::{field, tag, ByteOrder, Tiff};
use super::super::tiff_writer::{build, IfdBuilder, Value};
use super::{dng_thumbnail, exposure_ifd, synthetic_jpeg_with, FixtureExif, JpegFixtureOptions};

/// The kinds of RAW file `synthetic_raw` makes, named after their extensions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RawKind {
    Cr2,
    Cr3,
    Nef,
    Orf,
    Raf,
    Rw2,
}

impl RawKind {
    pub const ALL: [RawKind; 6] = [
        RawKind::Cr2,
        RawKind::Cr3,
        RawKind::Nef,
        RawKind::Orf,
        RawKind::Raf,
        RawKind::Rw2,
    ];

    pub fn extension(self) -> &'static str {
        match self {
            RawKind::Cr2 => "CR2",
            RawKind::Cr3 => "CR3",
            RawKind::Nef => "NEF",
            RawKind::Orf => "ORF",
            RawKind::Raf => "RAF",
            RawKind::Rw2 => "RW2",
        }
    }
}

/// A RAW file and the JPEG inside it that a viewer should show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawFixture {
    pub file: Vec<u8>,
    pub preview: Vec<u8>,
}

/// A RAW file of `kind` whose largest preview is the `width` x `height` picture `synthetic_jpeg`
/// makes from `seed`, with `exif` where that kind keeps it. There is a small thumbnail as well,
/// and in a CR2 a bigger JPEG stream that is raw data and no picture.
pub fn synthetic_raw(
    kind: RawKind,
    width: u32,
    height: u32,
    seed: u32,
    exif: &FixtureExif,
) -> RawFixture {
    let picture = |w: u32, h: u32, omit_exif: bool| {
        let options = JpegFixtureOptions {
            omit_exif,
            ..JpegFixtureOptions::default()
        };
        synthetic_jpeg_with(w, h, seed, exif, &options)
    };
    // These two have nowhere else to put it.
    let in_preview = matches!(kind, RawKind::Raf | RawKind::Rw2);
    let preview = picture(width, height, !in_preview);
    let thumbnail = picture(160, 120, true);
    let file = match kind {
        RawKind::Cr2 => cr2(&preview, width, height, &thumbnail, exif),
        RawKind::Cr3 => cr3(&preview, width, height, &thumbnail, exif),
        RawKind::Nef => nef(&preview, width, height, &thumbnail, exif),
        RawKind::Orf => orf(&preview, &thumbnail, exif),
        RawKind::Raf => raf(&preview),
        RawKind::Rw2 => rw2(&preview, exif),
    };
    RawFixture { file, preview }
}

const ORDER: ByteOrder = ByteOrder::Little;

fn len32(bytes: &[u8]) -> u32 {
    u32::try_from(bytes.len()).expect("fixtures stay far below 4 GiB")
}

/// Bytes that never look like the start of a JPEG.
fn junk(len: usize) -> Vec<u8> {
    (0..len).map(|i| (i * 37 % 127) as u8).collect()
}

/// A lossless JPEG stream as CR2 files keep their raw data in: a frame no viewer can show.
fn lossless_jpeg(width: u16, height: u16) -> Vec<u8> {
    let mut out = vec![0xFF, 0xD8, 0xFF, 0xC3, 0x00, 0x0B, 14];
    out.extend_from_slice(&height.to_be_bytes());
    out.extend_from_slice(&width.to_be_bytes());
    out.extend_from_slice(&[1, 1, 0x11, 0, 0xFF, 0xDA, 0x00, 0x08, 1, 1, 0, 1, 0, 0]);
    out.extend_from_slice(&junk(40_000));
    out.extend_from_slice(&[0xFF, 0xD9]);
    out
}

fn camera_ifd(exif: &FixtureExif) -> IfdBuilder {
    let mut ifd = IfdBuilder::new();
    ifd.ascii(tag::MAKE, &exif.make)
        .ascii(tag::MODEL, &exif.model)
        .short(tag::ORIENTATION, exif.orientation)
        .ascii(tag::DATE_TIME, &exif.date_time_original);
    ifd
}

fn exif_ifd(exif: &FixtureExif, width: u32, height: u32) -> IfdBuilder {
    let mut ifd = exposure_ifd(exif);
    ifd.long(tag::PIXEL_X_DIMENSION, width)
        .long(tag::PIXEL_Y_DIMENSION, height);
    ifd
}

/// An IFD whose picture is a JPEG found through JPEGInterchangeFormat, which gives no pixel size.
fn interchange_ifd(jpeg: &[u8]) -> IfdBuilder {
    let mut ifd = IfdBuilder::new();
    ifd.short(tag::COMPRESSION, 6)
        .set(tag::JPEG_INTERCHANGE_FORMAT, Value::Data(jpeg.to_vec()))
        .long(tag::JPEG_INTERCHANGE_FORMAT_LENGTH, len32(jpeg));
    ifd
}

fn cr2(preview: &[u8], width: u32, height: u32, thumbnail: &[u8], exif: &FixtureExif) -> Vec<u8> {
    let raw = lossless_jpeg(9000, 6000);
    let mut raw_ifd = IfdBuilder::new();
    raw_ifd
        .long(tag::IMAGE_WIDTH, 9000)
        .long(tag::IMAGE_LENGTH, 6000)
        .short(tag::COMPRESSION, 6)
        .long(tag::STRIP_BYTE_COUNTS, len32(&raw))
        .set(tag::STRIP_OFFSETS, Value::Data(raw))
        .set(tag::CR2_SLICES, Value::Shorts(vec![2, 3000, 3000]));
    let mut thumbnail_ifd = interchange_ifd(thumbnail);
    thumbnail_ifd.set_next(raw_ifd);
    let mut ifd0 = camera_ifd(exif);
    ifd0.long(tag::IMAGE_WIDTH, width)
        .long(tag::IMAGE_LENGTH, height)
        .set(tag::BITS_PER_SAMPLE, Value::Shorts(vec![8, 8, 8]))
        .short(tag::COMPRESSION, 6)
        .long(tag::STRIP_OFFSETS, 0)
        .long(tag::STRIP_BYTE_COUNTS, len32(preview))
        .set(
            tag::EXIF_IFD,
            Value::Ifds(vec![exif_ifd(exif, width, height)]),
        )
        .set_next(thumbnail_ifd);
    // The thumbnail comes before the preview, so the preview goes at the end.
    let mut out = build(ORDER, &ifd0);
    let entry = Tiff::parse(&out)
        .and_then(|tiff| tiff.ifd(tiff.ifd0_offset())?.find(tag::STRIP_OFFSETS))
        .expect("set above");
    let at = len32(&out);
    out[entry.pos + 8..entry.pos + 12].copy_from_slice(&ORDER.u32_to(at));
    out.extend_from_slice(preview);
    out
}

/// More than the media pipeline reads from the start of a file, so the large preview, which has no
/// size in its tags, lies beyond it while the small one doesn't.
const NEF_RAW_LEN: usize = 300_000;

fn nef(preview: &[u8], width: u32, height: u32, small: &[u8], exif: &FixtureExif) -> Vec<u8> {
    let (thumb, w, h) = dng_thumbnail(preview, width, height);
    let mut raw = IfdBuilder::new();
    raw.long(tag::NEW_SUBFILE_TYPE, 0)
        .long(tag::IMAGE_WIDTH, width)
        .long(tag::IMAGE_LENGTH, height)
        .short(tag::BITS_PER_SAMPLE, 14)
        .short(tag::COMPRESSION, 34713)
        .short(tag::PHOTOMETRIC, 32803)
        .set(tag::STRIP_OFFSETS, Value::Data(junk(NEF_RAW_LEN)))
        .long(tag::STRIP_BYTE_COUNTS, NEF_RAW_LEN as u32);
    let mut ifd0 = camera_ifd(exif);
    ifd0.long(tag::NEW_SUBFILE_TYPE, 1)
        .long(tag::IMAGE_WIDTH, w)
        .long(tag::IMAGE_LENGTH, h)
        .set(tag::BITS_PER_SAMPLE, Value::Shorts(vec![8, 8, 8]))
        .short(tag::COMPRESSION, 1)
        .short(tag::PHOTOMETRIC, 2)
        .set(tag::STRIP_OFFSETS, Value::Data(thumb))
        .short(tag::SAMPLES_PER_PIXEL, 3)
        .long(tag::ROWS_PER_STRIP, h)
        .long(tag::STRIP_BYTE_COUNTS, w * h * 3)
        .set(
            tag::SUB_IFDS,
            Value::Ifds(vec![interchange_ifd(small), raw, interchange_ifd(preview)]),
        )
        .set(
            tag::EXIF_IFD,
            Value::Ifds(vec![exif_ifd(exif, width, height)]),
        );
    build(ORDER, &ifd0)
}

fn rw2(preview: &[u8], exif: &FixtureExif) -> Vec<u8> {
    let mut ifd0 = camera_ifd(exif);
    ifd0.set(0x002E, Value::Undefined(preview.to_vec()));
    let mut out = build(ORDER, &ifd0);
    out[2..4].copy_from_slice(&[0x55, 0x00]);
    out.extend_from_slice(&junk(40_000));
    out
}

fn orf(preview: &[u8], thumbnail: &[u8], exif: &FixtureExif) -> Vec<u8> {
    // Offsets in the note count from its own start: a name, the byte order, a version, two IFDs
    // of 30 bytes each, then the pictures.
    const MAIN: u32 = 12;
    const SETTINGS: u32 = MAIN + 30;
    const PICTURES: u32 = SETTINGS + 30;
    let mut note = b"OLYMPUS\0II\x03\0".to_vec();
    let mut ifd = |entries: [(u16, u16, u32, u32); 2]| {
        note.extend_from_slice(&ORDER.u16_to(2));
        for (tag, kind, count, value) in entries {
            note.extend_from_slice(&ORDER.u16_to(tag));
            note.extend_from_slice(&ORDER.u16_to(kind));
            note.extend_from_slice(&ORDER.u32_to(count));
            note.extend_from_slice(&ORDER.u32_to(value));
        }
        note.extend_from_slice(&[0; 4]);
    };
    ifd([
        (0x0100, field::UNDEFINED, len32(thumbnail), PICTURES),
        (0x2020, field::IFD, 1, SETTINGS),
    ]);
    ifd([
        (0x0101, field::LONG, 1, PICTURES + len32(thumbnail)),
        (0x0102, field::LONG, 1, len32(preview)),
    ]);
    note.extend_from_slice(thumbnail);
    note.extend_from_slice(preview);

    let mut exif_ifd = exposure_ifd(exif);
    exif_ifd.set(tag::MAKER_NOTE, Value::Undefined(note));
    let mut ifd0 = camera_ifd(exif);
    ifd0.long(tag::IMAGE_WIDTH, 5240)
        .long(tag::IMAGE_LENGTH, 3912)
        .short(tag::BITS_PER_SAMPLE, 16)
        .short(tag::COMPRESSION, 1)
        .short(tag::PHOTOMETRIC, 1)
        .set(tag::STRIP_OFFSETS, Value::Data(junk(40_000)))
        .long(tag::STRIP_BYTE_COUNTS, 40_000)
        .set(tag::EXIF_IFD, Value::Ifds(vec![exif_ifd]));
    let mut out = build(ORDER, &ifd0);
    out[2..4].copy_from_slice(b"RO");
    out
}

fn raf(preview: &[u8]) -> Vec<u8> {
    const JPEG_AT: u32 = 148;
    let mut out = b"FUJIFILMCCD-RAW 0201FF000001Fixture Camera".to_vec();
    out.resize(84, 0);
    out.extend_from_slice(&JPEG_AT.to_be_bytes());
    out.extend_from_slice(&len32(preview).to_be_bytes());
    out.resize(JPEG_AT as usize, 0);
    out.extend_from_slice(preview);
    out.extend_from_slice(&junk(40_000));
    out
}

fn a_box(kind: &[u8; 4], contents: &[&[u8]]) -> Vec<u8> {
    let contents = contents.concat();
    let mut out = (len32(&contents) + 8).to_be_bytes().to_vec();
    out.extend_from_slice(kind);
    out.extend_from_slice(&contents);
    out
}

/// A track of one sample of `len` bytes at `offset`, described as a `format` picture.
fn cr3_track(format: &[u8; 4], width: u32, height: u32, offset: u64, len: u32) -> Vec<u8> {
    let mut entry = vec![0; 82];
    let side = |v: u32| u16::try_from(v).unwrap_or(u16::MAX).to_be_bytes();
    entry[24..26].copy_from_slice(&side(width));
    entry[26..28].copy_from_slice(&side(height));
    let one = 1u32.to_be_bytes();
    let described = a_box(
        b"stsd",
        &[
            &[0; 4],
            &one,
            &a_box(b"CRAW", &[&entry, &a_box(format, &[&[0; 4]])]),
        ],
    );
    let sizes = a_box(b"stsz", &[&[0; 8], &one, &len.to_be_bytes()]);
    let offsets = a_box(b"co64", &[&[0; 4], &one, &offset.to_be_bytes()]);
    let tables = a_box(b"stbl", &[&described, &sizes, &offsets]);
    let info = a_box(b"minf", &[&a_box(b"vmhd", &[&[0; 12]]), &tables]);
    a_box(
        b"trak",
        &[&a_box(b"tkhd", &[&[0; 84]]), &a_box(b"mdia", &[&info])],
    )
}

fn cr3(preview: &[u8], width: u32, height: u32, thumbnail: &[u8], exif: &FixtureExif) -> Vec<u8> {
    const METADATA: [u8; 16] = *b"\x85\xC0\xB6\x87\x82\x0F\x11\xE0\x81\x11\xF4\xCE\x46\x2B\x6A\x48";
    const PREVIEW: [u8; 16] = *b"\xEA\xF4\x2B\x5E\x1C\x98\x4B\x88\xB9\xFB\xB7\xDC\x40\x6E\x4D\x16";
    let mut ifd0 = camera_ifd(exif);
    ifd0.long(tag::IMAGE_WIDTH, width)
        .long(tag::IMAGE_LENGTH, height);
    let small = |bytes: &[u8]| -> Vec<u8> {
        // Version, the size in pixels, the length, and four more bytes.
        let mut out = vec![0, 0, 0, 0, 0, 160, 0, 120];
        out.extend_from_slice(&len32(bytes).to_be_bytes());
        out.extend_from_slice(&[0, 1, 0, 0]);
        out.extend_from_slice(bytes);
        out
    };
    let metadata = a_box(
        b"uuid",
        &[
            &METADATA,
            &a_box(b"CMT1", &[&build(ORDER, &ifd0)]),
            &a_box(b"CMT2", &[&build(ORDER, &exif_ifd(exif, width, height))]),
            &a_box(b"THMB", &[&small(thumbnail)]),
        ],
    );
    let raw = junk(40_000);
    let start = a_box(b"ftyp", &[b"crx ", &[0, 0, 0, 1], b"crx isom"]);
    // The tracks give offsets into `mdat`, which comes last: lay everything out once to find it.
    let layout = |pictures_at: u64| {
        let raw_at = pictures_at + u64::from(len32(preview));
        let moov = a_box(
            b"moov",
            &[
                &metadata,
                &cr3_track(b"JPEG", width, height, pictures_at, len32(preview)),
                &cr3_track(b"CMP1", 9000, 6000, raw_at, len32(&raw)),
            ],
        );
        let mut half = vec![0, 0, 0, 0, 0, 1, 0, 160, 0, 120, 0, 1];
        half.extend_from_slice(&len32(thumbnail).to_be_bytes());
        half.extend_from_slice(thumbnail);
        let preview_box = a_box(
            b"uuid",
            &[&PREVIEW, &[0; 7], &[1], &a_box(b"PRVW", &[&half])],
        );
        [start.clone(), moov, preview_box].concat()
    };
    let mut out = layout(0);
    let pictures_at = u64::from(len32(&out)) + 8;
    out = layout(pictures_at);
    out.extend_from_slice(&a_box(b"mdat", &[preview, &raw]));
    out
}
