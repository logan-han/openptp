//! Synthetic test/demo images with real metadata. Used by unit tests across the crate and by
//! `demo::ensure_demo_assets`, so it is part of the public API (not `cfg(test)`).
//!
//! The picture is a deterministic function of the seed: a diagonal gradient between two muted
//! colours, a few discs and rectangles, fine luminance grain (so files compress and decode
//! like photos rather than flat artwork), and pure-colour corner markers that make
//! orientation and crop mistakes visible. Generation is a few nanoseconds per pixel in
//! release builds; JPEG encoding dominates.

mod raw;

use image::{DynamicImage, ImageEncoder, RgbImage};

pub use self::raw::{synthetic_raw, RawFixture, RawKind};

use super::raster::{self, ChromaSampling};
use super::tiff::{tag, ByteOrder};
use super::tiff_writer::{build, IfdBuilder, Value};

/// EXIF fields to embed in a fixture.
#[derive(Debug, Clone, PartialEq)]
pub struct FixtureExif {
    pub make: String,
    pub model: String,
    /// "YYYY:MM:DD HH:MM:SS" (EXIF format).
    pub date_time_original: String,
    pub orientation: u16,
    pub f_number: f32,
    /// Seconds, e.g. 1.0/250.0.
    pub exposure_time: f64,
    pub iso: u32,
    pub focal_length_mm: f32,
    pub focal_length_35mm: u32,
    /// Embed an IFD1 thumbnail (160x120-ish JPEG) like a real camera does.
    pub with_thumbnail: bool,
}

impl Default for FixtureExif {
    fn default() -> Self {
        Self {
            make: "OpenPTP".into(),
            model: "Fixture Camera".into(),
            date_time_original: "2026:11:01 09:30:00".into(),
            orientation: 1,
            f_number: 2.8,
            exposure_time: 1.0 / 250.0,
            iso: 200,
            focal_length_mm: 18.3,
            focal_length_35mm: 28,
            with_thumbnail: true,
        }
    }
}

/// Less common variations of `synthetic_jpeg`, for tests of metadata handling.
#[derive(Debug, Clone, PartialEq)]
pub struct JpegFixtureOptions {
    /// JPEG quality of the main image, 1..=100. The fixture uses 4:2:0 chroma like most
    /// camera JPEGs.
    pub quality: u8,
    /// Write the EXIF block big-endian ("MM") instead of little-endian ("II").
    pub big_endian: bool,
    /// Store PixelXDimension/PixelYDimension as LONG instead of SHORT.
    pub long_pixel_dimensions: bool,
    /// LensModel (0xA434) for the EXIF IFD.
    pub lens_model: Option<String>,
    /// ExposureBiasValue in EV as a signed rational, e.g. `(-7, 10)` for -0.7 EV.
    pub exposure_bias: Option<(i32, i32)>,
    /// OffsetTimeOriginal (0x9011), e.g. "+10:00".
    pub offset_time_original: Option<String>,
    /// Leave out the APP1 Exif segment entirely.
    pub omit_exif: bool,
    /// ICC profile to embed in APP2 "ICC_PROFILE" segments.
    pub icc_profile: Option<Vec<u8>>,
    /// Profile bytes per APP2 segment, at most 65519. Smaller values force a profile that
    /// spans several segments.
    pub icc_chunk_len: usize,
    /// Add an XMP packet (APP1) after the EXIF, as editors and many cameras do. It records the
    /// original orientation and size, so a crop must not carry it over.
    pub with_xmp: bool,
    /// Add an MPF index (APP2 "MPF"), as cameras that append preview images do.
    pub with_mpf: bool,
}

impl Default for JpegFixtureOptions {
    fn default() -> Self {
        Self {
            quality: 90,
            big_endian: false,
            long_pixel_dimensions: false,
            lens_model: None,
            exposure_bias: None,
            offset_time_original: None,
            omit_exif: false,
            icc_profile: None,
            icc_chunk_len: MAX_ICC_CHUNK,
            with_xmp: false,
            with_mpf: false,
        }
    }
}

