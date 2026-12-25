//! Reading EXIF for the info panel and for orientation.

use super::jpeg_meta;
use super::raw::{self, ExifBlock};
use super::tiff::{tag, ByteOrder, Entry, Ifd, Tiff};
use crate::model::ExifSummary;

/// EXIF summary from a JPEG (APP1 Exif), a TIFF/DNG or any other RAW file. Works on a *prefix*
/// of the file (the media pipeline only reads the first ~128 KiB): tags whose data lies beyond
/// the buffer are skipped. `None` when there is no readable EXIF.
///
/// Width and height are the stored pixel size (before orientation): a JPEG's frame size when
/// the prefix reaches it, else PixelXDimension/PixelYDimension; for TIFF/DNG the EXIF
/// dimensions, else the full-resolution image (DNG DefaultCropSize when present). A RAW file
/// that only gives the size of a preview inside it has none. EXIF tags are looked up in the EXIF
/// IFD first and then IFD0, where some DNG writers put them.
pub fn exif_summary(bytes: &[u8]) -> Option<ExifSummary> {
    let r = Reader::new(bytes)?;
    let jpeg = jpeg_meta::is_jpeg(bytes);
    let exif_size = r.own_size();
    let size = if jpeg {
        jpeg_meta::frame_info(bytes)
            .map(|f| (f.width, f.height))
            .filter(|(w, h)| *w > 0 && *h > 0)
            .or(exif_size)
    } else {
        exif_size.or_else(|| {
            r.blocks
                .iter()
                .filter(|b| !b.of_preview)
                .find_map(|b| main_image_size(&b.tiff))
        })
    };

    let summary = ExifSummary {
        make: r.ifd0_ascii(tag::MAKE),
        model: r.ifd0_ascii(tag::MODEL),
        lens: r.ascii(tag::LENS_MODEL),
        focal_length_mm: r.positive(tag::FOCAL_LENGTH).map(|v| v as f32),
        focal_length_35mm: r.uint(tag::FOCAL_LENGTH_35MM).filter(|v| *v > 0),
        f_number: r.positive(tag::F_NUMBER).map(|v| v as f32),
        exposure_time: r
            .entry(tag::EXPOSURE_TIME)
            .and_then(|(tiff, e)| tiff.rational(&e, 0))
            .and_then(|(n, d)| format_exposure(n, d)),
        iso: iso(&r),
        exposure_bias: r
            .entry(tag::EXPOSURE_BIAS)
            .and_then(|(tiff, e)| tiff.real(&e))
            .map(|v| v as f32),
        captured_at: captured_at(&r),
        width: size.map(|s| s.0),
        height: size.map(|s| s.1),
        orientation: r.orientation(),
    };
    (summary != ExifSummary::default()).then_some(summary)
}

/// EXIF orientation (1..=8) of a JPEG, TIFF/DNG or other RAW file, or the start of one; `None`
/// when absent or invalid.
pub fn orientation_of(bytes: &[u8]) -> Option<u16> {
    Reader::new(bytes)?.orientation()
}

pub(crate) fn valid_orientation(v: u32) -> Option<u16> {
    u16::try_from(v).ok().filter(|v| (1..=8).contains(v))
}

/// One TIFF block with the two IFDs that hold EXIF.
struct Block<'a> {
    tiff: Tiff<'a>,
    ifd0: Ifd,
    exif: Option<Ifd>,
    of_preview: bool,
}

/// Looks tags up in the EXIF IFD, then IFD0, of each place a file keeps EXIF.
pub(crate) struct Reader<'a> {
    blocks: Vec<Block<'a>>,
}

