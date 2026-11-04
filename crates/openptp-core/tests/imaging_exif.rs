//! `exif_summary` and `orientation_of` on whole files and on prefixes, both byte orders.

mod imaging_support;

use openptp_core::imaging::fixtures::{
    synthetic_dng_with, synthetic_jpeg, synthetic_jpeg_with, DngFixtureOptions, FixtureExif,
    JpegFixtureOptions,
};
use openptp_core::imaging::{exif_summary, orientation_of};
use openptp_core::model::ExifSummary;

fn approx(a: Option<f32>, b: f32) -> bool {
    a.is_some_and(|a| (a - b).abs() < 1e-4)
}

#[test]
fn summarises_a_camera_jpeg() {
    let jpeg = synthetic_jpeg(640, 427, 1, &FixtureExif::default());
    let s = exif_summary(&jpeg).unwrap();
    assert_eq!(s.make.as_deref(), Some("RICOH IMAGING COMPANY, LTD."));
    assert_eq!(s.model.as_deref(), Some("RICOH GR IV"));
    assert_eq!(s.lens, None);
    assert!(approx(s.focal_length_mm, 18.3));
    assert_eq!(s.focal_length_35mm, Some(28));
    assert!(approx(s.f_number, 2.8));
    assert_eq!(s.exposure_time.as_deref(), Some("1/250"));
    assert_eq!(s.iso, Some(200));
    assert_eq!(s.exposure_bias, None);
    assert_eq!(s.captured_at.as_deref(), Some("2026-11-01T09:30:00"));
    assert_eq!((s.width, s.height), (Some(640), Some(427)));
    assert_eq!(s.orientation, Some(1));
}

#[test]
fn reads_both_byte_orders_and_optional_fields() {
    for big_endian in [false, true] {
        let options = JpegFixtureOptions {
            big_endian,
            lens_model: Some("GR LENS 18.3mm F2.8".into()),
            exposure_bias: Some((-7, 10)),
            offset_time_original: Some("+10:00".into()),
            long_pixel_dimensions: true,
            ..JpegFixtureOptions::default()
        };
        let exif = FixtureExif {
            orientation: 6,
            iso: 3200,
            f_number: 5.6,
            ..FixtureExif::default()
        };
        let s = exif_summary(&synthetic_jpeg_with(320, 240, 2, &exif, &options)).unwrap();
        assert_eq!(
            s.lens.as_deref(),
            Some("GR LENS 18.3mm F2.8"),
            "big endian {big_endian}"
        );
        assert!(approx(s.exposure_bias, -0.7));
        assert_eq!(s.captured_at.as_deref(), Some("2026-11-01T09:30:00+10:00"));
        assert_eq!(s.iso, Some(3200));
        assert!(approx(s.f_number, 5.6));
        assert_eq!(s.orientation, Some(6));
        assert_eq!((s.width, s.height), (Some(320), Some(240)));
    }
}

#[test]
fn formats_exposure_times_as_photographers_write_them() {
    for (seconds, expected) in [
        (1.0 / 8000.0, "1/8000"),
        (1.0 / 60.0, "1/60"),
        (0.25, "1/4"),
        (0.5, "0.5\""),
        (2.5, "2.5\""),
        (30.0, "30\""),
    ] {
        let exif = FixtureExif {
            exposure_time: seconds,
            with_thumbnail: false,
            ..FixtureExif::default()
        };
        let s = exif_summary(&synthetic_jpeg(32, 32, 0, &exif)).unwrap();
        assert_eq!(s.exposure_time.as_deref(), Some(expected), "{seconds} s");
    }
}

#[test]
fn works_on_a_prefix_of_the_file() {
    let jpeg = synthetic_jpeg(
        2000,
        1500,
        3,
        &FixtureExif {
            orientation: 3,
            ..FixtureExif::default()
        },
    );
    assert!(
        jpeg.len() > 256 * 1024,
        "the test needs a file larger than the prefixes"
    );
    let full = exif_summary(&jpeg).unwrap();
    assert_eq!(exif_summary(&jpeg[..128 * 1024]).unwrap(), full);

    // A prefix that ends before the frame header still has everything from EXIF; the size
    // then comes from PixelXDimension/PixelYDimension.
    let app1_len = usize::from(u16::from_be_bytes([jpeg[4], jpeg[5]]));
    let s = exif_summary(&jpeg[..4 + app1_len]).unwrap();
    assert_eq!(s, full);

    // Cut inside the Make string: values beyond the buffer are skipped, inline ones survive.
    let make_at = jpeg
        .windows(13)
        .position(|w| w == b"RICOH IMAGING")
        .unwrap();
    let s = exif_summary(&jpeg[..make_at + 5]).unwrap();
    assert_eq!(s.make, None);
    assert_eq!(s.model, None);
    assert_eq!(s.exposure_time, None);
    assert_eq!(s.orientation, Some(3));

    // Too short for even the EXIF header.
    assert_eq!(exif_summary(&jpeg[..10]), None);
    assert_eq!(orientation_of(&jpeg[..make_at + 5]), Some(3));
}

