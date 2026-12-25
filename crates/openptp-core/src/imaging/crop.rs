//! Crop / rotate / flip at full resolution and re-encode as JPEG.

use image::{DynamicImage, GenericImageView};

use super::exif_summary::{exif_summary, orientation_of, Reader};
use super::jpeg_meta;
use super::raster::{self, PixelRect, SourceKind, Transform};
use super::raw::{locate_previews, raw_preview};
use super::tiff::{field, tag, Entry, Tiff};
use super::tiff_writer::{self, IfdBuilder, Value};
use crate::error::{CoreError, CoreResult};
use crate::model::{FileFormat, NormRect};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CropParams {
    /// In the displayed frame: after EXIF orientation, rotation, flip.
    pub rect: NormRect,
    /// Clockwise quarter turns 0..=3 (values >3 are taken modulo 4).
    pub rotate_quarter_turns: u8,
    pub flip_horizontal: bool,
    /// JPEG quality 1..=100 (clamped).
    pub quality: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CroppedImage {
    pub jpeg: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

/// Decode `source`, apply its EXIF orientation, then rotation, then flip, then crop to
/// `params.rect` (clamped to the image, at least 1x1 px), and encode a baseline JPEG.
///
/// - `FileFormat::Jpeg`: metadata is carried over. EXIF is copied with Orientation set to 1,
///   PixelXDimension/PixelYDimension updated and the IFD1 thumbnail dropped (it would show
///   the uncropped picture); an ICC profile (APP2 ICC_PROFILE) is copied verbatim. XMP and
///   MPF segments are dropped.
/// - `FileFormat::Dng` and `FileFormat::Raw`: crops the largest embedded preview (see
///   `raw::raw_preview`), using the RAW file's orientation, and keeps the preview's ICC
///   profile, so the crop has the colours the viewer showed. EXIF is rebuilt minimally if
///   practical (Make, Model, DateTimeOriginal), otherwise omitted.
/// - `FileFormat::Png`: decoded and cropped; its ICC profile (iCCP) is kept, nothing else.
/// - Anything else: `Err(Unsupported)`.
///
/// A picture too big to decode (more than 2 GiB of pixels, about 715 MP of RGB) is
/// `Err(Unsupported)` saying so, rather than reported as a damaged file.
///
/// Rect edges are rounded to the nearest pixel of the displayed frame. The work is done as
/// one crop of the stored pixels followed by a single combined rotation/mirror of the
/// cropped area, which gives exactly the pixels of transforming first and cropping after.
/// Every other segment (comments, IPTC, maker-specific APPn) is dropped too, since it may
/// hold a preview of the uncropped picture. EXIF that can't be patched safely is left out
/// rather than copied unpatched. Quality 90 and up keeps full-resolution colour (4:4:4).
pub fn crop_image(
    source: &[u8],
    format: FileFormat,
    params: &CropParams,
) -> CoreResult<CroppedImage> {
    let r = params.rect;
    if ![r.x, r.y, r.width, r.height].iter().all(|v| v.is_finite()) {
        return Err(CoreError::invalid_input("The crop area isn't valid.")
            .with_detail(format!("non-finite crop rectangle {r:?}")));
    }
    let user = Transform::new(params.rotate_quarter_turns, params.flip_horizontal);
    let (img, transform, exif, icc) = match format {
        FileFormat::Jpeg => {
            if raster::sniff(source) != Some(SourceKind::Jpeg) {
                return Err(CoreError::image("This file isn't a readable JPEG.")
                    .with_detail("missing JPEG signature"));
            }
            let orientation = orientation_of(source).unwrap_or(1);
            let exif =
                jpeg_meta::exif_tiff(source).filter(|t| t.len() <= jpeg_meta::MAX_EXIF_TIFF_LEN);
            let (img, icc) = raster::decode_with_icc(source, SourceKind::Jpeg)?;
            (
                img,
                Transform::from_exif(orientation).then(user),
                exif.map(ExifSource::Jpeg),
                icc,
            )
        }
        FileFormat::Dng | FileFormat::Raw => {
            let preview = raw_preview(source).ok_or_else(|| {
                CoreError::unsupported("This RAW file has no embedded preview to crop.")
                    .with_detail("no decodable JPEG preview found")
            })?;
            let (img, icc) = raster::decode_with_icc(&preview.jpeg, SourceKind::Jpeg)?;
            (
                img,
                Transform::from_exif(preview.orientation).then(user),
                Some(ExifSource::Raw(source)),
                icc,
            )
        }
        FileFormat::Png => {
            if raster::sniff(source) != Some(SourceKind::Png) {
                return Err(CoreError::image("This file isn't a readable PNG.")
                    .with_detail("missing PNG signature"));
            }
            let (img, icc) = raster::decode_with_icc(source, SourceKind::Png)?;
            (img, user, None, icc)
        }
        other => {
            return Err(
                CoreError::unsupported("Cropping isn't available for this file type.")
                    .with_detail(format!("format {other:?}")),
            );
        }
    };

    let cropped = crop_pixels(img, transform, &r);
    let (width, height) = cropped.dimensions();
    let exif_out = match exif {
        Some(ExifSource::Jpeg(block)) => {
            let patched = jpeg_meta::exif_for_output(block, width, height);
            if patched.is_none() {
                tracing::warn!("dropping EXIF from the crop: it couldn't be patched safely");
            }
            patched
        }
        Some(ExifSource::Raw(file)) => raw_exif(file, width, height),
        None => None,
    };
    let jpeg = raster::encode_jpeg(
        &cropped,
        params.quality,
        exif_out.as_deref(),
        icc.as_deref(),
    )?;
    Ok(CroppedImage {
        jpeg,
        width,
        height,
    })
}

enum ExifSource<'a> {
    /// The TIFF block of the JPEG's APP1 Exif segment.
    Jpeg(&'a [u8]),
    /// The whole RAW file.
    Raw(&'a [u8]),
}

/// Size (width, height) of the picture [`crop_image`] cuts from, as displayed (after EXIF
/// orientation), from the start of the file (`head`, such as the media pipeline's first
/// 128 or 256 KiB):
/// - JPEG: the frame size, or EXIF PixelXDimension/PixelYDimension when the frame header
///   lies beyond `head`, turned by the EXIF orientation.
/// - RAW, DNG included: the size of the largest embedded preview, turned by the file's
///   orientation. This can be smaller than the RAW image.
/// - PNG: the IHDR size.
///
/// `None` when `head` doesn't tell, including a RAW preview whose size isn't in it.
pub fn crop_source_size(head: &[u8], format: FileFormat) -> Option<(u32, u32)> {
    let (width, height, orientation) = match format {
        FileFormat::Jpeg => {
            if raster::sniff(head) != Some(SourceKind::Jpeg) {
                return None;
            }
            let frame = jpeg_meta::frame_info(head).map(|f| (f.width, f.height));
            let (width, height) = frame
                .filter(|(w, h)| *w > 0 && *h > 0)
                .or_else(|| exif_summary(head).and_then(|e| e.width.zip(e.height)))?;
            (width, height, orientation_of(head).unwrap_or(1))
        }
        FileFormat::Dng | FileFormat::Raw => {
            let (previews, orientation) = locate_previews(head);
            // Largest first; an untagged one could be the largest, so then the size is unknown.
            if previews.iter().any(|p| p.width == 0 || p.height == 0) {
                return None;
            }
            let largest = previews.first()?;
            let own = || orientation_of(head.get(usize::try_from(largest.offset).ok()?..)?);
            (
                largest.width,
                largest.height,
                orientation.or_else(own).unwrap_or(1),
            )
        }
        FileFormat::Png => {
            if raster::sniff(head) != Some(SourceKind::Png) || head.get(12..16)? != b"IHDR" {
                return None;
            }
            let be = |at: usize| -> Option<u32> {
                Some(u32::from_be_bytes(head.get(at..at + 4)?.try_into().ok()?))
            };
            (be(16)?, be(20)?, 1)
        }
        _ => return None,
    };
    if width == 0 || height == 0 {
        return None;
    }
    Some(Transform::from_exif(orientation).output_size(width, height))
}

/// Applies `transform` and crops to `rect` (in the transformed frame) by cropping the stored
/// pixels first, so only the kept area is converted and rotated. The full picture is freed
/// as soon as the kept area is copied out, so at most two full-size buffers exist at once.
fn crop_pixels(img: DynamicImage, transform: Transform, rect: &NormRect) -> DynamicImage {
    let (sw, sh) = img.dimensions();
    let (dw, dh) = transform.output_size(sw, sh);
    let wanted = pixel_rect(rect, dw, dh);
    let src = transform.rect_to_source(wanted, dw, dh);
    let cropped = if (src.width(), src.height()) == (sw, sh) {
        img
    } else {
        let kept = img.crop_imm(src.x0, src.y0, src.width(), src.height());
        drop(img);
        kept
    };
    transform.apply(raster::flatten(cropped))
}

/// Pixel rectangle of a normalised rectangle in a `width` x `height` frame: each edge rounded
/// to the nearest pixel boundary and clamped to the frame, at least one pixel each way.
/// Negative sizes are read as extending the other way from the origin.
pub(crate) fn pixel_rect(rect: &NormRect, width: u32, height: u32) -> PixelRect {
    let (x0, x1) = span(rect.x, rect.width, width);
    let (y0, y1) = span(rect.y, rect.height, height);
    PixelRect { x0, y0, x1, y1 }
}

fn span(start: f64, len: f64, size: u32) -> (u32, u32) {
    let size = size.max(1);
    let edge = |v: f64| (v.clamp(0.0, 1.0) * f64::from(size)).round() as u32;
    let (a, b) = (edge(start), edge(start + len));
    let (mut lo, mut hi) = (a.min(b), a.max(b));
    if hi <= lo {
        lo = lo.min(size - 1);
        hi = lo + 1;
    }
    (lo, hi)
}

/// Minimal EXIF for a crop of a RAW file's preview: Make, Model and DateTime from IFD0 plus the
/// capture fields of the EXIF IFD (exposure, aperture, ISO, capture time, focal length,
/// lens), copied value for value; Orientation 1 and the new pixel size. `None` when the file
/// has none of Make, Model or DateTimeOriginal, or the block wouldn't fit an APP1 segment.
fn raw_exif(file: &[u8], width: u32, height: u32) -> Option<Vec<u8>> {
    let source = Reader::new(file)?;
    let mut out0 = IfdBuilder::new();
    for t in [tag::MAKE, tag::MODEL, tag::DATE_TIME] {
        if let Some(v) = source
            .ifd0_entry(t)
            .and_then(|(tiff, e)| copy_value(tiff, &e))
        {
            out0.set(t, v);
        }
    }
    out0.short(tag::ORIENTATION, 1);

    let mut out_exif = IfdBuilder::new();
    let capture_tags = [
        tag::EXPOSURE_TIME,
        tag::F_NUMBER,
        tag::PHOTOGRAPHIC_SENSITIVITY,
        tag::DATE_TIME_ORIGINAL,
        tag::OFFSET_TIME_ORIGINAL,
        tag::EXPOSURE_BIAS,
        tag::FOCAL_LENGTH,
        tag::FOCAL_LENGTH_35MM,
        tag::LENS_MAKE,
        tag::LENS_MODEL,
    ];
    for t in capture_tags {
        if let Some(v) = source.entry(t).and_then(|(tiff, e)| copy_value(tiff, &e)) {
            out_exif.set(t, v);
        }
    }
    if !(out0.has(tag::MAKE) || out0.has(tag::MODEL) || out_exif.has(tag::DATE_TIME_ORIGINAL)) {
        return None;
    }
    out_exif
        .set(tag::EXIF_VERSION, Value::Undefined(b"0232".to_vec()))
        .long(tag::PIXEL_X_DIMENSION, width)
        .long(tag::PIXEL_Y_DIMENSION, height);
    out0.set(tag::EXIF_IFD, Value::Ifds(vec![out_exif]));
    let block = tiff_writer::build(source.order(), &out0);
    (block.len() <= jpeg_meta::MAX_EXIF_TIFF_LEN).then_some(block)
}

/// Value of an entry as a writer value of the same type. Long values are refused: the
/// copied tags are short, and anything bigger is damage.
fn copy_value(tiff: &Tiff, e: &Entry) -> Option<Value> {
    const MAX_COUNT: u32 = 256;
    if e.count == 0 || e.count > MAX_COUNT {
        return None;
    }
    let bytes = tiff.value_bytes(e)?;
    let order = tiff.order();
    let u16_at = |i: usize| order.u16_from([bytes[i * 2], bytes[i * 2 + 1]]);
    let u32_at = |i: usize| {
        order.u32_from([
            bytes[i * 4],
            bytes[i * 4 + 1],
            bytes[i * 4 + 2],
            bytes[i * 4 + 3],
        ])
    };
    let n = e.count as usize;
    Some(match e.typ {
        field::ASCII => Value::Ascii(tiff.ascii(e)?),
        field::BYTE => Value::Bytes(bytes.to_vec()),
        field::UNDEFINED => Value::Undefined(bytes.to_vec()),
        field::SHORT => Value::Shorts((0..n).map(u16_at).collect()),
        field::LONG => Value::Longs((0..n).map(u32_at).collect()),
        field::RATIONAL => {
            Value::Rationals((0..n).map(|i| (u32_at(i * 2), u32_at(i * 2 + 1))).collect())
        }
        field::SRATIONAL => Value::SRationals(
            (0..n)
                .map(|i| (u32_at(i * 2).cast_signed(), u32_at(i * 2 + 1).cast_signed()))
                .collect(),
        ),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgb, RgbImage};

    fn labelled(width: u32, height: u32) -> DynamicImage {
        DynamicImage::ImageRgb8(RgbImage::from_fn(width, height, |x, y| {
            Rgb([x as u8, y as u8, (x * 31 + y * 17) as u8])
        }))
    }

    /// The literal reading of the contract: orientation, then rotation, then flip, each as a
    /// separate image operation, then a crop.
    fn naive(
        img: &DynamicImage,
        orientation: u16,
        turns: u8,
        flip: bool,
        rect: &NormRect,
    ) -> DynamicImage {
        let mut out = img.clone();
        out.apply_orientation(image::metadata::Orientation::from_exif(orientation as u8).unwrap());
        for _ in 0..turns % 4 {
            out = out.rotate90();
        }
        if flip {
            out = out.fliph();
        }
        let r = pixel_rect(rect, out.width(), out.height());
        out.crop_imm(r.x0, r.y0, r.width(), r.height())
    }

    #[test]
    fn single_pass_crop_matches_the_literal_pipeline_exactly() {
        let img = labelled(9, 6);
        let rects = [
            NormRect::FULL,
            NormRect {
                x: 0.0,
                y: 0.0,
                width: 0.5,
                height: 1.0,
            },
            NormRect {
                x: 0.25,
                y: 0.1,
                width: 0.5,
                height: 0.3,
            },
            NormRect {
                x: 0.7,
                y: 0.6,
                width: 0.3,
                height: 0.4,
            },
            NormRect {
                x: 0.9,
                y: 0.9,
                width: 0.0,
                height: 0.0,
            },
        ];
        for orientation in 1..=8u16 {
            for turns in 0..4u8 {
                for flip in [false, true] {
                    for rect in &rects {
                        let t = Transform::from_exif(orientation).then(Transform::new(turns, flip));
                        let got = crop_pixels(img.clone(), t, rect);
                        let expected = naive(&img, orientation, turns, flip, rect);
                        assert_eq!(
                            got, expected,
                            "orientation {orientation}, turns {turns}, flip {flip}, {rect:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn pixel_rects_are_rounded_clamped_and_never_empty() {
        let r = pixel_rect(
            &NormRect {
                x: 0.25,
                y: 0.5,
                width: 0.5,
                height: 0.25,
            },
            1001,
            400,
        );
        assert_eq!((r.x0, r.x1, r.y0, r.y1), (250, 751, 200, 300));
        let r = pixel_rect(
            &NormRect {
                x: -0.5,
                y: 0.5,
                width: 3.0,
                height: 2.0,
            },
            100,
            100,
        );
        assert_eq!((r.x0, r.x1, r.y0, r.y1), (0, 100, 50, 100));
        let r = pixel_rect(
            &NormRect {
                x: 1.0,
                y: 1.0,
                width: 0.0,
                height: 0.0,
            },
            100,
            50,
        );
        assert_eq!((r.x0, r.x1, r.y0, r.y1), (99, 100, 49, 50));
        let r = pixel_rect(
            &NormRect {
                x: 0.5,
                y: 0.5,
                width: -0.25,
                height: -0.5,
            },
            100,
            100,
        );
        assert_eq!((r.x0, r.x1, r.y0, r.y1), (25, 50, 0, 50));
        let r = pixel_rect(&NormRect::FULL, 1, 1);
        assert_eq!((r.x0, r.x1, r.y0, r.y1), (0, 1, 0, 1));
    }
}
