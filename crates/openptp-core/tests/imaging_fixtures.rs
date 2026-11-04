//! The synthetic fixtures are the base of every other imaging test, so they are checked
//! against independent readers: the `image` decoder and kamadak-exif.

mod imaging_support;

use exif::{In, Tag};
use imaging_support::*;
use openptp_core::imaging::fixtures::{
    synthetic_dng, synthetic_dng_with, synthetic_jpeg, synthetic_jpeg_with, synthetic_png,
    DngFixtureOptions, FixtureExif, JpegFixtureOptions,
};
use openptp_core::imaging::{dng_preview, locate_dng_previews};

#[test]
fn jpeg_has_the_requested_size_and_corner_markers() {
    for (w, h) in [(256, 192), (192, 256), (640, 427), (97, 61)] {
        let jpeg = synthetic_jpeg(w, h, 3, &FixtureExif::default());
        let img = decode_rgb(&jpeg);
        assert_eq!(img.dimensions(), (w, h));
        if w >= 128 {
            assert_eq!(
                markers(&img),
                [
                    Some(Marker::Red),
                    Some(Marker::Green),
                    None,
                    Some(Marker::Blue)
                ],
                "{w}x{h}"
            );
        }
    }
}

#[test]
fn jpeg_is_deterministic_per_seed() {
    let exif = FixtureExif::default();
    assert_eq!(
        synthetic_jpeg(200, 150, 9, &exif),
        synthetic_jpeg(200, 150, 9, &exif)
    );
    assert_ne!(
        synthetic_jpeg(200, 150, 9, &exif),
        synthetic_jpeg(200, 150, 10, &exif)
    );
}

#[test]
fn jpeg_exif_reads_back_with_kamadak_exif() {
    for big_endian in [false, true] {
        let options = JpegFixtureOptions {
            big_endian,
            ..JpegFixtureOptions::default()
        };
        let exif_in = FixtureExif {
            orientation: 6,
            ..FixtureExif::default()
        };
        let jpeg = synthetic_jpeg_with(640, 480, 1, &exif_in, &options);
        // APP1 Exif comes straight after SOI, as in camera files.
        assert_eq!(&jpeg[2..4], &[0xFF, 0xE1]);
        let exif = kamadak(&jpeg);
        assert_eq!(exif.little_endian(), !big_endian);
        assert_eq!(
            kamadak_ascii(&exif, Tag::Make).as_deref(),
            Some("RICOH IMAGING COMPANY, LTD.")
        );
        assert_eq!(
            kamadak_ascii(&exif, Tag::Model).as_deref(),
            Some("RICOH GR IV")
        );
        assert_eq!(kamadak_uint(&exif, Tag::Orientation, In::PRIMARY), Some(6));
        assert_eq!(
            kamadak_ascii(&exif, Tag::DateTime).as_deref(),
            Some("2026:11:01 09:30:00")
        );
        assert_eq!(
            kamadak_ascii(&exif, Tag::DateTimeOriginal).as_deref(),
            Some("2026:11:01 09:30:00")
        );
        let rational = |tag| match &exif.get_field(tag, In::PRIMARY).unwrap().value {
            exif::Value::Rational(v) => (v[0].num, v[0].denom),
            other => panic!("{tag} is {other:?}"),
        };
        assert_eq!(rational(Tag::ExposureTime), (1, 250));
        assert_eq!(rational(Tag::FNumber), (28, 10));
        assert_eq!(rational(Tag::FocalLength), (183, 10));
        assert_eq!(
            kamadak_uint(&exif, Tag::PhotographicSensitivity, In::PRIMARY),
            Some(200)
        );
        assert_eq!(
            kamadak_uint(&exif, Tag::FocalLengthIn35mmFilm, In::PRIMARY),
            Some(28)
        );
        let x = exif.get_field(Tag::PixelXDimension, In::PRIMARY).unwrap();
        assert!(matches!(x.value, exif::Value::Short(_)));
        assert_eq!(x.value.get_uint(0), Some(640));
        assert_eq!(
            kamadak_uint(&exif, Tag::PixelYDimension, In::PRIMARY),
            Some(480)
        );
    }
}

