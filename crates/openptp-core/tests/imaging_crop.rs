//! `crop_image`: geometry for every orientation/rotation/flip, rect mapping, and metadata
//! carried over (or deliberately not).

mod imaging_support;

use exif::{In, Tag};
use image::{DynamicImage, RgbImage};
use imaging_support::*;
use openptp_core::error::ErrorKind;
use openptp_core::imaging::fixtures::{
    synthetic_dng, synthetic_jpeg, synthetic_jpeg_with, synthetic_png, FixtureExif,
    JpegFixtureOptions,
};
use openptp_core::imaging::{
    crop_image, crop_source_size, embedded_thumbnail, exif_summary, raw_preview, render_jpeg,
    CropParams,
};
use openptp_core::model::{FileFormat, NormRect};

fn params(rect: NormRect, turns: u8, flip: bool, quality: u8) -> CropParams {
    CropParams {
        rect,
        rotate_quarter_turns: turns,
        flip_horizontal: flip,
        quality,
    }
}

fn full(turns: u8, flip: bool) -> CropParams {
    params(NormRect::FULL, turns, flip, 92)
}

/// The contract read literally: decode, EXIF orientation, clockwise turns, mirror, then crop
/// with each edge rounded to the nearest pixel of the displayed frame.
fn reference(source: &[u8], orientation: u16, turns: u8, flip: bool, rect: &NormRect) -> RgbImage {
    let mut img = image::load_from_memory(source).unwrap();
    img.apply_orientation(image::metadata::Orientation::from_exif(orientation as u8).unwrap());
    for _ in 0..turns % 4 {
        img = img.rotate90();
    }
    if flip {
        img = img.fliph();
    }
    let (w, h) = (f64::from(img.width()), f64::from(img.height()));
    let edge = |v: f64, size: f64| (v.clamp(0.0, 1.0) * size).round() as u32;
    let (x0, x1) = (edge(rect.x, w), edge(rect.x + rect.width, w));
    let (y0, y1) = (edge(rect.y, h), edge(rect.y + rect.height, h));
    img.crop_imm(x0, y0, x1 - x0, y1 - y0).to_rgb8()
}

#[test]
fn every_orientation_rotation_and_flip_lands_the_markers_where_expected() {
    for orientation in 1..=8u16 {
        let source = synthetic_jpeg(
            256,
            160,
            orientation.into(),
            &FixtureExif {
                orientation,
                ..FixtureExif::default()
            },
        );
        for turns in 0..4u8 {
            for flip in [false, true] {
                let out = crop_image(&source, FileFormat::Jpeg, &full(turns, flip)).unwrap();
                let img = decode_rgb(&out.jpeg);
                let expected_size = if swaps_axes(orientation, turns) {
                    (160, 256)
                } else {
                    (256, 160)
                };
                let case = format!("orientation {orientation}, {turns} turns, flip {flip}");
                assert_eq!(img.dimensions(), expected_size, "{case}");
                assert_eq!((out.width, out.height), expected_size, "{case}");
                assert_eq!(
                    markers(&img),
                    expected_markers(orientation, turns, flip),
                    "{case}"
                );
            }
        }
    }
}

#[test]
fn rotation_values_above_three_wrap_around() {
    let source = synthetic_jpeg(256, 160, 1, &FixtureExif::default());
    let a = crop_image(&source, FileFormat::Jpeg, &full(5, false)).unwrap();
    let b = crop_image(&source, FileFormat::Jpeg, &full(1, false)).unwrap();
    assert_eq!(a, b);
}

