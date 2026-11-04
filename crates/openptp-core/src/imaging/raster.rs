//! Pixel work shared by thumbnails, previews and crops: decoding, flattening to 8-bit RGB or
//! grey, the eight rotations/reflections, resizing and JPEG encoding.
//!
//! Heavy loops are delegated to `image`, `fast_image_resize` and `jpeg-encoder` so they run
//! at full speed even in debug builds of the app, where dependencies are optimised.

use std::io::Cursor;

use fast_image_resize::images::{Image, ImageRef};
use fast_image_resize::{FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer};
use image::{
    DynamicImage, GenericImageView, ImageDecoder, ImageError, ImageFormat, ImageReader, Limits,
    Rgb, RgbImage,
};
use jpeg_encoder::{ColorType, Encoder, SamplingFactor};

use super::jpeg_meta;
use crate::error::{CoreError, CoreResult};

/// The largest width or height a baseline JPEG can describe.
pub(crate) const MAX_JPEG_DIMENSION: u32 = 65_535;

/// Most memory a decoded picture may take: 2 GiB, an RGB picture of about 715 MP. The image
/// crate's default of 512 MiB stops at about 179 MP, below the 200 MP of some phone modes and
/// the 400 MP of in-camera high-resolution shots.
pub(crate) const MAX_DECODED_BYTES: u64 = 2 * 1024 * 1024 * 1024;

const TOO_LARGE: &str = "This picture is too large for OpenPTP to preview or crop. Copy it to the computer to open it in another app.";
const UNREADABLE: &str =
    "Couldn't read this picture. The file may be damaged or in an unsupported format.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SourceKind {
    Jpeg,
    Png,
}

/// Identifies a JPEG or PNG by its signature.
pub(crate) fn sniff(bytes: &[u8]) -> Option<SourceKind> {
    if jpeg_meta::is_jpeg(bytes) {
        Some(SourceKind::Jpeg)
    } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some(SourceKind::Png)
    } else {
        None
    }
}

pub(crate) fn decode(bytes: &[u8], kind: SourceKind) -> CoreResult<DynamicImage> {
    decode_with_icc(bytes, kind).map(|(img, _)| img)
}

/// Decode a JPEG or PNG within [`decode_limits`], with its ICC profile: a JPEG's APP2
/// ICC_PROFILE segments or a PNG's iCCP chunk. A picture too big for the limits is an
/// `Unsupported` error that says so, not a damaged file.
pub(crate) fn decode_with_icc(
    bytes: &[u8],
    kind: SourceKind,
) -> CoreResult<(DynamicImage, Option<Vec<u8>>)> {
    let format = match kind {
        SourceKind::Jpeg => ImageFormat::Jpeg,
        SourceKind::Png => ImageFormat::Png,
    };
    let failed = |err: ImageError| decode_error(format, &err);
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    reader.limits(decode_limits());
    let mut decoder = reader.into_decoder().map_err(failed)?;
    let icc = match kind {
        SourceKind::Jpeg => jpeg_meta::icc_profile(bytes),
        SourceKind::Png => decoder.icc_profile().ok().flatten(),
    };
    // What `ImageReader::decode` does: the picture itself counts against the allowance.
    let mut allowance = decode_limits();
    allowance.reserve(decoder.total_bytes()).map_err(failed)?;
    decoder.set_limits(allowance).map_err(failed)?;
    let img = DynamicImage::from_decoder(decoder).map_err(failed)?;
    Ok((img, icc))
}

/// The most a decode may take: JPEG's own size limit each way, [`MAX_DECODED_BYTES`] in all.
pub(crate) fn decode_limits() -> Limits {
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_JPEG_DIMENSION);
    limits.max_image_height = Some(MAX_JPEG_DIMENSION);
    limits.max_alloc = Some(MAX_DECODED_BYTES);
    limits
}

fn decode_error(format: ImageFormat, err: &ImageError) -> CoreError {
    let detail = format!("decoding {format:?}: {err}");
    match err {
        ImageError::Limits(_) => CoreError::unsupported(TOO_LARGE).with_detail(detail),
        _ => CoreError::image(UNREADABLE).with_detail(detail),
    }
}