impl<'a> Reader<'a> {
    /// `None` when nothing in `bytes` can hold EXIF.
    pub(crate) fn new(bytes: &'a [u8]) -> Option<Reader<'a>> {
        let blocks: Vec<Block> = raw::exif_blocks(bytes)
            .into_iter()
            .filter_map(|ExifBlock { tiff, of_preview }| {
                let ifd0 = tiff.ifd(tiff.ifd0_offset())?;
                let exif = tiff.child(&ifd0, tag::EXIF_IFD);
                Some(Block {
                    tiff,
                    ifd0,
                    exif,
                    of_preview,
                })
            })
            .collect();
        (!blocks.is_empty()).then_some(Reader { blocks })
    }

    /// The entry and the block its value is in.
    pub(crate) fn entry(&self, tag: u16) -> Option<(&Tiff<'a>, Entry)> {
        self.blocks.iter().find_map(|b| {
            b.exif
                .as_ref()
                .and_then(|i| i.find(tag))
                .or_else(|| b.ifd0.find(tag))
                .map(|e| (&b.tiff, e))
        })
    }

    /// The same for a tag that belongs in IFD0.
    pub(crate) fn ifd0_entry(&self, tag: u16) -> Option<(&Tiff<'a>, Entry)> {
        self.blocks
            .iter()
            .find_map(|b| b.ifd0.find(tag).map(|e| (&b.tiff, e)))
    }

    /// The byte order the file itself uses.
    pub(crate) fn order(&self) -> ByteOrder {
        self.blocks
            .first()
            .map_or(ByteOrder::Little, |b| b.tiff.order())
    }

    fn orientation(&self) -> Option<u16> {
        self.blocks.iter().find_map(|b| {
            b.tiff
                .first_uint(&b.ifd0, tag::ORIENTATION)
                .and_then(valid_orientation)
        })
    }

    /// PixelXDimension and PixelYDimension, unless they are a preview's.
    fn own_size(&self) -> Option<(u32, u32)> {
        self.blocks
            .iter()
            .filter(|b| !b.of_preview)
            .find_map(|b| {
                let uint = |t: u16| {
                    b.exif
                        .as_ref()
                        .and_then(|i| i.find(t))
                        .or_else(|| b.ifd0.find(t))
                        .and_then(|e| b.tiff.uint(&e, 0))
                };
                uint(tag::PIXEL_X_DIMENSION).zip(uint(tag::PIXEL_Y_DIMENSION))
            })
            .filter(|(w, h)| *w > 0 && *h > 0)
    }

    fn uint(&self, tag: u16) -> Option<u32> {
        self.entry(tag).and_then(|(tiff, e)| tiff.uint(&e, 0))
    }

    fn ascii(&self, tag: u16) -> Option<String> {
        self.entry(tag).and_then(|(tiff, e)| tiff.ascii(&e))
    }

    fn ifd0_ascii(&self, tag: u16) -> Option<String> {
        self.ifd0_entry(tag).and_then(|(tiff, e)| tiff.ascii(&e))
    }

    fn positive(&self, tag: u16) -> Option<f64> {
        self.entry(tag)
            .and_then(|(tiff, e)| tiff.real(&e))
            .filter(|v| *v > 0.0)
    }
}

/// ISO from PhotographicSensitivity, which saturates at 65535; the exact value then lives in
/// one of the sensitivity tags that EXIF 2.3 added.
fn iso(r: &Reader) -> Option<u32> {
    let base = r.uint(tag::PHOTOGRAPHIC_SENSITIVITY).filter(|v| *v > 0);
    if base.is_some_and(|v| v < 65535) {
        return base;
    }
    [
        tag::RECOMMENDED_EXPOSURE_INDEX,
        tag::ISO_SPEED,
        tag::STANDARD_OUTPUT_SENSITIVITY,
    ]
    .into_iter()
    .find_map(|t| r.uint(t).filter(|v| *v > 0))
    .or(base)
}

/// Capture time in the model's format, from DateTimeOriginal (falling back to
/// DateTimeDigitized, then IFD0 DateTime), with OffsetTimeOriginal (or OffsetTime) appended
/// when valid.
fn captured_at(r: &Reader) -> Option<String> {
    let (stamp, offset_tag) = [
        (tag::DATE_TIME_ORIGINAL, tag::OFFSET_TIME_ORIGINAL),
        (tag::DATE_TIME_DIGITIZED, tag::OFFSET_TIME_DIGITIZED),
    ]
    .into_iter()
    .find_map(|(t, o)| r.ascii(t).and_then(|s| format_datetime(&s)).map(|s| (s, o)))
    .or_else(|| {
        r.ifd0_ascii(tag::DATE_TIME)
            .and_then(|s| format_datetime(&s))
            .map(|s| (s, tag::OFFSET_TIME))
    })?;
    let offset = r
        .ascii(offset_tag)
        .or_else(|| r.ascii(tag::OFFSET_TIME))
        .and_then(|s| format_offset(&s));
    Some(match offset {
        Some(offset) => format!("{stamp}{offset}"),
        None => stamp,
    })
}

/// "YYYY:MM:DD HH:MM:SS" (EXIF; '-' date separators and a 'T' are tolerated) to
/// "YYYY-MM-DDTHH:MM:SS". Blank, zeroed or out-of-range stamps give `None`.
pub(crate) fn format_datetime(raw: &str) -> Option<String> {
    let b = raw.trim().as_bytes();
    if b.len() < 19 {
        return None;
    }
    let num = |range: std::ops::Range<usize>| -> Option<u32> {
        let s = std::str::from_utf8(&b[range]).ok()?;
        s.bytes()
            .all(|c| c.is_ascii_digit())
            .then(|| s.parse().ok())?
    };
    let seps_ok = matches!(b[4], b':' | b'-')
        && b[7] == b[4]
        && matches!(b[10], b' ' | b'T')
        && b[13] == b':'
        && b[16] == b':';
    if !seps_ok {
        return None;
    }
    let (year, month, day) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let (hour, minute, second) = (num(11..13)?, num(14..16)?, num(17..19)?);
    let valid = year > 0
        && (1..=12).contains(&month)
        && (1..=31).contains(&day)
        && hour < 24
        && minute < 60
        && second <= 60;
    valid.then(|| format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}"))
}

/// EXIF offset "+10:00" / "-05:30"; anything else (including "   :  ") gives `None`.
fn format_offset(raw: &str) -> Option<String> {
    let b = raw.trim().as_bytes();
    if b.len() != 6 || !matches!(b[0], b'+' | b'-') || b[3] != b':' {
        return None;
    }
    let digits = [b[1], b[2], b[4], b[5]];
    if !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let hours = u32::from(b[1] - b'0') * 10 + u32::from(b[2] - b'0');
    let minutes = u32::from(b[4] - b'0') * 10 + u32::from(b[5] - b'0');
    (hours <= 14 && minutes < 60).then(|| raw.trim().to_string())
}

/// Shutter speed as photographers write it: "1/250" below 0.3 s, then seconds with at most
/// one decimal and a double prime, e.g. "0.5\"", "2.5\"", "30\"".
pub(crate) fn format_exposure(num: u32, den: u32) -> Option<String> {
    if num == 0 || den == 0 {
        return None;
    }
    let seconds = f64::from(num) / f64::from(den);
    if seconds < 0.3 {
        let n = (1.0 / seconds).round();
        return Some(format!("1/{n:.0}"));
    }
    let tenths = (seconds * 10.0).round();
    Some(if tenths % 10.0 == 0.0 {
        format!("{:.0}\"", tenths / 10.0)
    } else {
        format!("{:.1}\"", tenths / 10.0)
    })
}

/// Size of the largest full-resolution image (NewSubFileType 0) of a TIFF/DNG, preferring
/// the DNG DefaultCropSize, which leaves out the sensor's masked border.
fn main_image_size(tiff: &Tiff) -> Option<(u32, u32)> {
    tiff.image_ifds()
        .iter()
        .filter(|ifd| tiff.first_uint(ifd, tag::NEW_SUBFILE_TYPE).unwrap_or(0) == 0)
        .filter_map(|ifd| {
            let crop = ifd.find(tag::DEFAULT_CROP_SIZE).and_then(|e| {
                let w = tiff.uint(&e, 0).or_else(|| {
                    tiff.rational(&e, 0)
                        .and_then(|(n, d)| (d != 0).then(|| n / d))
                })?;
                let h = tiff.uint(&e, 1).or_else(|| {
                    tiff.rational(&e, 1)
                        .and_then(|(n, d)| (d != 0).then(|| n / d))
                })?;
                Some((w, h))
            });
            crop.or_else(|| {
                Some((
                    tiff.first_uint(ifd, tag::IMAGE_WIDTH)?,
                    tiff.first_uint(ifd, tag::IMAGE_LENGTH)?,
                ))
            })
        })
        .filter(|(w, h)| *w > 0 && *h > 0)
        .max_by_key(|(w, h)| u64::from(*w) * u64::from(*h))
}

#[cfg(test)]
mod tests {
    use super::super::tiff::ByteOrder;
    use super::super::tiff_writer::{build, IfdBuilder, Value};
    use super::*;

