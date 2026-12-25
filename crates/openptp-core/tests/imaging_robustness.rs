//! Damaged and hostile input: every parser must return cleanly (no panic, no out-of-bounds
//! read, bounded time) on truncations, random corruption and handcrafted traps.

mod imaging_support;

use std::time::{Duration, Instant};

use imaging_support::XorShift;
use openptp_core::imaging::fixtures::{
    synthetic_dng_with, synthetic_jpeg, synthetic_jpeg_with, DngFixtureOptions, FixtureExif,
    JpegFixtureOptions,
};
use openptp_core::imaging::{
    crop_image, embedded_thumbnail, exif_summary, locate_previews, orientation_of, raw_preview,
    render_jpeg, CropParams,
};
use openptp_core::model::{FileFormat, NormRect};

/// Every byte-level parser on one input.
fn parse_everything(bytes: &[u8]) {
    let _ = exif_summary(bytes);
    let _ = orientation_of(bytes);
    let _ = embedded_thumbnail(bytes);
    let (locations, orientation) = locate_previews(bytes);
    assert!(orientation.is_none_or(|o| (1..=8).contains(&o)));
    for loc in locations {
        assert!(loc.length > 0);
        assert!(loc.offset.checked_add(loc.length).is_some());
    }
    if let Some(p) = raw_preview(bytes) {
        assert_eq!(&p.jpeg[..2], &[0xFF, 0xD8]);
        assert_eq!(&p.jpeg[p.jpeg.len() - 2..], &[0xFF, 0xD9]);
        assert!(p.width > 0 && p.height > 0 && (1..=8).contains(&p.orientation));
    }
}

/// The pixel pipelines too, which decode and so are slower.
fn render_everything(bytes: &[u8], format: FileFormat) {
    let params = CropParams {
        rect: NormRect {
            x: 0.1,
            y: 0.1,
            width: 0.5,
            height: 0.5,
        },
        rotate_quarter_turns: 1,
        flip_horizontal: true,
        quality: 80,
    };
    if let Ok(out) = crop_image(bytes, format, &params) {
        assert!(out.width > 0 && out.height > 0);
        assert!(image::load_from_memory(&out.jpeg).is_ok());
    }
    if let Ok(out) = render_jpeg(bytes, 6, 64, 80) {
        assert!(image::load_from_memory(&out).is_ok());
    }
}

fn small_dng(big_endian: bool) -> Vec<u8> {
    let preview = synthetic_jpeg(
        32,
        24,
        1,
        &FixtureExif {
            with_thumbnail: false,
            ..FixtureExif::default()
        },
    );
    let extra = synthetic_jpeg(
        16,
        12,
        2,
        &FixtureExif {
            with_thumbnail: false,
            ..FixtureExif::default()
        },
    );
    let options = DngFixtureOptions {
        big_endian,
        lens_model: Some("Fixture Lens".into()),
        extra_previews: vec![(extra, 16, 12)],
    };
    synthetic_dng_with(
        &preview,
        32,
        24,
        &FixtureExif {
            orientation: 6,
            ..FixtureExif::default()
        },
        &options,
    )
}

fn small_jpeg(big_endian: bool) -> Vec<u8> {
    let options = JpegFixtureOptions {
        big_endian,
        lens_model: Some("Fixture Lens".into()),
        icc_profile: Some(vec![7; 300]),
        icc_chunk_len: 100,
        with_xmp: true,
        with_mpf: true,
        ..JpegFixtureOptions::default()
    };
    synthetic_jpeg_with(
        48,
        32,
        3,
        &FixtureExif {
            orientation: 8,
            ..FixtureExif::default()
        },
        &options,
    )
}

#[test]
fn every_truncation_of_a_dng_is_handled() {
    for big_endian in [false, true] {
        let dng = small_dng(big_endian);
        for len in 0..=dng.len() {
            parse_everything(&dng[..len]);
        }
        // The complete file still works after all that.
        assert!(raw_preview(&dng).is_some());
    }
}

#[test]
fn every_truncation_of_a_jpeg_is_handled() {
    for big_endian in [false, true] {
        let jpeg = small_jpeg(big_endian);
        for len in 0..=jpeg.len() {
            parse_everything(&jpeg[..len]);
        }
        // Decoding is slower; sample the truncations.
        for len in (0..=jpeg.len()).step_by(97) {
            render_everything(&jpeg[..len], FileFormat::Jpeg);
        }
    }
}

