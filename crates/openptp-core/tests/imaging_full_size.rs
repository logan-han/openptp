//! Pictures for 100% zoom: the same pixels, the colour profile, and nothing else of the file but
//! how to turn it.

mod imaging_support;

use imaging_support::decode_rgb;
use openptp_core::imaging::fixtures::{
    synthetic_jpeg_with, synthetic_png, FixtureExif, JpegFixtureOptions,
};
use openptp_core::imaging::{exif_summary, full_size_jpeg, orientation_of};
use openptp_core::ErrorKind;

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}

fn camera_jpeg() -> Vec<u8> {
    let exif = FixtureExif {
        orientation: 3,
        ..FixtureExif::default()
    };
    let options = JpegFixtureOptions {
        icc_profile: Some((0..=255).cycle().take(3000).collect()),
        icc_chunk_len: 1000,
        with_xmp: true,
        with_mpf: true,
        ..JpegFixtureOptions::default()
    };
    synthetic_jpeg_with(640, 480, 4, &exif, &options)
}

#[test]
fn every_pixel_stays_and_only_the_orientation_is_told() {
    let source = camera_jpeg();
    // Cameras append more pictures after the end of the first.
    let mut file = source.clone();
    file.extend_from_slice(&source);
    for orientation in 1..=8 {
        let full = full_size_jpeg(&file, orientation).unwrap();
        assert_eq!(orientation_of(&full), Some(orientation));
        assert!(decode_rgb(&full) == decode_rgb(&source), "the same pixels");
        assert!(full.len() < source.len(), "one picture, without its EXIF");
        assert!(contains(&full, b"ICC_PROFILE\0"), "the colours stay");
        for gone in [
            &b"http://ns.adobe.com/xap/1.0/"[..],
            b"MPF\0",
            b"Fixture Camera",
        ] {
            assert!(!contains(&full, gone));
        }
        let left = exif_summary(&full).unwrap();
        assert_eq!((left.make, left.captured_at), (None, None));
    }
    let odd = full_size_jpeg(&source, 9).unwrap();
    assert_eq!(orientation_of(&odd), Some(1));
}

#[test]
fn pictures_a_viewer_cant_show_are_refused() {
    let source = camera_jpeg();
    for broken in [
        &source[..source.len() / 2],
        &synthetic_png(20, 10, 1),
        b"",
        b"\xFF\xD8\xFF",
    ] {
        let err = full_size_jpeg(broken, 1).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Image);
        assert_eq!(err.message, "This photo can't be shown at full size.");
    }

    // The same stream, claiming to be 20,000 x 20,000. The first frame header is the thumbnail's.
    let mut huge = source;
    let frame = huge
        .windows(4)
        .rposition(|w| w == [0xFF, 0xC0, 0x00, 0x11])
        .expect("a baseline frame header");
    huge[frame + 5..frame + 9].copy_from_slice(&[0x4E, 0x20, 0x4E, 0x20]);
    let err = full_size_jpeg(&huge, 1).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Unsupported);
    assert_eq!(err.message, "This photo is too large to show at full size.");
}