/// Less common variations of `synthetic_dng`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DngFixtureOptions {
    /// Write the file big-endian ("MM") instead of little-endian ("II").
    pub big_endian: bool,
    /// LensModel (0xA434) for the EXIF IFD.
    pub lens_model: Option<String>,
    /// Further JPEG previews `(jpeg, width, height)`, each in its own SubIFD after the main
    /// preview, with its data after the main preview's.
    pub extra_previews: Vec<(Vec<u8>, u32, u32)>,
}

const MAX_ICC_CHUNK: usize = 65535 - 2 - 14;
/// Largest edge of the IFD0 thumbnail in `synthetic_dng`; small enough that the thumbnail
/// sits within the first 64 KiB of the file.
const DNG_THUMB_EDGE: u32 = 128;
const DNG_RAW_EDGE: u32 = 16;

/// A `width` x `height` JPEG with a deterministic, recognisable pattern derived from `seed`
/// (gradient + shapes + a corner marker so orientation/crop mistakes are detectable in
/// tests: the top-left 1/8 x 1/8 block is pure red, top-right pure green, bottom-left pure
/// blue in the *stored* pixel grid), plus EXIF from `exif`.
///
/// The EXIF block is little-endian: IFD0 Make/Model/Orientation/DateTime (plus resolution),
/// an EXIF IFD with ExposureTime, FNumber, ISO, DateTimeOriginal, FocalLength,
/// FocalLengthIn35mmFilm and PixelXDimension/PixelYDimension (SHORT), and, when
/// `exif.with_thumbnail`, an IFD1 JPEG thumbnail of the same picture that fits 160x120. Like a
/// camera file, the APP1 segment comes straight after SOI. Sizes are clamped to 1..=65535.
pub fn synthetic_jpeg(width: u32, height: u32, seed: u32, exif: &FixtureExif) -> Vec<u8> {
    synthetic_jpeg_with(width, height, seed, exif, &JpegFixtureOptions::default())
}

/// `synthetic_jpeg` with extra metadata variations; see `JpegFixtureOptions`.
pub fn synthetic_jpeg_with(
    width: u32,
    height: u32,
    seed: u32,
    exif: &FixtureExif,
    options: &JpegFixtureOptions,
) -> Vec<u8> {
    let (width, height) = (
        width.clamp(1, raster::MAX_JPEG_DIMENSION),
        height.clamp(1, raster::MAX_JPEG_DIMENSION),
    );
    let body = encode_fixture(
        &pattern(width, height, seed),
        width,
        height,
        options.quality,
        ChromaSampling::Half,
    );

    let mut segments: Vec<(u8, Vec<u8>)> = Vec::new();
    let exif_block = if options.omit_exif {
        None
    } else {
        jpeg_exif_block(width, height, seed, exif, options)
    };
    if let Some(block) = exif_block {
        let mut app1 = b"Exif\0\0".to_vec();
        app1.extend_from_slice(&block);
        segments.push((0xE1, app1));
    }
    if options.with_xmp {
        segments.push((0xE1, xmp_packet(exif.orientation, width, height)));
    }
    if let Some(icc) = options.icc_profile.as_deref().filter(|p| !p.is_empty()) {
        let chunk_len = options.icc_chunk_len.clamp(1, MAX_ICC_CHUNK);
        let chunks: Vec<&[u8]> = icc.chunks(chunk_len).collect();
        let total = u8::try_from(chunks.len()).unwrap_or(u8::MAX);
        for (i, chunk) in chunks.iter().take(usize::from(u8::MAX)).enumerate() {
            let mut payload = b"ICC_PROFILE\0".to_vec();
            payload.push(u8::try_from(i + 1).unwrap_or(u8::MAX));
            payload.push(total);
            payload.extend_from_slice(chunk);
            segments.push((0xE2, payload));
        }
    }
    if options.with_mpf {
        segments.push((0xE2, mpf_index()));
    }
    splice_segments(&body, &segments)
}

