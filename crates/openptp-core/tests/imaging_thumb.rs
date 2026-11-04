//! Embedded thumbnails and `render_jpeg`.

mod imaging_support;

use exif::{In, Tag};
use imaging_support::*;
use openptp_core::error::ErrorKind;
use openptp_core::imaging::fixtures::{
    synthetic_dng, synthetic_dng_with, synthetic_jpeg, synthetic_jpeg_with, synthetic_png,
    DngFixtureOptions, FixtureExif, JpegFixtureOptions,
};
use openptp_core::imaging::{embedded_thumbnail, render_jpeg, THUMB_MAX_EDGE};

const HEAD: usize = 128 * 1024;

fn no_thumb() -> FixtureExif {
    FixtureExif {
        with_thumbnail: false,
        ..FixtureExif::default()
    }
}

#[test]
fn jpeg_thumbnail_comes_from_ifd1_as_stored() {
    for big_endian in [false, true] {
        let options = JpegFixtureOptions {
            big_endian,
            ..JpegFixtureOptions::default()
        };
        let jpeg = synthetic_jpeg_with(
            1800,
            1200,
            1,
            &FixtureExif {
                orientation: 6,
                ..FixtureExif::default()
            },
            &options,
        );
        let exif = kamadak(&jpeg);
        let offset =
            kamadak_uint(&exif, Tag::JPEGInterchangeFormat, In::THUMBNAIL).unwrap() as usize;
        let len =
            kamadak_uint(&exif, Tag::JPEGInterchangeFormatLength, In::THUMBNAIL).unwrap() as usize;
        let expected = &exif.buf()[offset..offset + len];

        let thumb = embedded_thumbnail(&jpeg[..HEAD]).unwrap();
        assert_eq!(thumb, expected);
        let img = decode_rgb(&thumb);
        assert_eq!(
            img.dimensions(),
            (160, 107),
            "stored orientation, not rotated"
        );
        assert_eq!(markers(&img)[0], Some(Marker::Red));
    }
}

#[test]
fn jpeg_without_a_thumbnail_in_the_head_gives_none() {
    let jpeg = synthetic_jpeg(800, 600, 2, &FixtureExif::default());
    let thumb = embedded_thumbnail(&jpeg).unwrap();
    let thumb_start = jpeg
        .windows(thumb.len())
        .position(|w| w == &thumb[..])
        .unwrap();
    assert_eq!(
        embedded_thumbnail(&jpeg[..thumb_start + thumb.len()]).as_deref(),
        Some(&thumb[..])
    );
    assert_eq!(
        embedded_thumbnail(&jpeg[..thumb_start + thumb.len() - 1]),
        None
    );
    assert_eq!(
        embedded_thumbnail(&synthetic_jpeg(800, 600, 2, &no_thumb())),
        None
    );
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
    assert_eq!(embedded_thumbnail(&bare), None);
    assert_eq!(embedded_thumbnail(b""), None);
    assert_eq!(embedded_thumbnail(&synthetic_png(32, 32, 0)), None);
}

#[test]
fn dng_small_preview_in_the_head_is_used_as_stored() {
    let preview = synthetic_jpeg(400, 267, 3, &no_thumb());
    let dng = synthetic_dng(
        &preview,
        400,
        267,
        &FixtureExif {
            orientation: 8,
            ..FixtureExif::default()
        },
    );
    assert!(dng.len() < HEAD);
    assert_eq!(
        embedded_thumbnail(&dng[..HEAD.min(dng.len())]).unwrap(),
        preview
    );
}