#[test]
fn orientation_of_reads_every_valid_value() {
    for o in 1..=8u16 {
        let jpeg = synthetic_jpeg(
            48,
            32,
            0,
            &FixtureExif {
                orientation: o,
                with_thumbnail: false,
                ..FixtureExif::default()
            },
        );
        assert_eq!(orientation_of(&jpeg), Some(o));
        let be = synthetic_jpeg_with(
            48,
            32,
            0,
            &FixtureExif {
                orientation: o,
                with_thumbnail: false,
                ..FixtureExif::default()
            },
            &JpegFixtureOptions {
                big_endian: true,
                ..JpegFixtureOptions::default()
            },
        );
        assert_eq!(orientation_of(&be), Some(o));
        assert_eq!(exif_summary(&be).unwrap().orientation, Some(o));
    }
    for bad in [0u16, 9, 255] {
        let jpeg = synthetic_jpeg(
            16,
            16,
            0,
            &FixtureExif {
                orientation: bad,
                with_thumbnail: false,
                ..FixtureExif::default()
            },
        );
        assert_eq!(orientation_of(&jpeg), None, "orientation {bad}");
        assert_eq!(exif_summary(&jpeg).unwrap().orientation, None);
    }
}

#[test]
fn files_without_exif_have_no_summary() {
    let bare = synthetic_jpeg_with(
        16,
        16,
        0,
        &FixtureExif::default(),
        &JpegFixtureOptions {
            omit_exif: true,
            ..JpegFixtureOptions::default()
        },
    );
    assert_eq!(exif_summary(&bare), None);
    assert_eq!(orientation_of(&bare), None);
    assert_eq!(exif_summary(b""), None);
    assert_eq!(exif_summary(b"GIF89a"), None);
    assert_eq!(
        orientation_of(&openptp_core::imaging::fixtures::synthetic_png(8, 8, 0)),
        None
    );
    assert_eq!(exif_summary(&[0xFF, 0xD8, 0xFF, 0xD9]), None);
}

#[test]
fn summarises_a_dng_in_both_byte_orders() {
    let preview = synthetic_jpeg(600, 400, 1, &FixtureExif::default());
    for big_endian in [false, true] {
        let options = DngFixtureOptions {
            big_endian,
            lens_model: Some("GR LENS 18.3mm F2.8".into()),
            ..DngFixtureOptions::default()
        };
        let exif = FixtureExif {
            orientation: 8,
            exposure_time: 1.0 / 1000.0,
            iso: 800,
            ..FixtureExif::default()
        };
        let dng = synthetic_dng_with(&preview, 600, 400, &exif, &options);
        let s = exif_summary(&dng).unwrap();
        let expected = ExifSummary {
            make: Some("RICOH IMAGING COMPANY, LTD.".into()),
            model: Some("RICOH GR IV".into()),
            lens: Some("GR LENS 18.3mm F2.8".into()),
            focal_length_mm: s.focal_length_mm,
            focal_length_35mm: Some(28),
            f_number: s.f_number,
            exposure_time: Some("1/1000".into()),
            iso: Some(800),
            exposure_bias: None,
            captured_at: Some("2026-11-01T09:30:00".into()),
            width: Some(600),
            height: Some(400),
            orientation: Some(8),
        };
        assert_eq!(s, expected, "big endian {big_endian}");
        assert!(approx(s.focal_length_mm, 18.3) && approx(s.f_number, 2.8));
        assert_eq!(orientation_of(&dng), Some(8));
        // The media pipeline reads only the head of a DNG; the IFDs are all there.
        assert_eq!(exif_summary(&dng[..4096]).unwrap(), s);
    }
}