#[test]
fn crop_rects_are_in_the_displayed_frame_pixel_for_pixel() {
    // Lossless source and maximum quality, so any misplaced pixel shows up against the
    // fixture's grain.
    let png = synthetic_png(240, 150, 11);
    let rects = [
        NormRect {
            x: 0.0,
            y: 0.0,
            width: 0.5,
            height: 1.0,
        },
        NormRect {
            x: 0.1,
            y: 0.2,
            width: 0.6,
            height: 0.3,
        },
        NormRect {
            x: 0.55,
            y: 0.05,
            width: 0.4,
            height: 0.9,
        },
        NormRect {
            x: 0.25,
            y: 0.5,
            width: 0.25,
            height: 0.5,
        },
    ];
    for turns in 0..4u8 {
        for flip in [false, true] {
            for rect in &rects {
                let out =
                    crop_image(&png, FileFormat::Png, &params(*rect, turns, flip, 100)).unwrap();
                let got = decode_rgb(&out.jpeg);
                let expected = reference(&png, 1, turns, flip, rect);
                let case = format!("{turns} turns, flip {flip}, {rect:?}");
                assert_eq!(got.dimensions(), expected.dimensions(), "{case}");
                let diff = mean_abs_diff(&got, &expected);
                assert!(diff < 1.5, "{case}: mean difference {diff}");
            }
        }
    }
}

#[test]
fn rect_check_is_sensitive_to_a_one_pixel_shift() {
    // After one quarter turn the displayed frame is 150 px wide; these edges fall on whole
    // pixels before and after the shift.
    let png = synthetic_png(240, 150, 11);
    let rect = NormRect {
        x: 0.2,
        y: 0.2,
        width: 0.5,
        height: 0.5,
    };
    let out = decode_rgb(
        &crop_image(&png, FileFormat::Png, &params(rect, 1, false, 100))
            .unwrap()
            .jpeg,
    );
    let shifted = NormRect {
        x: rect.x + 1.0 / 150.0,
        ..rect
    };
    let diff = mean_abs_diff(&out, &reference(&png, 1, 1, false, &shifted));
    assert!(
        diff > 3.0,
        "a one-pixel shift must be detectable, got {diff}"
    );
}

#[test]
fn jpeg_crops_follow_exif_orientation_pixel_for_pixel() {
    for orientation in [3u16, 5, 6, 8] {
        let source = synthetic_jpeg(
            300,
            200,
            12,
            &FixtureExif {
                orientation,
                ..FixtureExif::default()
            },
        );
        let rect = NormRect {
            x: 0.2,
            y: 0.1,
            width: 0.5,
            height: 0.7,
        };
        for (turns, flip) in [(0u8, false), (1, true), (3, false)] {
            let out =
                crop_image(&source, FileFormat::Jpeg, &params(rect, turns, flip, 100)).unwrap();
            let got = decode_rgb(&out.jpeg);
            let expected = reference(&source, orientation, turns, flip, &rect);
            assert_eq!(got.dimensions(), expected.dimensions());
            let diff = mean_abs_diff(&got, &expected);
            assert!(
                diff < 1.5,
                "orientation {orientation}, {turns} turns, flip {flip}: {diff}"
            );
        }
    }
}

#[test]
fn degenerate_and_out_of_range_rects_are_clamped_to_at_least_one_pixel() {
    let source = synthetic_jpeg(64, 48, 1, &FixtureExif::default());
    let cases = [
        (
            NormRect {
                x: 0.5,
                y: 0.5,
                width: 0.0,
                height: 0.0,
            },
            (1, 1),
        ),
        (
            NormRect {
                x: 2.0,
                y: -1.0,
                width: 1.0,
                height: 0.5,
            },
            (1, 1),
        ),
        (
            NormRect {
                x: -0.5,
                y: -0.5,
                width: 2.0,
                height: 2.0,
            },
            (64, 48),
        ),
        (
            NormRect {
                x: 0.5,
                y: 0.25,
                width: 0.75,
                height: 0.5,
            },
            (32, 24),
        ),
    ];
    for (rect, size) in cases {
        let out = crop_image(&source, FileFormat::Jpeg, &params(rect, 0, false, 90)).unwrap();
        assert_eq!((out.width, out.height), size, "{rect:?}");
        assert_eq!(decode_rgb(&out.jpeg).dimensions(), size);
    }
    let nan = NormRect {
        x: f64::NAN,
        ..NormRect::FULL
    };
    let err = crop_image(&source, FileFormat::Jpeg, &params(nan, 0, false, 90)).unwrap_err();
    assert_eq!(err.kind, ErrorKind::InvalidInput);
}