#[test]
fn dng_prefers_the_smallest_preview_that_fills_a_tile() {
    let tile = synthetic_jpeg(400, 267, 4, &no_thumb());
    let tiny = synthetic_jpeg(160, 107, 4, &no_thumb());
    let big = synthetic_jpeg(2400, 1600, 4, &no_thumb());
    let options = DngFixtureOptions {
        extra_previews: vec![(tiny.clone(), 160, 107), (tile.clone(), 400, 267)],
        ..DngFixtureOptions::default()
    };
    let dng = synthetic_dng_with(&big, 2400, 1600, &FixtureExif::default(), &options);
    // The whole file is "in the head" here, so every preview is a candidate.
    assert_eq!(embedded_thumbnail(&dng).unwrap(), tile);

    // With only previews smaller than a tile, the largest of them wins.
    let options = DngFixtureOptions {
        extra_previews: vec![(tiny.clone(), 160, 107)],
        ..DngFixtureOptions::default()
    };
    let small_main = synthetic_jpeg(200, 133, 4, &no_thumb());
    let dng = synthetic_dng_with(&small_main, 200, 133, &FixtureExif::default(), &options);
    assert_eq!(embedded_thumbnail(&dng).unwrap(), small_main);
}

// The second case above relies on both previews being smaller than a grid tile.
const _: () = assert!(200 < THUMB_MAX_EDGE);

#[test]
fn dng_falls_back_to_the_uncompressed_ifd0_thumbnail() {
    let preview = synthetic_jpeg(2400, 1600, 5, &no_thumb());
    let dng = synthetic_dng(&preview, 2400, 1600, &FixtureExif::default());
    let head = &dng[..64 * 1024];
    let thumb = embedded_thumbnail(head).expect("IFD0 thumbnail is in the head");
    let img = decode_rgb(&thumb);
    assert_eq!(img.dimensions(), (128, 85));
    assert_eq!(
        markers(&img),
        [
            Some(Marker::Red),
            Some(Marker::Green),
            None,
            Some(Marker::Blue)
        ]
    );
    // Without the strip in the buffer there is nothing to show.
    assert_eq!(embedded_thumbnail(&dng[..2048]), None);
}

#[test]
fn render_downscales_to_max_edge_without_metadata() {
    let jpeg = synthetic_jpeg_with(
        1200,
        800,
        6,
        &FixtureExif::default(),
        &JpegFixtureOptions {
            with_xmp: true,
            with_mpf: true,
            ..JpegFixtureOptions::default()
        },
    );
    let out = render_jpeg(&jpeg, 1, 320, 80).unwrap();
    let img = decode_rgb(&out);
    assert_eq!(img.dimensions(), (320, 213));
    assert_eq!(
        markers(&img),
        [
            Some(Marker::Red),
            Some(Marker::Green),
            None,
            Some(Marker::Blue)
        ]
    );
    for (marker, prefix) in [
        (0xE1u8, &b"Exif\0"[..]),
        (0xE1, b"http://ns.adobe.com/xap/1.0/"),
        (0xE2, b"MPF\0"),
    ] {
        assert!(
            !has_segment(&out, marker, prefix),
            "{prefix:?} must not be carried over"
        );
    }
    assert_eq!(embedded_thumbnail(&out), None);
}

#[test]
fn render_never_upscales() {
    let jpeg = synthetic_jpeg(200, 120, 7, &FixtureExif::default());
    let out = render_jpeg(&jpeg, 6, 3200, 85).unwrap();
    assert_eq!(decode_rgb(&out).dimensions(), (120, 200));
    let png = synthetic_png(90, 60, 7);
    assert_eq!(
        decode_rgb(&render_jpeg(&png, 1, 3200, 85).unwrap()).dimensions(),
        (90, 60)
    );
}

#[test]
fn render_applies_every_orientation() {
    let jpeg = synthetic_jpeg(240, 160, 8, &no_thumb());
    for orientation in 1..=8u16 {
        for max_edge in [3200, 120] {
            let out = render_jpeg(&jpeg, orientation, max_edge, 92).unwrap();
            let img = decode_rgb(&out);
            let scale = |v: u32| if max_edge < 240 { v / 2 } else { v };
            let expected_size = if swaps_axes(orientation, 0) {
                (scale(160), scale(240))
            } else {
                (scale(240), scale(160))
            };
            assert_eq!(
                img.dimensions(),
                expected_size,
                "orientation {orientation}, max edge {max_edge}"
            );
            assert_eq!(
                markers(&img),
                expected_markers(orientation, 0, false),
                "orientation {orientation}, max edge {max_edge}"
            );
        }
    }
}