/// 8-bit RGB, or 8-bit grey for greyscale sources, ready to encode as JPEG. Transparent
/// pixels are composited onto white, as image editors do when exporting to JPEG.
pub(crate) fn flatten(img: DynamicImage) -> DynamicImage {
    match img {
        DynamicImage::ImageRgb8(_) | DynamicImage::ImageLuma8(_) => img,
        DynamicImage::ImageLuma16(_) => DynamicImage::ImageLuma8(img.to_luma8()),
        DynamicImage::ImageLumaA8(_) | DynamicImage::ImageLumaA16(_) => {
            let la = img.to_luma_alpha8();
            let (w, h) = la.dimensions();
            let mut out = image::GrayImage::new(w, h);
            for (dst, src) in out.pixels_mut().zip(la.pixels()) {
                dst.0[0] = over_white(src.0[0], src.0[1]);
            }
            DynamicImage::ImageLuma8(out)
        }
        other if other.color().has_alpha() => {
            let rgba = other.to_rgba8();
            let (w, h) = rgba.dimensions();
            let mut out = RgbImage::new(w, h);
            for (dst, src) in out.pixels_mut().zip(rgba.pixels()) {
                let [r, g, b, a] = src.0;
                *dst = Rgb([over_white(r, a), over_white(g, a), over_white(b, a)]);
            }
            DynamicImage::ImageRgb8(out)
        }
        other => DynamicImage::ImageRgb8(other.to_rgb8()),
    }
}

fn over_white(value: u8, alpha: u8) -> u8 {
    let (v, a) = (u32::from(value), u32::from(alpha));
    ((v * a + 255 * (255 - a) + 127) / 255) as u8
}

/// One of the eight rotations/reflections of a rectangle: rotate `quarter_turns` clockwise,
/// then mirror left-right when `flip` is set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Transform {
    pub quarter_turns: u8,
    pub flip: bool,
}

impl Transform {
    pub(crate) const IDENTITY: Transform = Transform {
        quarter_turns: 0,
        flip: false,
    };

    pub(crate) fn new(quarter_turns: u8, flip: bool) -> Transform {
        Transform {
            quarter_turns: quarter_turns % 4,
            flip,
        }
    }

    /// What a viewer does to the stored pixels to display a picture with this EXIF
    /// orientation. Values outside 1..=8 mean no change, as viewers treat them.
    pub(crate) fn from_exif(orientation: u16) -> Transform {
        match orientation {
            2 => Transform::new(0, true),
            3 => Transform::new(2, false),
            4 => Transform::new(2, true),
            5 => Transform::new(1, true),
            6 => Transform::new(1, false),
            7 => Transform::new(3, true),
            8 => Transform::new(3, false),
            _ => Transform::IDENTITY,
        }
    }

    /// `self` followed by `next`. A mirror reverses the direction of any later rotation, so
    /// it is pushed past it: R(b) . F . R(a) = F . R(a - b).
    pub(crate) fn then(self, next: Transform) -> Transform {
        let turns = if self.flip {
            self.quarter_turns + 4 - next.quarter_turns
        } else {
            self.quarter_turns + next.quarter_turns
        };
        Transform::new(turns, self.flip ^ next.flip)
    }

    pub(crate) fn swaps_axes(self) -> bool {
        self.quarter_turns % 2 == 1
    }

    /// Size of the result of applying `self` to a `width` x `height` picture.
    pub(crate) fn output_size(self, width: u32, height: u32) -> (u32, u32) {
        if self.swaps_axes() {
            (height, width)
        } else {
            (width, height)
        }
    }