#[test]
fn exif_is_carried_over_with_orientation_size_and_thumbnail_fixed() {
    for (big_endian, long_dims) in [(false, false), (true, false), (false, true), (true, true)] {
        let options = JpegFixtureOptions {
            big_endian,
            long_pixel_dimensions: long_dims,
            ..JpegFixtureOptions::default()
        };
        let exif_in = FixtureExif {
            orientation: 6,
            ..FixtureExif::default()
        };
        let source = synthetic_jpeg_with(600, 400, 13, &exif_in, &options);
        let original_thumb = embedded_thumbnail(&source).unwrap();
        let rect = NormRect {
            x: 0.1,
            y: 0.2,
            width: 0.5,
            height: 0.4,
        };
        let out = crop_image(&source, FileFormat::Jpeg, &params(rect, 1, false, 90)).unwrap();
        // Orientation 6 plus one more quarter turn displays the 600x400 picture as 600x400.
        assert_eq!((out.width, out.height), (300, 160));
        let case = format!("big endian {big_endian}, long dims {long_dims}");

        let exif = kamadak(&out.jpeg);
        assert_eq!(exif.little_endian(), !big_endian, "{case}");
        assert_eq!(
            kamadak_uint(&exif, Tag::Orientation, In::PRIMARY),
            Some(1),
            "{case}"
        );
        let x = exif.get_field(Tag::PixelXDimension, In::PRIMARY).unwrap();
        assert_eq!(
            matches!(x.value, exif::Value::Long(_)),
            long_dims,
            "{case}: SHORT vs LONG kept"
        );
        assert_eq!(x.value.get_uint(0), Some(300), "{case}");
        assert_eq!(
            kamadak_uint(&exif, Tag::PixelYDimension, In::PRIMARY),
            Some(160),
            "{case}"
        );
        assert!(
            exif.fields().all(|f| f.ifd_num == In::PRIMARY),
            "{case}: IFD1 must be gone"
        );
        assert_eq!(kamadak_ascii(&exif, Tag::Make).as_deref(), Some("OpenPTP"));
        assert_eq!(
            kamadak_ascii(&exif, Tag::Model).as_deref(),
            Some("Fixture Camera")
        );
        assert_eq!(
            kamadak_ascii(&exif, Tag::DateTimeOriginal).as_deref(),
            Some("2026:11:01 09:30:00")
        );
        match &exif
            .get_field(Tag::ExposureTime, In::PRIMARY)
            .unwrap()
            .value
        {
            exif::Value::Rational(v) => assert_eq!((v[0].num, v[0].denom), (1, 250)),
            other => panic!("{other:?}"),
        }

        let summary = exif_summary(&out.jpeg).unwrap();
        assert_eq!(summary.orientation, Some(1));
        assert_eq!(summary.exposure_time.as_deref(), Some("1/250"));
        assert_eq!(summary.captured_at.as_deref(), Some("2026-11-01T09:30:00"));
        assert_eq!((summary.width, summary.height), (Some(300), Some(160)));
        assert_eq!(embedded_thumbnail(&out.jpeg), None);
        assert!(
            out.jpeg
                .windows(original_thumb.len())
                .all(|w| w != &original_thumb[..]),
            "{case}: old thumbnail bytes must not survive"
        );
    }
}

#[test]
fn icc_profile_survives_and_xmp_and_mpf_are_dropped() {
    let icc: Vec<u8> = (0..150_000u32).map(|i| (i * 31 % 253) as u8).collect();
    let options = JpegFixtureOptions {
        icc_profile: Some(icc.clone()),
        icc_chunk_len: 60_000,
        with_xmp: true,
        with_mpf: true,
        ..JpegFixtureOptions::default()
    };
    let source = synthetic_jpeg_with(320, 240, 14, &FixtureExif::default(), &options);
    let out = crop_image(
        &source,
        FileFormat::Jpeg,
        &params(
            NormRect {
                x: 0.25,
                y: 0.25,
                width: 0.5,
                height: 0.5,
            },
            0,
            true,
            85,
        ),
    )
    .unwrap();
    let mut decoder =
        image::codecs::jpeg::JpegDecoder::new(std::io::Cursor::new(&out.jpeg)).unwrap();
    assert_eq!(
        image::ImageDecoder::icc_profile(&mut decoder).unwrap(),
        Some(icc)
    );
    assert!(!has_segment(
        &out.jpeg,
        0xE1,
        b"http://ns.adobe.com/xap/1.0/"
    ));
    assert!(!has_segment(&out.jpeg, 0xE2, b"MPF\0"));
    let app1: Vec<_> = segments(&out.jpeg)
        .into_iter()
        .filter(|(m, _)| *m == 0xE1)
        .collect();
    assert_eq!(app1.len(), 1);
    assert!(app1[0].1.starts_with(b"Exif\0\0"));
}