/// Copies of `original` with 1..=8 random bytes replaced; half the time the damage is kept
/// to the first `hot` bytes, where the structure lives.
fn corrupted(original: &[u8], hot: usize, rng: &mut XorShift) -> Vec<u8> {
    let mut bytes = original.to_vec();
    let region = if rng.next().is_multiple_of(2) {
        hot.min(bytes.len())
    } else {
        bytes.len()
    };
    for _ in 0..1 + rng.below(8) {
        let at = rng.below(region);
        bytes[at] = match rng.below(4) {
            0 => 0x00,
            1 => 0xFF,
            _ => rng.next() as u8,
        };
    }
    bytes
}

#[test]
fn random_corruption_of_a_dng_is_handled() {
    let mut rng = XorShift(0x9E37_79B9_7F4A_7C15);
    for big_endian in [false, true] {
        let dng = small_dng(big_endian);
        for i in 0..2500 {
            let bytes = corrupted(&dng, 2048, &mut rng);
            parse_everything(&bytes);
            if i % 25 == 0 {
                render_everything(&bytes, FileFormat::Dng);
            }
        }
    }
}

#[test]
fn random_corruption_of_a_jpeg_is_handled() {
    let mut rng = XorShift(0xD1B5_4A32_D192_ED03);
    for big_endian in [false, true] {
        let jpeg = small_jpeg(big_endian);
        let header_len = jpeg.windows(2).position(|w| w == [0xFF, 0xDA]).unwrap();
        for i in 0..2500 {
            let bytes = corrupted(&jpeg, header_len, &mut rng);
            parse_everything(&bytes);
            if i % 25 == 0 {
                render_everything(&bytes, FileFormat::Jpeg);
            }
        }
    }
}

/// (tag, type, count, value or offset)
type RawEntry = (u16, u16, u32, u32);
/// (offset, entries, next IFD offset)
type RawIfd = (usize, Vec<RawEntry>, u32);

/// A little-endian TIFF from raw IFD tables.
fn handmade_tiff(len: usize, ifds: &[RawIfd]) -> Vec<u8> {
    let mut v = vec![0u8; len];
    v[..4].copy_from_slice(b"II*\0");
    v[4..8].copy_from_slice(&(ifds[0].0 as u32).to_le_bytes());
    for (offset, entries, next) in ifds {
        let mut p = *offset;
        v[p..p + 2].copy_from_slice(&(entries.len() as u16).to_le_bytes());
        p += 2;
        for &(tag, typ, count, value) in entries {
            v[p..p + 2].copy_from_slice(&tag.to_le_bytes());
            v[p + 2..p + 4].copy_from_slice(&typ.to_le_bytes());
            v[p + 4..p + 8].copy_from_slice(&count.to_le_bytes());
            v[p + 8..p + 12].copy_from_slice(&value.to_le_bytes());
            p += 12;
        }
        v[p..p + 4].copy_from_slice(&next.to_le_bytes());
    }
    v
}

#[test]
fn cyclic_and_deeply_nested_ifds_terminate() {
    // IFD0 links to itself as next IFD, SubIFD and EXIF IFD.
    let cyclic = handmade_tiff(
        256,
        &[(
            8,
            vec![(0x014A, 4, 1, 8), (0x8769, 4, 1, 8), (0x0112, 3, 1, 6)],
            8,
        )],
    );
    parse_everything(&cyclic);
    assert_eq!(orientation_of(&cyclic), Some(6));

    // A chain of SubIFDs, each pointing at the next, far deeper than any real file.
    let mut ifds = Vec::new();
    for i in 0..200usize {
        let offset = 8 + i * 32;
        let child = (8 + (i + 1) * 32) as u32;
        ifds.push((offset, vec![(0x014A, 4, 1, child)], child));
    }
    let deep = handmade_tiff(8 + 201 * 32, &ifds);
    let start = Instant::now();
    parse_everything(&deep);
    assert!(start.elapsed() < Duration::from_secs(2));

    // Two IFDs pointing at each other through SubIFDs arrays.
    let ping_pong = handmade_tiff(
        256,
        &[
            (8, vec![(0x014A, 4, 2, 100)], 60),
            (60, vec![(0x014A, 4, 1, 8)], 8),
        ],
    );
    parse_everything(&ping_pong);
}

