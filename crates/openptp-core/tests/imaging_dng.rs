//! DNG preview extraction: in-file (`dng_preview`) and ranged (`locate_dng_previews` on the
//! head of the file).

mod imaging_support;

use openptp_core::imaging::fixtures::{
    synthetic_dng, synthetic_dng_with, synthetic_jpeg, DngFixtureOptions, FixtureExif,
};
use openptp_core::imaging::{dng_preview, locate_dng_previews};

const HEAD: usize = 64 * 1024;

fn preview(width: u32, height: u32, seed: u32) -> Vec<u8> {
    synthetic_jpeg(
        width,
        height,
        seed,
        &FixtureExif {
            with_thumbnail: false,
            ..FixtureExif::default()
        },
    )
}

#[test]
fn extracts_the_preview_with_its_size_and_the_dng_orientation() {
    let jpeg = preview(1024, 683, 1);
    for (orientation, big_endian) in [(1, false), (6, false), (8, true), (3, true)] {
        let exif = FixtureExif {
            orientation,
            ..FixtureExif::default()
        };
        let dng = synthetic_dng_with(
            &jpeg,
            1024,
            683,
            &exif,
            &DngFixtureOptions {
                big_endian,
                ..DngFixtureOptions::default()
            },
        );
        let found = dng_preview(&dng).unwrap();
        assert_eq!(found.jpeg, jpeg);
        assert_eq!((found.width, found.height), (1024, 683));
        assert_eq!(found.orientation, orientation);
    }
}

#[test]
fn locates_previews_from_the_head_even_when_they_lie_beyond_it() {
    let big = preview(1600, 1067, 2);
    let small = preview(320, 213, 3);
    assert!(
        big.len() > HEAD,
        "the main preview must not fit in the head"
    );
    let options = DngFixtureOptions {
        extra_previews: vec![(small.clone(), 320, 213)],
        ..DngFixtureOptions::default()
    };
    let dng = synthetic_dng_with(
        &big,
        1600,
        1067,
        &FixtureExif {
            orientation: 6,
            ..FixtureExif::default()
        },
        &options,
    );

    let (from_head, orientation) = locate_dng_previews(&dng[..HEAD]);
    assert_eq!(orientation, 6);
    assert_eq!(
        from_head,
        locate_dng_previews(&dng).0,
        "the head holds every IFD"
    );
    assert_eq!(from_head.len(), 2);
    assert_eq!(
        (from_head[0].width, from_head[0].height),
        (1600, 1067),
        "largest first"
    );
    assert_eq!((from_head[1].width, from_head[1].height), (320, 213));
    assert!(from_head[0].offset + from_head[0].length > HEAD as u64);
    assert!(
        from_head[1].offset > HEAD as u64,
        "the small preview starts beyond the head"
    );

    // A ranged read of each location gives exactly the stored stream, which dng_preview on
    // that range accepts as a preview.
    for (loc, expected) in from_head.iter().zip([&big, &small]) {
        let range = &dng[loc.offset as usize..(loc.offset + loc.length) as usize];
        assert_eq!(range, &expected[..]);
        assert_eq!(&dng_preview(range).unwrap().jpeg, expected);
    }
    // In-file extraction picks the largest.
    assert_eq!(dng_preview(&dng).unwrap().jpeg, big);
}

#[test]
fn heads_without_the_ifds_or_without_tiff_give_nothing() {
    let dng = synthetic_dng(&preview(200, 150, 4), 200, 150, &FixtureExif::default());
    assert_eq!(locate_dng_previews(&dng[..8]), (Vec::new(), 1));
    assert_eq!(locate_dng_previews(&dng[..4]), (Vec::new(), 1));
    assert_eq!(locate_dng_previews(b""), (Vec::new(), 1));
    assert_eq!(locate_dng_previews(&preview(64, 64, 1)), (Vec::new(), 1));
    assert_eq!(
        locate_dng_previews(b"GIF89a and more bytes"),
        (Vec::new(), 1)
    );
    assert_eq!(dng_preview(b""), None);
    assert_eq!(dng_preview(&[0u8; 4096]), None);
}

#[test]
fn trims_padding_after_the_preview_eoi() {
    let jpeg = preview(300, 200, 5);
    let mut padded = jpeg.clone();
    padded.extend_from_slice(&[0u8; 333]);
    let dng = synthetic_dng(&padded, 300, 200, &FixtureExif::default());
    assert_eq!(dng_preview(&dng).unwrap().jpeg, jpeg);
}

#[test]
fn falls_back_to_scanning_when_the_tags_lead_nowhere() {
    let jpeg = preview(480, 320, 6);
    let mut dng = synthetic_dng(
        &jpeg,
        480,
        320,
        &FixtureExif {
            orientation: 8,
            ..FixtureExif::default()
        },
    );
    // Rename the SubIFDs tag (0x014A) so no preview IFD is reachable.
    let entry = find_entry(&dng, 0x014A).expect("SubIFDs entry");
    dng[entry..entry + 2].copy_from_slice(&0x014Bu16.to_le_bytes());
    assert!(locate_dng_previews(&dng).0.is_empty());
    let found = dng_preview(&dng).unwrap();
    assert_eq!(found.jpeg, jpeg);
    assert_eq!(found.orientation, 8, "orientation still comes from IFD0");
}

#[test]
fn a_damaged_or_truncated_preview_is_not_returned() {
    let jpeg = preview(480, 320, 7);
    let dng = synthetic_dng(&jpeg, 480, 320, &FixtureExif::default());
    let (locations, _) = locate_dng_previews(&dng);
    let at = locations[0].offset as usize;
    // Break the preview's SOI: the tag path rejects it and the scan finds nothing else that
    // decodes, so there is no preview rather than a broken one.
    let mut broken = dng.clone();
    broken[at + 1] = 0x00;
    assert_eq!(dng_preview(&broken), None);
    // A truncated file is the same.
    assert_eq!(dng_preview(&dng[..at + jpeg.len() / 2]), None);
}

#[test]
fn non_tiff_containers_are_scanned_and_keep_the_stream_orientation() {
    // Some RAW formats wrap a camera JPEG in their own header; the scan still finds it and
    // the JPEG's own EXIF orientation applies.
    let jpeg = synthetic_jpeg(
        256,
        160,
        8,
        &FixtureExif {
            orientation: 6,
            ..FixtureExif::default()
        },
    );
    let mut container = b"FUJIFILMCCD-RAW 0201FF383501".to_vec();
    container.extend_from_slice(&[0x55; 100]);
    container.extend_from_slice(&jpeg);
    container.extend_from_slice(&[0xAA; 64]);
    let found = dng_preview(&container).unwrap();
    assert_eq!(found.jpeg, jpeg);
    assert_eq!(
        (found.width, found.height, found.orientation),
        (256, 160, 6)
    );
}

/// Offset of the IFD0 entry with `tag` in a little-endian TIFF.
fn find_entry(tiff: &[u8], tag: u16) -> Option<usize> {
    let ifd0 = u32::from_le_bytes(tiff[4..8].try_into().unwrap()) as usize;
    let count = usize::from(u16::from_le_bytes([tiff[ifd0], tiff[ifd0 + 1]]));
    (0..count)
        .map(|i| ifd0 + 2 + i * 12)
        .find(|&pos| u16::from_le_bytes([tiff[pos], tiff[pos + 1]]) == tag)
}