#[test]
fn quality_controls_chroma_sampling_and_is_clamped() {
    let source = synthetic_jpeg(128, 96, 15, &FixtureExif::default());
    let luma_sampling = |jpeg: &[u8]| {
        segments(jpeg)
            .into_iter()
            .find(|(m, _)| *m == 0xC0)
            .map(|(_, p)| p[7])
            .unwrap()
    };
    for (quality, sampling) in [
        (100u8, 0x11u8),
        (90, 0x11),
        (89, 0x22),
        (60, 0x22),
        (0, 0x22),
        (255, 0x11),
    ] {
        let out = crop_image(
            &source,
            FileFormat::Jpeg,
            &params(NormRect::FULL, 0, false, quality),
        )
        .unwrap();
        assert_eq!(luma_sampling(&out.jpeg), sampling, "quality {quality}");
        assert_eq!(decode_rgb(&out.jpeg).dimensions(), (128, 96));
    }
    let small = crop_image(
        &source,
        FileFormat::Jpeg,
        &params(NormRect::FULL, 0, false, 10),
    )
    .unwrap();
    let large = crop_image(
        &source,
        FileFormat::Jpeg,
        &params(NormRect::FULL, 0, false, 98),
    )
    .unwrap();
    assert!(small.jpeg.len() < large.jpeg.len());
}

#[test]
fn dng_crops_use_the_preview_and_the_dng_orientation() {
    let preview = synthetic_jpeg(
        320,
        200,
        16,
        &FixtureExif {
            with_thumbnail: false,
            ..FixtureExif::default()
        },
    );
    let exif_in = FixtureExif {
        orientation: 8,
        exposure_time: 1.0 / 2000.0,
        ..FixtureExif::default()
    };
    let dng = synthetic_dng(&preview, 320, 200, &exif_in);
    let out = crop_image(&dng, FileFormat::Dng, &full(0, false)).unwrap();
    let img = decode_rgb(&out.jpeg);
    assert_eq!(img.dimensions(), (200, 320));
    assert_eq!(markers(&img), expected_markers(8, 0, false));

    let exif = kamadak(&out.jpeg);
    assert_eq!(kamadak_uint(&exif, Tag::Orientation, In::PRIMARY), Some(1));
    assert_eq!(kamadak_ascii(&exif, Tag::Make).as_deref(), Some("OpenPTP"));
    assert_eq!(
        kamadak_ascii(&exif, Tag::Model).as_deref(),
        Some("Fixture Camera")
    );
    assert_eq!(
        kamadak_ascii(&exif, Tag::DateTimeOriginal).as_deref(),
        Some("2026:11:01 09:30:00")
    );
    assert_eq!(
        kamadak_uint(&exif, Tag::PixelXDimension, In::PRIMARY),
        Some(200)
    );
    assert_eq!(
        kamadak_uint(&exif, Tag::PixelYDimension, In::PRIMARY),
        Some(320)
    );
    let summary = exif_summary(&out.jpeg).unwrap();
    assert_eq!(summary.exposure_time.as_deref(), Some("1/2000"));
    assert_eq!(summary.iso, Some(200));

    let crop = crop_image(
        &dng,
        FileFormat::Dng,
        &params(
            NormRect {
                x: 0.0,
                y: 0.5,
                width: 1.0,
                height: 0.5,
            },
            2,
            false,
            90,
        ),
    )
    .unwrap();
    assert_eq!((crop.width, crop.height), (200, 160));
}