/// A minimal but valid little-endian DNG: IFD0 with a small uncompressed RGB thumbnail
/// (NewSubFileType 1), Make/Model/Orientation/DateTime, a SubIFD with a tiny fake CFA raw
/// image, and a SubIFD holding `preview_jpeg` (Compression 7, NewSubFileType 1).
///
/// All IFDs come first and the image data after them, thumbnail (at most 128 px, made from
/// the preview) first and preview last, as cameras write them: the IFDs and the thumbnail
/// sit within the first 64 KiB while a large preview extends far beyond. The EXIF IFD
/// carries the exposure fields of `exif` and PixelXDimension/PixelYDimension of the preview.
/// `exif.with_thumbnail` doesn't apply: a DNG's IFD0 always describes its thumbnail.
pub fn synthetic_dng(
    preview_jpeg: &[u8],
    preview_width: u32,
    preview_height: u32,
    exif: &FixtureExif,
) -> Vec<u8> {
    synthetic_dng_with(
        preview_jpeg,
        preview_width,
        preview_height,
        exif,
        &DngFixtureOptions::default(),
    )
}

/// `synthetic_dng` with variations; see `DngFixtureOptions`.
pub fn synthetic_dng_with(
    preview_jpeg: &[u8],
    preview_width: u32,
    preview_height: u32,
    exif: &FixtureExif,
    options: &DngFixtureOptions,
) -> Vec<u8> {
    let order = if options.big_endian {
        ByteOrder::Big
    } else {
        ByteOrder::Little
    };
    let (thumb, thumb_w, thumb_h) = dng_thumbnail(preview_jpeg, preview_width, preview_height);

    let mut raw = IfdBuilder::new();
    let raw_len = DNG_RAW_EDGE * DNG_RAW_EDGE * 2;
    raw.long(tag::NEW_SUBFILE_TYPE, 0)
        .long(tag::IMAGE_WIDTH, DNG_RAW_EDGE)
        .long(tag::IMAGE_LENGTH, DNG_RAW_EDGE)
        .short(tag::BITS_PER_SAMPLE, 16)
        .short(tag::COMPRESSION, 1)
        .short(tag::PHOTOMETRIC, 32803)
        .set(tag::STRIP_OFFSETS, Value::Data(fake_cfa(order)))
        .short(tag::SAMPLES_PER_PIXEL, 1)
        .long(tag::ROWS_PER_STRIP, DNG_RAW_EDGE)
        .long(tag::STRIP_BYTE_COUNTS, raw_len)
        .short(tag::PLANAR_CONFIGURATION, 1)
        .set(tag::CFA_REPEAT_PATTERN_DIM, Value::Shorts(vec![2, 2]))
        .set(tag::CFA_PATTERN, Value::Bytes(vec![0, 1, 1, 2]))
        .long(tag::WHITE_LEVEL, 16383);

    let mut sub_ifds = vec![raw];
    let previews = std::iter::once((preview_jpeg, preview_width, preview_height)).chain(
        options
            .extra_previews
            .iter()
            .map(|(j, w, h)| (j.as_slice(), *w, *h)),
    );
    for (jpeg, w, h) in previews {
        let mut p = IfdBuilder::new();
        p.long(tag::NEW_SUBFILE_TYPE, 1)
            .long(tag::IMAGE_WIDTH, w)
            .long(tag::IMAGE_LENGTH, h)
            .set(tag::BITS_PER_SAMPLE, Value::Shorts(vec![8, 8, 8]))
            .short(tag::COMPRESSION, 7)
            .short(tag::PHOTOMETRIC, 6)
            .set(tag::STRIP_OFFSETS, Value::Data(jpeg.to_vec()))
            .short(tag::SAMPLES_PER_PIXEL, 3)
            .long(tag::ROWS_PER_STRIP, h)
            .long(
                tag::STRIP_BYTE_COUNTS,
                u32::try_from(jpeg.len()).unwrap_or(u32::MAX),
            )
            .short(tag::PLANAR_CONFIGURATION, 1)
            .long(tag::PREVIEW_COLOR_SPACE, 2);
        sub_ifds.push(p);
    }

    let mut exif_ifd = exposure_ifd(exif);
    exif_ifd
        .long(tag::PIXEL_X_DIMENSION, preview_width)
        .long(tag::PIXEL_Y_DIMENSION, preview_height);
    if let Some(lens) = &options.lens_model {
        exif_ifd.ascii(tag::LENS_MODEL, lens);
    }

    let mut ifd0 = IfdBuilder::new();
    ifd0.long(tag::NEW_SUBFILE_TYPE, 1)
        .long(tag::IMAGE_WIDTH, thumb_w)
        .long(tag::IMAGE_LENGTH, thumb_h)
        .set(tag::BITS_PER_SAMPLE, Value::Shorts(vec![8, 8, 8]))
        .short(tag::COMPRESSION, 1)
        .short(tag::PHOTOMETRIC, 2)
        .ascii(tag::MAKE, &exif.make)
        .ascii(tag::MODEL, &exif.model)
        .set(tag::STRIP_OFFSETS, Value::Data(thumb))
        .short(tag::ORIENTATION, exif.orientation)
        .short(tag::SAMPLES_PER_PIXEL, 3)
        .long(tag::ROWS_PER_STRIP, thumb_h)
        .long(tag::STRIP_BYTE_COUNTS, thumb_w * thumb_h * 3)
        .short(tag::PLANAR_CONFIGURATION, 1)
        .ascii(tag::DATE_TIME, &exif.date_time_original)
        .set(tag::SUB_IFDS, Value::Ifds(sub_ifds))
        .set(tag::EXIF_IFD, Value::Ifds(vec![exif_ifd]))
        .set(tag::DNG_VERSION, Value::Bytes(vec![1, 4, 0, 0]))
        .set(tag::DNG_BACKWARD_VERSION, Value::Bytes(vec![1, 1, 0, 0]))
        .ascii(tag::UNIQUE_CAMERA_MODEL, &exif.model)
        .set(
            tag::COLOR_MATRIX_1,
            Value::SRationals(vec![
                (10000, 10000),
                (0, 10000),
                (0, 10000),
                (0, 10000),
                (10000, 10000),
                (0, 10000),
                (0, 10000),
                (0, 10000),
                (10000, 10000),
            ]),
        )
        .set(
            tag::AS_SHOT_NEUTRAL,
            Value::Rationals(vec![(1, 2), (1, 1), (2, 3)]),
        )
        .short(tag::CALIBRATION_ILLUMINANT_1, 21);
    build(order, &ifd0)
}