    /// Applies the transform through `image`'s orientation support, which does half turns and
    /// mirrors in place.
    pub(crate) fn apply(self, mut img: DynamicImage) -> DynamicImage {
        use image::metadata::Orientation;
        let orientation = match (self.quarter_turns % 4, self.flip) {
            (0, false) => return img,
            (1, false) => Orientation::Rotate90,
            (2, false) => Orientation::Rotate180,
            (3, false) => Orientation::Rotate270,
            (0, true) => Orientation::FlipHorizontal,
            (1, true) => Orientation::Rotate90FlipH,
            (2, true) => Orientation::FlipVertical,
            _ => Orientation::Rotate270FlipH,
        };
        img.apply_orientation(orientation);
        img
    }

    /// Maps a rectangle of the transformed picture (`out_width` x `out_height`) back to the
    /// same pixels in the source picture. Exact integer arithmetic, so cropping the source
    /// and then transforming gives exactly the pixels of transforming and then cropping.
    pub(crate) fn rect_to_source(
        self,
        rect: PixelRect,
        out_width: u32,
        out_height: u32,
    ) -> PixelRect {
        let mut r = rect;
        let (mut w, mut h) = (out_width, out_height);
        if self.flip {
            r = PixelRect {
                x0: w - r.x1,
                x1: w - r.x0,
                ..r
            };
        }
        // Undo each clockwise quarter turn with an anticlockwise one: a pixel (x, y) of a
        // w-wide frame came from (y, w - 1 - x) of the frame before the turn.
        for _ in 0..self.quarter_turns % 4 {
            r = PixelRect {
                x0: r.y0,
                y0: w - r.x1,
                x1: r.y1,
                y1: w - r.x0,
            };
            (w, h) = (h, w);
        }
        r
    }
}

/// A half-open pixel rectangle: columns `x0..x1`, rows `y0..y1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PixelRect {
    pub x0: u32,
    pub y0: u32,
    pub x1: u32,
    pub y1: u32,
}

impl PixelRect {
    pub(crate) fn width(&self) -> u32 {
        self.x1 - self.x0
    }

    pub(crate) fn height(&self) -> u32 {
        self.y1 - self.y0
    }
}

/// Size that fits `width` x `height` within `max_edge` on the long side, keeping the aspect
/// ratio; never larger than the input, never zero.
pub(crate) fn fit_within(width: u32, height: u32, max_edge: u32) -> (u32, u32) {
    let long = width.max(height);
    let max_edge = max_edge.max(1);
    if long <= max_edge {
        return (width.max(1), height.max(1));
    }
    let scale = |v: u32| -> u32 {
        let scaled = (u64::from(v) * u64::from(max_edge) + u64::from(long) / 2) / u64::from(long);
        u32::try_from(scaled).unwrap_or(max_edge).clamp(1, max_edge)
    };
    (scale(width), scale(height))
}

/// Downscales a flattened (RGB8 or L8) image to `width` x `height` with a Lanczos3 filter.
pub(crate) fn resize(img: &DynamicImage, width: u32, height: u32) -> CoreResult<DynamicImage> {
    if img.dimensions() == (width, height) {
        return Ok(img.clone());
    }
    let pixel_type = match img {
        DynamicImage::ImageRgb8(_) => PixelType::U8x3,
        DynamicImage::ImageLuma8(_) => PixelType::U8,
        _ => {
            return Err(CoreError::internal("Couldn't resize the picture.")
                .with_detail("resize expects RGB8 or L8"))
        }
    };
    let resize_error = |e: &dyn std::fmt::Display| {
        CoreError::image("Couldn't resize the picture.").with_detail(e.to_string())
    };
    let src = ImageRef::new(img.width(), img.height(), img.as_bytes(), pixel_type)
        .map_err(|e| resize_error(&e))?;
    let mut dst = Image::new(width, height, pixel_type);
    let options = ResizeOptions::new().resize_alg(ResizeAlg::Convolution(FilterType::Lanczos3));
    Resizer::new()
        .resize(&src, &mut dst, &options)
        .map_err(|e| resize_error(&e))?;
    let buffer = dst.into_vec();
    let out = match pixel_type {
        PixelType::U8 => {
            image::GrayImage::from_raw(width, height, buffer).map(DynamicImage::ImageLuma8)
        }
        _ => RgbImage::from_raw(width, height, buffer).map(DynamicImage::ImageRgb8),
    };
    out.ok_or_else(|| {
        CoreError::internal("Couldn't resize the picture.")
            .with_detail("resized buffer has the wrong size")
    })
}