#[test]
fn the_crop_source_size_is_what_a_full_crop_comes_out_as() {
    for orientation in 1..=8u16 {
        let exif = FixtureExif {
            orientation,
            ..FixtureExif::default()
        };
        let jpeg = synthetic_jpeg(96, 64, orientation.into(), &exif);
        let out = crop_image(&jpeg, FileFormat::Jpeg, &full(0, false)).unwrap();
        assert_eq!(
            crop_source_size(&jpeg[..jpeg.len().min(128 * 1024)], FileFormat::Jpeg),
            Some((out.width, out.height)),
            "JPEG with orientation {orientation}"
        );

        let preview = synthetic_jpeg(
            120,
            80,
            9,
            &FixtureExif {
                with_thumbnail: false,
                ..FixtureExif::default()
            },
        );
        let dng = synthetic_dng(&preview, 120, 80, &exif);
        let out = crop_image(&dng, FileFormat::Dng, &full(0, false)).unwrap();
        assert_eq!(
            crop_source_size(&dng[..4096], FileFormat::Dng),
            Some((out.width, out.height)),
            "DNG with orientation {orientation}: the IFDs are enough"
        );
    }

    let png = synthetic_png(100, 80, 17);
    assert_eq!(
        crop_source_size(&png[..64], FileFormat::Png),
        Some((100, 80))
    );

    assert_eq!(crop_source_size(b"not a picture", FileFormat::Jpeg), None);
    assert_eq!(crop_source_size(&png, FileFormat::Video), None);
}

#[test]
fn png_crops_without_a_profile_have_no_metadata() {
    let png = synthetic_png(100, 80, 17);
    let out = crop_image(&png, FileFormat::Png, &full(3, false)).unwrap();
    assert_eq!((out.width, out.height), (80, 100));
    assert!(!has_segment(&out.jpeg, 0xE1, b"Exif\0"));
    assert!(!segments(&out.jpeg).iter().any(|(m, _)| *m == 0xE2));
    assert_eq!(
        markers(&decode_rgb(&out.jpeg)),
        expected_markers(1, 3, false)
    );
}

#[test]
fn png_crops_keep_their_icc_profile() {
    // A wide-gamut screenshot, say: without its profile it would be read as sRGB.
    let icc = icc_like(3144);
    let png = png_with_icc(&synthetic_png(100, 80, 17), &icc);
    let out = crop_image(&png, FileFormat::Png, &full(1, false)).unwrap();
    assert_eq!((out.width, out.height), (80, 100));
    assert_eq!(icc_of(&out.jpeg), Some(icc));
    assert!(!has_segment(&out.jpeg, 0xE1, b"Exif\0"));
}

#[test]
fn dng_crops_keep_the_profile_of_the_preview_the_viewer_showed() {
    let icc = icc_like(3144);
    let preview = synthetic_jpeg_with(
        320,
        200,
        16,
        &FixtureExif {
            with_thumbnail: false,
            ..FixtureExif::default()
        },
        &JpegFixtureOptions {
            icc_profile: Some(icc.clone()),
            ..JpegFixtureOptions::default()
        },
    );
    let exif = FixtureExif {
        orientation: 6,
        ..FixtureExif::default()
    };
    let dng = synthetic_dng(&preview, 320, 200, &exif);

    // The viewer shows the DNG's preview through render_jpeg, which keeps the profile.
    let shown = render_jpeg(&raw_preview(&dng).unwrap().jpeg, 6, 3200, 90).unwrap();
    assert_eq!(icc_of(&shown).as_ref(), Some(&icc));

    let out = crop_image(
        &dng,
        FileFormat::Dng,
        &params(
            NormRect {
                x: 0.1,
                y: 0.2,
                width: 0.5,
                height: 0.5,
            },
            1,
            false,
            90,
        ),
    )
    .unwrap();
    assert_eq!(icc_of(&out.jpeg), Some(icc));
    // The rest of the DNG crop's metadata is as before.
    let exif = kamadak(&out.jpeg);
    assert_eq!(kamadak_uint(&exif, Tag::Orientation, In::PRIMARY), Some(1));

    // A preview without a profile still gives a crop without one.
    let plain = synthetic_dng(
        &synthetic_jpeg(
            160,
            100,
            3,
            &FixtureExif {
                with_thumbnail: false,
                ..FixtureExif::default()
            },
        ),
        160,
        100,
        &FixtureExif::default(),
    );
    let out = crop_image(&plain, FileFormat::Dng, &full(0, false)).unwrap();
    assert_eq!(icc_of(&out.jpeg), None);
}