/// A `width` x `height` PNG (8-bit RGB, no metadata) with the same pattern and corner markers
/// as `synthetic_jpeg`. Lossless, so tests can compare exact pixels.
pub fn synthetic_png(width: u32, height: u32, seed: u32) -> Vec<u8> {
    let (width, height) = (width.max(1), height.max(1));
    let pixels = pattern(width, height, seed);
    let mut out = Vec::new();
    image::codecs::png::PngEncoder::new_with_quality(
        &mut out,
        image::codecs::png::CompressionType::Fast,
        image::codecs::png::FilterType::Sub,
    )
    .write_image(&pixels, width, height, image::ExtendedColorType::Rgb8)
    .expect("encoding an in-memory RGB8 PNG of valid size cannot fail");
    out
}

/// Exposure fields of the EXIF IFD shared by the JPEG and DNG fixtures.
fn exposure_ifd(exif: &FixtureExif) -> IfdBuilder {
    let (et_num, et_den) = seconds_to_rational(exif.exposure_time);
    let mut ifd = IfdBuilder::new();
    ifd.rational(tag::EXPOSURE_TIME, et_num, et_den)
        .rational(tag::F_NUMBER, tenths(exif.f_number), 10)
        .short(
            tag::PHOTOGRAPHIC_SENSITIVITY,
            u16::try_from(exif.iso).unwrap_or(u16::MAX),
        )
        .set(tag::EXIF_VERSION, Value::Undefined(b"0232".to_vec()))
        .ascii(tag::DATE_TIME_ORIGINAL, &exif.date_time_original)
        .ascii(tag::DATE_TIME_DIGITIZED, &exif.date_time_original)
        .rational(tag::FOCAL_LENGTH, tenths(exif.focal_length_mm), 10)
        .short(
            tag::FOCAL_LENGTH_35MM,
            u16::try_from(exif.focal_length_35mm).unwrap_or(u16::MAX),
        );
    ifd
}