    #[test]
    fn saturated_iso_falls_back_to_the_exact_sensitivity() {
        let mut exif = IfdBuilder::new();
        exif.short(tag::PHOTOGRAPHIC_SENSITIVITY, 65535)
            .long(tag::RECOMMENDED_EXPOSURE_INDEX, 102_400);
        let mut ifd0 = IfdBuilder::new();
        ifd0.ascii(tag::MAKE, "Maker")
            .set(tag::EXIF_IFD, Value::Ifds(vec![exif]));
        let s = exif_summary(&build(ByteOrder::Big, &ifd0)).unwrap();
        assert_eq!(s.iso, Some(102_400));
    }

    #[test]
    fn dng_size_comes_from_the_raw_image_and_its_crop() {
        let mut raw = IfdBuilder::new();
        raw.long(tag::NEW_SUBFILE_TYPE, 0)
            .long(tag::IMAGE_WIDTH, 6304)
            .long(tag::IMAGE_LENGTH, 4192)
            .set(tag::DEFAULT_CROP_SIZE, Value::Shorts(vec![6240, 4160]));
        let mut ifd0 = IfdBuilder::new();
        ifd0.long(tag::NEW_SUBFILE_TYPE, 1)
            .long(tag::IMAGE_WIDTH, 256)
            .long(tag::IMAGE_LENGTH, 171)
            .ascii(tag::MODEL, "Test Camera")
            .set(tag::SUB_IFDS, Value::Ifds(vec![raw.clone()]));
        let s = exif_summary(&build(ByteOrder::Little, &ifd0)).unwrap();
        assert_eq!((s.width, s.height), (Some(6240), Some(4160)));

        raw.set(
            tag::DEFAULT_CROP_SIZE,
            Value::Rationals(vec![(62400, 10), (41600, 10)]),
        );
        ifd0.set(tag::SUB_IFDS, Value::Ifds(vec![raw]));
        let s = exif_summary(&build(ByteOrder::Little, &ifd0)).unwrap();
        assert_eq!((s.width, s.height), (Some(6240), Some(4160)));
    }