#[test]
fn pictures_too_large_to_decode_say_so() {
    // 40,000 x 30,000 RGB needs 3.6 GB, more than OpenPTP decodes. The size is refused from
    // the frame header, before anything that big is allocated.
    let huge = claiming_size(
        &synthetic_jpeg(64, 48, 22, &FixtureExif::default()),
        40_000,
        30_000,
    );
    let crop = crop_image(&huge, FileFormat::Jpeg, &full(0, false)).unwrap_err();
    let preview = render_jpeg(&huge, 1, 3200, 85).unwrap_err();
    for err in [crop, preview] {
        assert_eq!(err.kind, ErrorKind::Unsupported, "{err:?}");
        assert!(err.message.contains("too large"), "{}", err.message);
        assert!(!err.message.contains("damaged"), "{}", err.message);
        assert!(err.detail.as_deref().unwrap().contains("Jpeg"), "{err:?}");
    }
    // A damaged picture is still called that.
    let damaged = synthetic_jpeg(64, 48, 22, &FixtureExif::default());
    let err = crop_image(&damaged[..400], FileFormat::Jpeg, &full(0, false)).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Image);
    assert!(err.message.contains("damaged"), "{}", err.message);
}

#[test]
fn transparent_png_pixels_become_white() {
    let rgba = image::RgbaImage::from_fn(40, 30, |x, _| {
        if x < 20 {
            image::Rgba([0, 0, 0, 0])
        } else {
            image::Rgba([0, 0, 200, 255])
        }
    });
    let mut png = Vec::new();
    DynamicImage::ImageRgba8(rgba)
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    let out = decode_rgb(
        &crop_image(&png, FileFormat::Png, &full(0, false))
            .unwrap()
            .jpeg,
    );
    let left = out.get_pixel(5, 15).0;
    let right = out.get_pixel(35, 15).0;
    assert!(left.iter().all(|&v| v > 240), "{left:?}");
    assert!(right[2] > 180 && right[0] < 40, "{right:?}");
}

#[test]
fn unreadable_exif_is_dropped_rather_than_copied() {
    let mut source = synthetic_jpeg(
        64,
        48,
        18,
        &FixtureExif {
            orientation: 6,
            ..FixtureExif::default()
        },
    );
    // Point the TIFF header's IFD0 offset past the end of the segment.
    let tiff = 12;
    source[tiff + 4..tiff + 8].copy_from_slice(&0x00FF_FFF0u32.to_le_bytes());
    let out = crop_image(&source, FileFormat::Jpeg, &full(0, false)).unwrap();
    assert!(!has_segment(&out.jpeg, 0xE1, b"Exif\0"));
    // Without a readable orientation the stored pixels are taken as upright.
    assert_eq!((out.width, out.height), (64, 48));
}

#[test]
fn rejects_unsupported_and_unreadable_sources() {
    let jpeg = synthetic_jpeg(32, 32, 0, &FixtureExif::default());
    for format in [
        FileFormat::Heif,
        FileFormat::Tiff,
        FileFormat::Video,
        FileFormat::Audio,
        FileFormat::Other,
    ] {
        let err = crop_image(&jpeg, format, &full(0, false)).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Unsupported, "{format:?}");
        assert!(!err.message.is_empty());
    }
    let err = crop_image(&synthetic_png(8, 8, 0), FileFormat::Jpeg, &full(0, false)).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Image);
    let err = crop_image(&jpeg, FileFormat::Png, &full(0, false)).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Image);
    let err = crop_image(&jpeg[..200], FileFormat::Jpeg, &full(0, false)).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Image);
    assert!(err.detail.is_some());
    for format in [FileFormat::Dng, FileFormat::Raw] {
        let err = crop_image(b"II*\0\x08\0\0\0\0\0\0\0", format, &full(0, false)).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Unsupported, "{format:?}");
    }
}