/// The EXIF TIFF block, without the thumbnail if that doesn't fit in one APP1 segment, and
/// `None` if even that doesn't (only absurdly long strings do that).
fn jpeg_exif_block(
    width: u32,
    height: u32,
    seed: u32,
    exif: &FixtureExif,
    options: &JpegFixtureOptions,
) -> Option<Vec<u8>> {
    let order = if options.big_endian {
        ByteOrder::Big
    } else {
        ByteOrder::Little
    };
    let mut exif_ifd = exposure_ifd(exif);
    exif_ifd.short(tag::COLOR_SPACE, 1);
    if options.long_pixel_dimensions {
        exif_ifd
            .long(tag::PIXEL_X_DIMENSION, width)
            .long(tag::PIXEL_Y_DIMENSION, height);
    } else {
        // Sizes are clamped to the JPEG limit, so they always fit a SHORT.
        exif_ifd
            .short(tag::PIXEL_X_DIMENSION, width as u16)
            .short(tag::PIXEL_Y_DIMENSION, height as u16);
    }
    if let Some((num, den)) = options.exposure_bias {
        exif_ifd.set(tag::EXPOSURE_BIAS, Value::SRationals(vec![(num, den)]));
    }
    if let Some(offset) = &options.offset_time_original {
        exif_ifd.ascii(tag::OFFSET_TIME_ORIGINAL, offset);
    }
    if let Some(lens) = &options.lens_model {
        exif_ifd.ascii(tag::LENS_MODEL, lens);
    }

    let mut ifd0 = IfdBuilder::new();
    ifd0.ascii(tag::MAKE, &exif.make)
        .ascii(tag::MODEL, &exif.model)
        .short(tag::ORIENTATION, exif.orientation)
        .rational(tag::X_RESOLUTION, 72, 1)
        .rational(tag::Y_RESOLUTION, 72, 1)
        .short(tag::RESOLUTION_UNIT, 2)
        .ascii(tag::DATE_TIME, &exif.date_time_original)
        .set(tag::EXIF_IFD, Value::Ifds(vec![exif_ifd]));
    let without_thumbnail = build(order, &ifd0);

    if exif.with_thumbnail {
        let (tw, th) = raster::fit_within_box(width, height, 160, 120);
        let thumb = encode_fixture(&pattern(tw, th, seed), tw, th, 85, ChromaSampling::Half);
        let mut ifd1 = IfdBuilder::new();
        ifd1.short(tag::COMPRESSION, 6)
            .rational(tag::X_RESOLUTION, 72, 1)
            .rational(tag::Y_RESOLUTION, 72, 1)
            .short(tag::RESOLUTION_UNIT, 2)
            .long(
                tag::JPEG_INTERCHANGE_FORMAT_LENGTH,
                u32::try_from(thumb.len()).unwrap_or(u32::MAX),
            )
            .set(tag::JPEG_INTERCHANGE_FORMAT, Value::Data(thumb));
        ifd0.set_next(ifd1);
        let with_thumbnail = build(order, &ifd0);
        // An APP1 segment holds at most 64 KiB; a camera would drop the thumbnail too.
        if with_thumbnail.len() <= super::jpeg_meta::MAX_EXIF_TIFF_LEN {
            return Some(with_thumbnail);
        }
    }
    (without_thumbnail.len() <= super::jpeg_meta::MAX_EXIF_TIFF_LEN).then_some(without_thumbnail)
}