    #[test]
    fn tags_are_also_found_in_ifd0() {
        let mut ifd0 = IfdBuilder::new();
        ifd0.ascii(tag::LENS_MODEL, "Test Lens")
            .ascii(tag::DATE_TIME, "2026:01:02 03:04:05");
        let s = exif_summary(&build(ByteOrder::Little, &ifd0)).unwrap();
        assert_eq!(s.lens.as_deref(), Some("Test Lens"));
        assert_eq!(s.captured_at.as_deref(), Some("2026-01-02T03:04:05"));
        let empty = build(ByteOrder::Little, &IfdBuilder::new());
        assert_eq!(exif_summary(&empty), None);
    }

    #[test]
    fn formats_exposure_times_like_a_camera() {
        assert_eq!(format_exposure(1, 250).as_deref(), Some("1/250"));
        assert_eq!(format_exposure(10, 2500).as_deref(), Some("1/250"));
        assert_eq!(format_exposure(1, 8000).as_deref(), Some("1/8000"));
        assert_eq!(format_exposure(1, 4).as_deref(), Some("1/4"));
        assert_eq!(format_exposure(3, 10).as_deref(), Some("0.3\""));
        assert_eq!(format_exposure(1, 2).as_deref(), Some("0.5\""));
        assert_eq!(format_exposure(1, 1).as_deref(), Some("1\""));
        assert_eq!(format_exposure(13, 10).as_deref(), Some("1.3\""));
        assert_eq!(format_exposure(5, 2).as_deref(), Some("2.5\""));
        assert_eq!(format_exposure(30, 1).as_deref(), Some("30\""));
        assert_eq!(format_exposure(0, 1), None);
        assert_eq!(format_exposure(1, 0), None);
    }

    #[test]
    fn formats_and_validates_datetimes() {
        assert_eq!(
            format_datetime("2026:11:01 09:30:00").as_deref(),
            Some("2026-11-01T09:30:00")
        );
        assert_eq!(
            format_datetime("2026-11-01T09:30:00").as_deref(),
            Some("2026-11-01T09:30:00")
        );
        assert_eq!(
            format_datetime("2026:11:01 09:30:00.123").as_deref(),
            Some("2026-11-01T09:30:00")
        );
        assert_eq!(format_datetime("0000:00:00 00:00:00"), None);
        assert_eq!(format_datetime("    :  :     :  :  "), None);
        assert_eq!(format_datetime("2026:13:01 09:30:00"), None);
        assert_eq!(format_datetime("2026:11:01"), None);
        assert_eq!(format_datetime("2026:11-01 09:30:00"), None);
    }

    #[test]
    fn validates_offsets() {
        assert_eq!(format_offset("+10:00").as_deref(), Some("+10:00"));
        assert_eq!(format_offset("-05:30").as_deref(), Some("-05:30"));
        assert_eq!(format_offset("   :  "), None);
        assert_eq!(format_offset("+1000"), None);
        assert_eq!(format_offset("+99:00"), None);
    }
}