#[test]
fn jpeg_thumbnail_is_a_small_jpeg_of_the_same_picture() {
    let jpeg = synthetic_jpeg(1200, 800, 5, &FixtureExif::default());
    let exif = kamadak(&jpeg);
    let offset = kamadak_uint(&exif, Tag::JPEGInterchangeFormat, In::THUMBNAIL).unwrap() as usize;
    let len =
        kamadak_uint(&exif, Tag::JPEGInterchangeFormatLength, In::THUMBNAIL).unwrap() as usize;
    let thumb = &exif.buf()[offset..offset + len];
    let img = decode_rgb(thumb);
    assert_eq!(img.dimensions(), (160, 107));
    assert_eq!(markers(&img)[0], Some(Marker::Red));

    let without = synthetic_jpeg(
        1200,
        800,
        5,
        &FixtureExif {
            with_thumbnail: false,
            ..FixtureExif::default()
        },
    );
    assert!(kamadak(&without)
        .get_field(Tag::JPEGInterchangeFormat, In::THUMBNAIL)
        .is_none());
}

#[test]
fn jpeg_options_add_the_requested_segments() {
    let icc: Vec<u8> = (0..150_000u32).map(|i| (i % 251) as u8).collect();
    let options = JpegFixtureOptions {
        icc_profile: Some(icc.clone()),
        icc_chunk_len: 60_000,
        with_xmp: true,
        with_mpf: true,
        lens_model: Some("GR LENS 18.3mm F2.8".into()),
        long_pixel_dimensions: true,
        ..JpegFixtureOptions::default()
    };
    let jpeg = synthetic_jpeg_with(300, 200, 2, &FixtureExif::default(), &options);
    let icc_chunks = segments(&jpeg)
        .iter()
        .filter(|(m, p)| *m == 0xE2 && p.starts_with(b"ICC_PROFILE\0"))
        .count();
    assert_eq!(icc_chunks, 3);
    assert!(has_segment(&jpeg, 0xE1, b"http://ns.adobe.com/xap/1.0/\0"));
    assert!(has_segment(&jpeg, 0xE2, b"MPF\0"));
    let mut decoder = image::codecs::jpeg::JpegDecoder::new(std::io::Cursor::new(&jpeg)).unwrap();
    assert_eq!(
        image::ImageDecoder::icc_profile(&mut decoder).unwrap(),
        Some(icc)
    );
    let exif = kamadak(&jpeg);
    assert_eq!(
        kamadak_ascii(&exif, Tag::LensModel).as_deref(),
        Some("GR LENS 18.3mm F2.8")
    );
    assert!(matches!(
        exif.get_field(Tag::PixelXDimension, In::PRIMARY)
            .unwrap()
            .value,
        exif::Value::Long(_)
    ));

    let bare = synthetic_jpeg_with(
        64,
        64,
        2,
        &FixtureExif::default(),
        &JpegFixtureOptions {
            omit_exif: true,
            ..JpegFixtureOptions::default()
        },
    );
    assert!(!has_segment(&bare, 0xE1, b"Exif\0"));
    assert_eq!(decode_rgb(&bare).dimensions(), (64, 64));
}

#[test]
fn png_is_lossless_with_exact_markers() {
    let png = synthetic_png(160, 96, 4);
    let img = image::load_from_memory(&png).unwrap().to_rgb8();
    assert_eq!(img.dimensions(), (160, 96));
    assert_eq!(img.get_pixel(0, 0).0, [255, 0, 0]);
    assert_eq!(img.get_pixel(159, 0).0, [0, 255, 0]);
    assert_eq!(img.get_pixel(0, 95).0, [0, 0, 255]);
    assert_eq!(img.get_pixel(19, 11).0, [255, 0, 0]);
    assert_ne!(img.get_pixel(20, 12).0, [255, 0, 0]);
}