fn xmp_packet(orientation: u16, width: u32, height: u32) -> Vec<u8> {
    let mut payload = b"http://ns.adobe.com/xap/1.0/\0".to_vec();
    payload.extend_from_slice(
        format!(
            "<?xpacket begin=\"\u{feff}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\
             <x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\
             <rdf:Description rdf:about=\"\" xmlns:tiff=\"http://ns.adobe.com/tiff/1.0/\" \
             tiff:Orientation=\"{orientation}\" tiff:ImageWidth=\"{width}\" tiff:ImageLength=\"{height}\"/>\
             </rdf:RDF></x:xmpmeta><?xpacket end=\"w\"?>"
        )
        .as_bytes(),
    );
    payload
}

fn mpf_index() -> Vec<u8> {
    let mut index = IfdBuilder::new();
    index
        .set(0xB000, Value::Undefined(b"0100".to_vec()))
        .long(0xB001, 1);
    let mut payload = b"MPF\0".to_vec();
    payload.extend_from_slice(&build(ByteOrder::Big, &index));
    payload
}

/// Builds SOI + `segments` + the rest of `encoded` after its SOI and JFIF APP0, so the first
/// segment sits straight after SOI as in camera files.
fn splice_segments(encoded: &[u8], segments: &[(u8, Vec<u8>)]) -> Vec<u8> {
    let mut rest = &encoded[2..];
    if rest.len() >= 4 && rest[0] == 0xFF && rest[1] == 0xE0 {
        let len = usize::from(u16::from_be_bytes([rest[2], rest[3]]));
        rest = &rest[(2 + len).min(rest.len())..];
    }
    let mut out =
        Vec::with_capacity(encoded.len() + segments.iter().map(|s| s.1.len() + 4).sum::<usize>());
    out.extend_from_slice(&[0xFF, 0xD8]);
    for (marker, payload) in segments {
        out.extend_from_slice(&[0xFF, *marker]);
        let len = u16::try_from(payload.len() + 2).expect("fixture segments stay below 64 KiB");
        out.extend_from_slice(&len.to_be_bytes());
        out.extend_from_slice(payload);
    }
    out.extend_from_slice(rest);
    out
}

fn encode_fixture(
    pixels: &[u8],
    width: u32,
    height: u32,
    quality: u8,
    sampling: ChromaSampling,
) -> Vec<u8> {
    let img = RgbImage::from_raw(width, height, pixels.to_vec())
        .expect("pattern buffer matches its size");
    raster::encode_jpeg_with(&DynamicImage::ImageRgb8(img), quality, sampling, None, None)
        .expect("encoding a fixture within the JPEG size limit cannot fail")
}

/// IFD0 thumbnail for a DNG: the preview scaled to fit `DNG_THUMB_EDGE`, as 8-bit RGB. A
/// preview that doesn't decode gets a neutral grey thumbnail of the right shape.
fn dng_thumbnail(
    preview_jpeg: &[u8],
    preview_width: u32,
    preview_height: u32,
) -> (Vec<u8>, u32, u32) {
    let decoded = raster::decode(preview_jpeg, raster::SourceKind::Jpeg)
        .ok()
        .map(raster::flatten);
    if let Some(img) = decoded {
        let (w, h) = raster::fit_within(img.width(), img.height(), DNG_THUMB_EDGE);
        if let Ok(small) = raster::resize(&img, w, h) {
            return (small.to_rgb8().into_raw(), w, h);
        }
    }
    let (w, h) = raster::fit_within(preview_width.max(1), preview_height.max(1), DNG_THUMB_EDGE);
    (vec![128; (w * h * 3) as usize], w, h)
}

fn fake_cfa(order: ByteOrder) -> Vec<u8> {
    let mut data = Vec::with_capacity((DNG_RAW_EDGE * DNG_RAW_EDGE * 2) as usize);
    for y in 0..DNG_RAW_EDGE {
        for x in 0..DNG_RAW_EDGE {
            let v = u16::try_from(1024 + (x + y) * 256 + (x % 2) * 512).unwrap_or(u16::MAX);
            data.extend_from_slice(&order.u16_to(v));
        }
    }
    data
}