#[test]
fn absurd_counts_and_offsets_are_rejected() {
    let max = u32::MAX;
    let tiff = handmade_tiff(
        256,
        &[(
            8,
            vec![
                (0x00FE, 4, 1, 1),
                (0x0100, 4, 1, max),
                (0x0101, 4, 1, max),
                (0x0103, 3, 1, 7),
                (0x010F, 2, max, 16),
                (0x0111, 4, 1, max - 3),
                (0x0117, 4, 1, max),
                (0x014A, 4, max, max - 1),
                (0x0201, 4, 1, 200),
                (0x0202, 4, 1, max),
                (0x8769, 4, 1, max),
            ],
            max,
        )],
    );
    parse_everything(&tiff);
    let (locations, _) = locate_previews(&tiff);
    assert!(locations
        .iter()
        .all(|l| l.offset.checked_add(l.length).is_some()));
    assert_eq!(raw_preview(&tiff), None);
    assert_eq!(embedded_thumbnail(&tiff), None);
}

#[test]
fn jpegs_made_of_traps_are_bounded() {
    // Thousands of empty segments before anything useful.
    let mut tiny_segments = vec![0xFF, 0xD8];
    for _ in 0..50_000 {
        tiny_segments.extend_from_slice(&[0xFF, 0xE5, 0x00, 0x02]);
    }
    tiny_segments.extend_from_slice(&[0xFF, 0xD9]);
    // Segment lengths below the minimum, an APP1 too short for its header, endless fill bytes.
    let bad_length = vec![0xFF, 0xD8, 0xFF, 0xE1, 0x00, 0x01, 0xFF, 0xD9];
    let short_app1 = vec![
        0xFF, 0xD8, 0xFF, 0xE1, 0x00, 0x05, b'E', b'x', b'i', 0xFF, 0xD9,
    ];
    let mut fill = vec![0xFF, 0xD8];
    fill.extend(std::iter::repeat_n(0xFF, 100_000));
    // An SOI signature on every third byte, the worst case for the preview scan.
    let soi_storm: Vec<u8> = std::iter::repeat_n([0xFF, 0xD8, 0xFF], 300_000)
        .flatten()
        .collect();
    // Hundreds of tiny valid-looking streams with a decodable frame header but no data.
    let mut fake_streams = Vec::new();
    for _ in 0..2000 {
        fake_streams.extend_from_slice(&[0xFF, 0xD8, 0xFF, 0xDB, 0x00, 0x43, 0x00]);
        fake_streams.extend_from_slice(&[1u8; 64]);
        fake_streams.extend_from_slice(&[
            0xFF, 0xC0, 0x00, 0x11, 0x08, 0x00, 0x10, 0x00, 0x10, 0x03, 1, 0x11, 0, 2, 0x11, 1, 3,
            0x11, 1,
        ]);
        fake_streams.extend_from_slice(&[
            0xFF, 0xDA, 0x00, 0x0C, 0x03, 1, 0, 2, 0x11, 3, 0x11, 0, 63, 0,
        ]);
        fake_streams.extend_from_slice(&[0x12, 0x34, 0xFF, 0xD9]);
    }
    for (name, bytes) in [
        ("tiny segments", tiny_segments),
        ("bad length", bad_length),
        ("short APP1", short_app1),
        ("fill bytes", fill),
        ("SOI storm", soi_storm),
        ("fake streams", fake_streams),
    ] {
        let start = Instant::now();
        parse_everything(&bytes);
        let _ = render_jpeg(&bytes, 1, 64, 80);
        let _ = crop_image(
            &bytes,
            FileFormat::Jpeg,
            &CropParams {
                rect: NormRect::FULL,
                rotate_quarter_turns: 0,
                flip_horizontal: false,
                quality: 80,
            },
        );
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "{name} took {:?}",
            start.elapsed()
        );
    }
}

#[test]
fn exif_values_pointing_outside_the_segment_are_skipped() {
    let jpeg = synthetic_jpeg(64, 48, 4, &FixtureExif::default());
    let mut damaged = jpeg.clone();
    // Shrink the APP1 length so the TIFF block ends right after IFD0's table: the values the
    // entries point at now lie "beyond the buffer" of the segment.
    let tiff_start = 12;
    let ifd0 = tiff_start + 8;
    let entries = usize::from(u16::from_le_bytes([jpeg[ifd0], jpeg[ifd0 + 1]]));
    let tiff_len = 8 + 2 + entries * 12 + 4;
    let new_len = u16::try_from(2 + 6 + tiff_len).unwrap();
    damaged[4..6].copy_from_slice(&new_len.to_be_bytes());
    let s = exif_summary(&damaged[..tiff_start + tiff_len]).unwrap();
    assert_eq!(s.make, None);
    assert_eq!(s.orientation, Some(1));
}