#[test]
fn dng_is_a_valid_tiff_with_the_documented_structure() {
    let preview = synthetic_jpeg(
        800,
        533,
        6,
        &FixtureExif {
            with_thumbnail: false,
            ..FixtureExif::default()
        },
    );
    let exif_in = FixtureExif {
        orientation: 8,
        ..FixtureExif::default()
    };
    let dng = synthetic_dng(&preview, 800, 533, &exif_in);
    assert_eq!(&dng[..4], b"II*\0");

    // kamadak-exif reads IFD0 and the EXIF IFD of the DNG directly.
    let exif = exif::Reader::new().read_raw(dng.clone()).unwrap();
    assert_eq!(
        kamadak_ascii(&exif, Tag::Make).as_deref(),
        Some("RICOH IMAGING COMPANY, LTD.")
    );
    assert_eq!(
        kamadak_ascii(&exif, Tag::Model).as_deref(),
        Some("RICOH GR IV")
    );
    assert_eq!(kamadak_uint(&exif, Tag::Orientation, In::PRIMARY), Some(8));
    assert_eq!(
        kamadak_ascii(&exif, Tag::DateTime).as_deref(),
        Some("2026:11:01 09:30:00")
    );
    assert_eq!(
        kamadak_uint(&exif, Tag(exif::Context::Tiff, 0x00FE), In::PRIMARY),
        Some(1)
    );
    assert_eq!(kamadak_uint(&exif, Tag::Compression, In::PRIMARY), Some(1));
    assert_eq!(
        kamadak_uint(&exif, Tag::PhotometricInterpretation, In::PRIMARY),
        Some(2)
    );
    assert_eq!(
        kamadak_uint(&exif, Tag::PhotographicSensitivity, In::PRIMARY),
        Some(200)
    );
    let dng_version = exif
        .get_field(Tag(exif::Context::Tiff, 0xC612), In::PRIMARY)
        .unwrap();
    assert_eq!(dng_version.value.get_uint(0), Some(1));

    // The IFD0 thumbnail is a small RGB strip made from the preview.
    let width = kamadak_uint(&exif, Tag::ImageWidth, In::PRIMARY).unwrap();
    let height = kamadak_uint(&exif, Tag::ImageLength, In::PRIMARY).unwrap();
    assert_eq!((width, height), (128, 85));
    let strip = kamadak_uint(&exif, Tag::StripOffsets, In::PRIMARY).unwrap() as usize;
    assert_eq!(
        kamadak_uint(&exif, Tag::StripByteCounts, In::PRIMARY),
        Some(128 * 85 * 3)
    );
    let first_pixel = &dng[strip..strip + 3];
    assert_eq!(
        classify([first_pixel[0], first_pixel[1], first_pixel[2]]),
        Some(Marker::Red)
    );

    // The preview is stored byte for byte, after everything else.
    let found = dng_preview(&dng).unwrap();
    assert_eq!(found.jpeg, preview);
    assert_eq!(
        (found.width, found.height, found.orientation),
        (800, 533, 8)
    );
    let (locations, orientation) = locate_dng_previews(&dng);
    assert_eq!(orientation, 8);
    assert_eq!(locations.len(), 1);
    assert_eq!(locations[0].offset as usize + preview.len(), dng.len());
}

#[test]
fn dng_options_change_byte_order_and_add_previews() {
    let large = synthetic_jpeg(640, 480, 1, &FixtureExif::default());
    let small = synthetic_jpeg(
        160,
        120,
        1,
        &FixtureExif {
            with_thumbnail: false,
            ..FixtureExif::default()
        },
    );
    let options = DngFixtureOptions {
        big_endian: true,
        extra_previews: vec![(small.clone(), 160, 120)],
        lens_model: Some("GR LENS".into()),
    };
    let dng = synthetic_dng_with(&large, 640, 480, &FixtureExif::default(), &options);
    assert_eq!(&dng[..4], b"MM\0*");
    let exif = exif::Reader::new().read_raw(dng.clone()).unwrap();
    assert!(!exif.little_endian());
    assert_eq!(
        kamadak_ascii(&exif, Tag::LensModel).as_deref(),
        Some("GR LENS")
    );
    let (locations, _) = locate_dng_previews(&dng);
    assert_eq!(locations.len(), 2);
    assert_eq!((locations[0].width, locations[0].height), (640, 480));
    assert_eq!((locations[1].width, locations[1].height), (160, 120));
    let at = |i: usize| {
        &dng[locations[i].offset as usize..(locations[i].offset + locations[i].length) as usize]
    };
    assert_eq!(at(0), &large[..]);
    assert_eq!(at(1), &small[..]);
}

#[test]
fn dng_survives_a_preview_that_does_not_decode() {
    let dng = synthetic_dng(b"not a jpeg", 300, 200, &FixtureExif::default());
    let exif = exif::Reader::new().read_raw(dng).unwrap();
    assert_eq!(kamadak_uint(&exif, Tag::ImageWidth, In::PRIMARY), Some(128));
    assert_eq!(kamadak_uint(&exif, Tag::ImageLength, In::PRIMARY), Some(85));
}