/// Size that fits `width` x `height` inside a `max_width` x `max_height` box, keeping the
/// aspect ratio; never larger than the input, never zero.
pub(crate) fn fit_within_box(
    width: u32,
    height: u32,
    max_width: u32,
    max_height: u32,
) -> (u32, u32) {
    let (width, height) = (width.max(1), height.max(1));
    let (max_width, max_height) = (max_width.max(1), max_height.max(1));
    if width <= max_width && height <= max_height {
        return (width, height);
    }
    // Scale by the tighter of the two limits, compared exactly in integers.
    if u64::from(width) * u64::from(max_height) >= u64::from(height) * u64::from(max_width) {
        let h =
            (u64::from(height) * u64::from(max_width) + u64::from(width) / 2) / u64::from(width);
        (
            max_width,
            u32::try_from(h).unwrap_or(max_height).clamp(1, max_height),
        )
    } else {
        let w =
            (u64::from(width) * u64::from(max_height) + u64::from(height) / 2) / u64::from(height);
        (
            u32::try_from(w).unwrap_or(max_width).clamp(1, max_width),
            max_height,
        )
    }
}

/// Chroma resolution of an encoded JPEG.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ChromaSampling {
    /// 4:4:4, colour at full resolution.
    Full,
    /// 4:2:0, colour halved both ways (box filtered).
    Half,
}

/// Encodes a flattened (RGB8 or L8) image as a baseline JPEG. Quality is clamped to 1..=100;
/// chroma is kept at full resolution (4:4:4) from quality 90 up and halved (4:2:0) below.
/// `exif_tiff` is a TIFF block for an APP1 Exif segment and `icc` an ICC profile, split over
/// APP2 segments as needed.
pub(crate) fn encode_jpeg(
    img: &DynamicImage,
    quality: u8,
    exif_tiff: Option<&[u8]>,
    icc: Option<&[u8]>,
) -> CoreResult<Vec<u8>> {
    let sampling = if quality >= 90 {
        ChromaSampling::Full
    } else {
        ChromaSampling::Half
    };
    encode_jpeg_with(img, quality, sampling, exif_tiff, icc)
}