fn tenths(v: f32) -> u32 {
    if v.is_finite() && v > 0.0 {
        (f64::from(v) * 10.0).round().min(f64::from(u32::MAX)) as u32
    } else {
        0
    }
}

/// Exposure time as the rational a camera would store: 1/N below a second when N is whole,
/// otherwise ten-thousandths reduced.
fn seconds_to_rational(seconds: f64) -> (u32, u32) {
    if !(seconds.is_finite() && seconds > 0.0) {
        return (0, 1);
    }
    if seconds < 1.0 {
        let inverse = 1.0 / seconds;
        let whole = inverse.round();
        if (inverse - whole).abs() < 1e-6 * inverse && whole <= f64::from(u32::MAX) {
            return (1, whole as u32);
        }
    }
    let num = (seconds * 10_000.0).round().min(f64::from(u32::MAX)) as u32;
    let divisor = gcd(num, 10_000).max(1);
    (num / divisor, 10_000 / divisor)
}

fn gcd(mut a: u32, mut b: u32) -> u32 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

/// SplitMix64: tiny, deterministic and good enough to scatter shapes.
struct Rng(u64);

impl Rng {
    fn new(seed: u32) -> Rng {
        Rng(u64::from(seed) ^ 0x5EED_6AB0_0000_0000)
    }

    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform in `0.0..1.0`.
    fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }

    fn range(&mut self, lo: f64, hi: f64) -> f64 {
        lo + (hi - lo) * self.unit()
    }

    /// A colour with every channel in 64..=191, so nothing in the pattern (grain included) is
    /// mistaken for a pure corner marker.
    fn muted(&mut self) -> [u8; 3] {
        let mut c = [0u8; 3];
        for v in &mut c {
            *v = 64 + (self.next() % 128) as u8;
        }
        c
    }
}

/// The fixture picture as packed 8-bit RGB.
fn pattern(width: u32, height: u32, seed: u32) -> Vec<u8> {
    let (w, h) = (width as usize, height as usize);
    let mut rng = Rng::new(seed);
    let mut px = vec![0u8; w * h * 3];

    // Diagonal gradient through a 256-entry lookup table.
    let (from, to) = (rng.muted(), rng.muted());
    let lut: Vec<[u8; 3]> = (0..256u32)
        .map(|t| {
            std::array::from_fn(|c| {
                ((u32::from(from[c]) * (255 - t) + u32::from(to[c]) * t + 127) / 255) as u8
            })
        })
        .collect();
    let column_t: Vec<usize> = (0..w).map(|x| x * 255 / (w - 1).max(1)).collect();
    for (y, row) in px.chunks_exact_mut(w * 3).enumerate() {
        let row_t = y * 255 / (h - 1).max(1);
        for (p, ct) in row.as_chunks_mut::<3>().0.iter_mut().zip(&column_t) {
            *p = lut[(ct + row_t) / 2];
        }
    }

    // Discs and rectangles in the middle of the frame, sized relative to the short side so
    // they keep their shape at any aspect ratio.
    let short = w.min(h) as f64;
    let shapes = 4 + (rng.next() % 3) as usize;
    for i in 0..shapes {
        let colour = rng.muted();
        let (cx, cy) = (
            rng.range(0.2, 0.8) * w as f64,
            rng.range(0.2, 0.8) * h as f64,
        );
        let size = rng.range(0.06, 0.16) * short;
        if i % 3 == 2 {
            let (hw, hh) = (size * rng.range(0.8, 1.6), size * rng.range(0.5, 1.0));
            fill_rect(&mut px, w, h, cx - hw, cy - hh, cx + hw, cy + hh, colour);
        } else {
            fill_disc(&mut px, w, h, cx, cy, size, colour);
        }
    }

    // Luminance grain from a 64x64 tile; amplitude +/-8 survives typical JPEG quality.
    let tile: Vec<i16> = (0..64 * 64).map(|_| (rng.next() % 17) as i16 - 8).collect();
    for (y, row) in px.chunks_exact_mut(w * 3).enumerate() {
        let tile_row = &tile[(y % 64) * 64..(y % 64) * 64 + 64];
        for (x, p) in row.as_chunks_mut::<3>().0.iter_mut().enumerate() {
            let n = tile_row[x % 64];
            for v in p {
                *v = (i16::from(*v) + n).clamp(0, 255) as u8;
            }
        }
    }

    // Corner markers last, pure.
    let (bw, bh) = ((w / 8).max(1), (h / 8).max(1));
    fill_block(&mut px, w, 0, 0, bw, bh, [255, 0, 0]);
    fill_block(&mut px, w, w - bw, 0, bw, bh, [0, 255, 0]);
    fill_block(&mut px, w, 0, h - bh, bw, bh, [0, 0, 255]);
    px
}