#[test]
fn render_returns_an_upright_jpeg_that_fits_unchanged() {
    let jpeg = synthetic_jpeg(300, 200, 9, &FixtureExif::default());
    assert_eq!(render_jpeg(&jpeg, 1, 320, 80).unwrap(), jpeg);
    // A JPEG whose own EXIF asks viewers to rotate is re-encoded instead, so the caller's
    // orientation is the only one applied.
    let rotated = synthetic_jpeg(
        300,
        200,
        9,
        &FixtureExif {
            orientation: 6,
            ..FixtureExif::default()
        },
    );
    let out = render_jpeg(&rotated, 1, 320, 80).unwrap();
    assert_ne!(out, rotated);
    assert_eq!(decode_rgb(&out).dimensions(), (300, 200));
    assert!(!has_segment(&out, 0xE1, b"Exif\0"));
}

#[test]
fn render_keeps_the_icc_profile_and_handles_grey_pictures() {
    let icc: Vec<u8> = (0..3000u32).map(|i| (i * 7 % 256) as u8).collect();
    let options = JpegFixtureOptions {
        icc_profile: Some(icc.clone()),
        ..JpegFixtureOptions::default()
    };
    let jpeg = synthetic_jpeg_with(400, 300, 1, &FixtureExif::default(), &options);
    let out = render_jpeg(&jpeg, 3, 200, 85).unwrap();
    let mut decoder = image::codecs::jpeg::JpegDecoder::new(std::io::Cursor::new(&out)).unwrap();
    assert_eq!(
        image::ImageDecoder::icc_profile(&mut decoder).unwrap(),
        Some(icc.clone())
    );

    // A PNG's iCCP profile too, so the preview shows the colours its crop will have.
    let png = png_with_icc(&synthetic_png(120, 90, 2), &icc);
    let out = render_jpeg(&png, 1, 60, 85).unwrap();
    assert_eq!(decode_rgb(&out).dimensions(), (60, 45));
    assert_eq!(icc_of(&out), Some(icc));
    // A profile too big for a preview is left out rather than failing it.
    let png = png_with_icc(&synthetic_png(120, 90, 2), &icc_like(70_000));
    assert_eq!(icc_of(&render_jpeg(&png, 1, 60, 85).unwrap()), None);

    let grey = image::DynamicImage::ImageLuma8(image::GrayImage::from_fn(64, 48, |x, y| {
        image::Luma([(x * 3 + y) as u8])
    }));
    let mut grey_jpeg = Vec::new();
    grey.write_to(
        &mut std::io::Cursor::new(&mut grey_jpeg),
        image::ImageFormat::Jpeg,
    )
    .unwrap();
    let out = render_jpeg(&grey_jpeg, 6, 32, 85).unwrap();
    let decoded = image::load_from_memory(&out).unwrap();
    assert!(matches!(decoded, image::DynamicImage::ImageLuma8(_)));
    assert_eq!((decoded.width(), decoded.height()), (24, 32));
}

#[test]
fn render_rejects_what_it_cannot_read() {
    let err = render_jpeg(b"GIF89a....", 1, 320, 80).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Unsupported);
    let mut broken = synthetic_jpeg(64, 64, 0, &no_thumb());
    broken.truncate(300);
    let err = render_jpeg(&broken, 6, 320, 80).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Image);
    assert!(err.detail.is_some());
    // Out-of-range orientations are treated as upright.
    let jpeg = synthetic_jpeg(64, 48, 0, &no_thumb());
    assert_eq!(
        decode_rgb(&render_jpeg(&jpeg, 0, 32, 80).unwrap()).dimensions(),
        (32, 24)
    );
    assert_eq!(
        decode_rgb(&render_jpeg(&jpeg, 9, 32, 80).unwrap()).dimensions(),
        (32, 24)
    );
}