/// `encode_jpeg` with an explicit chroma sampling.
pub(crate) fn encode_jpeg_with(
    img: &DynamicImage,
    quality: u8,
    sampling: ChromaSampling,
    exif_tiff: Option<&[u8]>,
    icc: Option<&[u8]>,
) -> CoreResult<Vec<u8>> {
    let (width, height) = img.dimensions();
    let (Ok(w), Ok(h)) = (u16::try_from(width), u16::try_from(height)) else {
        return Err(
            CoreError::image("This picture is too large to save as a JPEG.").with_detail(format!(
                "{width}x{height} exceeds the JPEG limit of {MAX_JPEG_DIMENSION} px"
            )),
        );
    };
    let color = match img {
        DynamicImage::ImageRgb8(_) => ColorType::Rgb,
        DynamicImage::ImageLuma8(_) => ColorType::Luma,
        _ => {
            return Err(CoreError::internal("Couldn't save the picture as a JPEG.")
                .with_detail("encode expects RGB8 or L8"))
        }
    };
    let quality = quality.clamp(1, 100);
    let encode_error = |e: jpeg_encoder::EncodingError| {
        CoreError::image("Couldn't save the picture as a JPEG.").with_detail(e.to_string())
    };

    let mut out = Vec::with_capacity(img.as_bytes().len() / 6 + 1024);
    let mut encoder = Encoder::new(&mut out, quality);
    match sampling {
        ChromaSampling::Full => encoder.set_sampling_factor(SamplingFactor::R_4_4_4),
        ChromaSampling::Half => {
            encoder.set_sampling_factor(SamplingFactor::R_4_2_0);
            encoder.set_chroma_subsampling_method(jpeg_encoder::ChromaSubsamplingMethod::Average);
        }
    }
    if let Some(exif) = exif_tiff {
        encoder.add_exif_metadata(exif).map_err(encode_error)?;
    }
    if let Some(icc) = icc {
        encoder.add_icc_profile(icc).map_err(encode_error)?;
    }
    encoder
        .encode(img.as_bytes(), w, h, color)
        .map_err(encode_error)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labelled(width: u32, height: u32) -> DynamicImage {
        // Every pixel gets a unique colour so any misplaced pixel shows.
        let img = RgbImage::from_fn(width, height, |x, y| {
            Rgb([x as u8, y as u8, (x * 7 + y * 13) as u8])
        });
        DynamicImage::ImageRgb8(img)
    }

    fn naive(img: &DynamicImage, steps: &[Transform]) -> DynamicImage {
        steps.iter().fold(img.clone(), |acc, t| t.apply(acc))
    }

    #[test]
    fn exif_transforms_match_the_image_crate() {
        let img = labelled(5, 3);
        for o in 1..=8u16 {
            let mut expected = img.clone();
            expected.apply_orientation(image::metadata::Orientation::from_exif(o as u8).unwrap());
            assert_eq!(
                Transform::from_exif(o).apply(img.clone()),
                expected,
                "orientation {o}"
            );
        }
    }

    #[test]
    fn composition_matches_applying_in_sequence() {
        let img = labelled(4, 3);
        for a in 0..8u8 {
            for b in 0..8u8 {
                let ta = Transform::new(a % 4, a >= 4);
                let tb = Transform::new(b % 4, b >= 4);
                assert_eq!(
                    ta.then(tb).apply(img.clone()),
                    naive(&img, &[ta, tb]),
                    "{ta:?} then {tb:?}"
                );
            }
        }
    }

    #[test]
    fn rect_mapping_matches_transform_then_crop() {
        let img = labelled(7, 4);
        let rects = [
            (0, 0, 1, 1),
            (1, 2, 3, 4),
            (0, 0, 4, 2),
            (2, 1, 4, 7),
            (3, 0, 4, 1),
        ];
        for code in 0..8u8 {
            let t = Transform::new(code % 4, code >= 4);
            let full = t.apply(img.clone());
            let (ow, oh) = full.dimensions();
            assert_eq!((ow, oh), t.output_size(7, 4));
            for &(x0, y0, x1, y1) in &rects {
                let (x1, y1) = (x1.min(ow), y1.min(oh));
                if x0 >= x1 || y0 >= y1 {
                    continue;
                }
                let rect = PixelRect { x0, y0, x1, y1 };
                let expected = full.crop_imm(x0, y0, rect.width(), rect.height());
                let src = t.rect_to_source(rect, ow, oh);
                let got = t.apply(img.crop_imm(src.x0, src.y0, src.width(), src.height()));
                assert_eq!(got, expected, "{t:?} {rect:?}");
            }
        }
    }

    #[test]
    fn fit_within_never_upscales_and_keeps_aspect() {
        assert_eq!(fit_within(6000, 4000, 3200), (3200, 2133));
        assert_eq!(fit_within(4000, 6000, 320), (213, 320));
        assert_eq!(fit_within(100, 50, 320), (100, 50));
        assert_eq!(fit_within(10_000, 1, 100), (100, 1));
        assert_eq!(fit_within(5, 5, 0), (1, 1));
        assert_eq!(fit_within_box(3000, 2000, 160, 120), (160, 107));
        assert_eq!(fit_within_box(2000, 3000, 160, 120), (80, 120));
        assert_eq!(fit_within_box(160, 120, 160, 120), (160, 120));
        assert_eq!(fit_within_box(40, 30, 160, 120), (40, 30));
        assert_eq!(fit_within_box(0, 0, 160, 120), (1, 1));
    }

    #[test]
    fn flatten_composites_alpha_onto_white() {
        let rgba = image::RgbaImage::from_fn(2, 1, |x, _| {
            if x == 0 {
                image::Rgba([0, 0, 0, 0])
            } else {
                image::Rgba([10, 20, 30, 255])
            }
        });
        let flat = flatten(DynamicImage::ImageRgba8(rgba)).to_rgb8();
        assert_eq!(flat.get_pixel(0, 0).0, [255, 255, 255]);
        assert_eq!(flat.get_pixel(1, 0).0, [10, 20, 30]);
        let grey = flatten(DynamicImage::ImageLumaA8(
            image::GrayAlphaImage::from_pixel(1, 1, image::LumaA([0, 128])),
        ));
        assert!(matches!(grey, DynamicImage::ImageLuma8(_)));
        assert_eq!(grey.to_luma8().get_pixel(0, 0).0, [127]);
    }

    #[test]
    fn encodes_rgb_and_grey_with_the_documented_sampling() {
        let img = labelled(40, 24);
        for (quality, luma_sampling) in [(95u8, 0x11u8), (80, 0x22)] {
            let jpeg = encode_jpeg(&img, quality, None, None).unwrap();
            let decoded = image::load_from_memory(&jpeg).unwrap();
            assert_eq!(decoded.dimensions(), (40, 24));
            let sof = jpeg_meta::segments(&jpeg)
                .find(|s| s.marker == 0xC0)
                .unwrap();
            assert_eq!(sof.payload[7], luma_sampling, "quality {quality}");
        }
        let grey = DynamicImage::ImageLuma8(image::GrayImage::from_pixel(9, 9, image::Luma([77])));
        let jpeg = encode_jpeg(&grey, 0, None, None).unwrap();
        assert!(matches!(
            image::load_from_memory(&jpeg).unwrap(),
            DynamicImage::ImageLuma8(_)
        ));
    }

    #[test]
    fn decodes_the_largest_photos_and_calls_anything_bigger_too_large() {
        // A 200 MP phone picture and a 400 MP in-camera high-resolution shot, as 8-bit RGB.
        for (width, height) in [(16_320u64, 12_240u64), (24_000, 16_000)] {
            assert!(
                decode_limits().reserve(width * height * 3).is_ok(),
                "{width}x{height}"
            );
            // The image crate's own default stops short of them.
            assert!(Limits::default().reserve(width * height * 3).is_err());
        }
        assert!(decode_limits().reserve(40_000 * 30_000 * 3).is_err());

        let limit = ImageError::Limits(image::error::LimitError::from_kind(
            image::error::LimitErrorKind::InsufficientMemory,
        ));
        let err = decode_error(ImageFormat::Jpeg, &limit);
        assert_eq!(err.kind, crate::error::ErrorKind::Unsupported);
        assert_eq!(err.message, TOO_LARGE);
        let damaged = image::load_from_memory_with_format(b"\xFF\xD8\xFF", ImageFormat::Jpeg)
            .expect_err("three bytes aren't a picture");
        let err = decode_error(ImageFormat::Jpeg, &damaged);
        assert_eq!(err.kind, crate::error::ErrorKind::Image);
        assert_eq!(err.message, UNREADABLE);
    }

    #[test]
    fn refuses_pictures_beyond_the_jpeg_limit() {
        let img = DynamicImage::ImageLuma8(image::GrayImage::new(MAX_JPEG_DIMENSION + 1, 1));
        let err = encode_jpeg(&img, 90, None, None).unwrap_err();
        assert_eq!(err.kind, crate::error::ErrorKind::Image);
    }

    #[test]
    fn resizes_rgb_and_grey() {
        let img = labelled(64, 32);
        let small = resize(&img, 16, 8).unwrap();
        assert_eq!(small.dimensions(), (16, 8));
        assert!(matches!(small, DynamicImage::ImageRgb8(_)));
        let grey =
            DynamicImage::ImageLuma8(image::GrayImage::from_pixel(64, 32, image::Luma([200])));
        let small = resize(&grey, 8, 4).unwrap();
        assert!(small.to_luma8().pixels().all(|p| p.0[0].abs_diff(200) <= 1));
    }
}