fn fill_block(
    px: &mut [u8],
    w: usize,
    x0: usize,
    y0: usize,
    bw: usize,
    bh: usize,
    colour: [u8; 3],
) {
    for y in y0..y0 + bh {
        let row = &mut px[(y * w + x0) * 3..(y * w + x0 + bw) * 3];
        row.as_chunks_mut::<3>().0.fill(colour);
    }
}

#[allow(clippy::too_many_arguments)]
fn fill_rect(
    px: &mut [u8],
    w: usize,
    h: usize,
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
    colour: [u8; 3],
) {
    let clamp = |v: f64, max: usize| (v.max(0.0) as usize).min(max);
    let (x0, x1, y0, y1) = (clamp(x0, w), clamp(x1, w), clamp(y0, h), clamp(y1, h));
    if x1 > x0 && y1 > y0 {
        fill_block(px, w, x0, y0, x1 - x0, y1 - y0, colour);
    }
}

fn fill_disc(px: &mut [u8], w: usize, h: usize, cx: f64, cy: f64, r: f64, colour: [u8; 3]) {
    let y_start = (cy - r).max(0.0) as usize;
    let y_end = ((cy + r).ceil().max(0.0) as usize).min(h);
    for y in y_start..y_end {
        let dy = y as f64 + 0.5 - cy;
        let half = (r * r - dy * dy).max(0.0).sqrt();
        let x0 = ((cx - half).max(0.0) as usize).min(w);
        let x1 = ((cx + half).ceil().max(0.0) as usize).min(w);
        if x1 > x0 {
            fill_block(px, w, x0, y, x1 - x0, 1, colour);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exposure_times_become_camera_style_rationals() {
        assert_eq!(seconds_to_rational(1.0 / 250.0), (1, 250));
        assert_eq!(seconds_to_rational(1.0 / 8000.0), (1, 8000));
        assert_eq!(seconds_to_rational(0.5), (1, 2));
        assert_eq!(seconds_to_rational(0.3), (3, 10));
        assert_eq!(seconds_to_rational(2.5), (5, 2));
        assert_eq!(seconds_to_rational(30.0), (30, 1));
        assert_eq!(seconds_to_rational(0.0), (0, 1));
        assert_eq!(seconds_to_rational(f64::NAN), (0, 1));
    }

    #[test]
    fn pattern_has_pure_corner_markers_and_depends_on_the_seed() {
        let (w, h) = (80usize, 48usize);
        let px = pattern(w as u32, h as u32, 7);
        let at = |x: usize, y: usize| {
            [
                px[(y * w + x) * 3],
                px[(y * w + x) * 3 + 1],
                px[(y * w + x) * 3 + 2],
            ]
        };
        assert_eq!(at(0, 0), [255, 0, 0]);
        assert_eq!(at(9, 5), [255, 0, 0]);
        assert_eq!(at(w - 1, 0), [0, 255, 0]);
        assert_eq!(at(0, h - 1), [0, 0, 255]);
        assert_ne!(at(w - 1, h - 1), [0, 0, 255]);
        assert_eq!(pattern(80, 48, 7), px);
        assert_ne!(pattern(80, 48, 8), px);
        assert_eq!(pattern(1, 1, 0).len(), 3);
    }
}
