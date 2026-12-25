//! RAW files other than DNG: finding the preview from the start of the file and in all of it, which
//! way up it goes, EXIF, thumbnails and crops, for every kind that keeps them in its own way.

mod imaging_support;

use imaging_support::XorShift;
use openptp_core::imaging::fixtures::{synthetic_raw, FixtureExif, RawKind};
use openptp_core::imaging::{
    crop_image, crop_source_size, embedded_thumbnail, exif_summary, locate_previews,
    orientation_of, raw_preview, CropParams,
};
use openptp_core::model::{FileFormat, NormRect};

const HEAD: usize = 256 * 1024;

fn exif(orientation: u16) -> FixtureExif {
    FixtureExif {
        orientation,
        ..FixtureExif::default()
    }
}

#[test]
fn the_start_of_the_file_says_where_the_preview_is_and_how_it_goes() {
    for kind in RawKind::ALL {
        for orientation in [1, 6, 8] {
            let raw = synthetic_raw(kind, 2400, 1600, 5, &exif(orientation));
            let head = &raw.file[..HEAD];
            let (previews, way_up) = locate_previews(head);
            let largest = previews
                .first()
                .unwrap_or_else(|| panic!("{kind:?}: nothing located"));
            let start = usize::try_from(largest.offset).unwrap();
            let end = start + usize::try_from(largest.length).unwrap();
            assert_eq!(raw.file[start..end], raw.preview, "{kind:?}");
            assert!(end > HEAD, "{kind:?}: the preview must not fit in the head");
            assert_eq!(way_up, Some(orientation), "{kind:?}");
            assert_eq!(orientation_of(head), Some(orientation), "{kind:?}");
            // The whole file gives the same.
            let found = raw_preview(&raw.file).unwrap();
            assert_eq!(found.jpeg, raw.preview, "{kind:?}");
            assert_eq!(
                (found.width, found.height, found.orientation),
                (2400, 1600, orientation),
                "{kind:?}"
            );
        }
    }
}

#[test]
fn exposure_details_come_from_wherever_the_file_keeps_them() {
    for kind in RawKind::ALL {
        let raw = synthetic_raw(kind, 1200, 800, 5, &exif(6));
        let s = exif_summary(&raw.file[..raw.file.len().min(HEAD)])
            .unwrap_or_else(|| panic!("{kind:?}: no EXIF"));
        assert_eq!(s.make.as_deref(), Some("OpenPTP"), "{kind:?}");
        assert_eq!(s.model.as_deref(), Some("Fixture Camera"), "{kind:?}");
        assert_eq!(s.exposure_time.as_deref(), Some("1/250"), "{kind:?}");
        assert_eq!((s.f_number, s.iso), (Some(2.8), Some(200)), "{kind:?}");
        assert_eq!(s.focal_length_35mm, Some(28), "{kind:?}");
        assert_eq!(
            s.captured_at.as_deref(),
            Some("2026-11-01T09:30:00"),
            "{kind:?}"
        );
        assert_eq!(s.orientation, Some(6), "{kind:?}");
        let size = s.width.zip(s.height);
        match kind {
            // Only the preview's size is known, and that isn't the picture's.
            RawKind::Raf | RawKind::Rw2 => assert_eq!(size, None, "{kind:?}"),
            RawKind::Orf => assert_eq!(size, Some((5240, 3912))),
            RawKind::Cr2 | RawKind::Cr3 | RawKind::Nef => {
                assert_eq!(size, Some((1200, 800)), "{kind:?}")
            }
        }
    }
}

#[test]
fn every_kind_has_a_thumbnail_for_the_grid() {
    for kind in RawKind::ALL {
        let raw = synthetic_raw(kind, 600, 400, 5, &exif(1));
        let head = &raw.file[..raw.file.len().min(HEAD)];
        let thumb = embedded_thumbnail(head).unwrap_or_else(|| panic!("{kind:?}: no thumbnail"));
        let img = image::load_from_memory(&thumb).unwrap();
        assert!(img.width() > img.height(), "{kind:?}: as stored");
        assert!(thumb.len() <= raw.preview.len(), "{kind:?}");
    }
}

#[test]
fn crops_are_cut_from_the_upright_preview() {
    for kind in RawKind::ALL {
        let raw = synthetic_raw(kind, 1200, 800, 5, &exif(6));
        let params = CropParams {
            rect: NormRect {
                x: 0.0,
                y: 0.0,
                width: 1.0,
                height: 0.5,
            },
            rotate_quarter_turns: 0,
            flip_horizontal: false,
            quality: 90,
        };
        let crop = crop_image(&raw.file, FileFormat::Raw, &params).unwrap();
        assert_eq!((crop.width, crop.height), (800, 600), "{kind:?}");
        let s = exif_summary(&crop.jpeg).unwrap();
        assert_eq!(s.model.as_deref(), Some("Fixture Camera"), "{kind:?}");
        assert_eq!(s.exposure_time.as_deref(), Some("1/250"), "{kind:?}");
        assert_eq!(s.orientation, Some(1), "{kind:?}: the pixels are upright");
        assert_eq!((s.width, s.height), (Some(800), Some(600)), "{kind:?}");
        if kind != RawKind::Nef {
            // A NEF's previews carry no size, and this one starts beyond the head.
            assert_eq!(
                crop_source_size(&raw.file, FileFormat::Raw),
                Some((800, 1200)),
                "{kind:?}"
            );
        }
    }
}

#[test]
fn raw_data_that_is_a_jpeg_stream_is_never_taken_for_the_preview() {
    let raw = synthetic_raw(RawKind::Cr2, 1200, 800, 5, &exif(1));
    let (previews, _) = locate_previews(&raw.file);
    assert!(previews.iter().all(|p| p.width <= 1200), "{previews:?}");
}

#[test]
fn a_preview_in_reach_says_its_own_size() {
    // A CR2 whose tags give the RAW's size for the preview.
    let raw = synthetic_raw(RawKind::Cr2, 300, 200, 5, &exif(1));
    let mut file = raw.file.clone();
    let ifd0 = 8;
    for (entry, size) in [(0, 6000u32), (1, 4000)] {
        let at = ifd0 + 2 + entry * 12;
        let tag = u16::from_le_bytes([file[at], file[at + 1]]);
        assert_eq!(tag, 0x0100 + entry as u16);
        file[at + 8..at + 12].copy_from_slice(&size.to_le_bytes());
    }
    let (previews, _) = locate_previews(&file);
    assert_eq!((previews[0].width, previews[0].height), (300, 200));
    assert_eq!(
        crop_source_size(&file, FileFormat::Raw),
        Some((300, 200)),
        "what a crop is cut from"
    );
}

#[test]
fn a_file_that_says_nothing_is_searched() {
    // Something else entirely, with a JPEG in the middle.
    let preview = synthetic_raw(RawKind::Raf, 400, 300, 5, &exif(6)).preview;
    let mut file = b"SOMETHINGELSE".to_vec();
    file.extend_from_slice(&[7; 5000]);
    file.extend_from_slice(&preview);
    file.extend_from_slice(&[7; 5000]);
    assert_eq!(locate_previews(&file), (Vec::new(), None));
    let found = raw_preview(&file).unwrap();
    assert_eq!(found.jpeg, preview);
    assert_eq!(found.orientation, 6, "as the JPEG itself says");
}

/// Everything that reads a RAW file, on one input: it may find nothing, but must return cleanly.
fn read_everything(bytes: &[u8]) {
    let (previews, orientation) = locate_previews(bytes);
    assert!(orientation.is_none_or(|o| (1..=8).contains(&o)));
    assert!(previews
        .iter()
        .all(|p| p.length > 0 && p.offset.checked_add(p.length).is_some()));
    let _ = raw_preview(bytes);
    let _ = exif_summary(bytes);
    let _ = embedded_thumbnail(bytes);
    let _ = crop_source_size(bytes, FileFormat::Raw);
}

#[test]
fn damaged_files_are_handled() {
    let mut rng = XorShift(0x0BAD_F00D);
    for kind in RawKind::ALL {
        let raw = synthetic_raw(kind, 48, 32, 5, &exif(6));
        // Cut short at every place the structures are, then at some of the rest.
        let dense = raw.file.len().min(3000);
        for len in (0..dense).chain((dense..raw.file.len()).step_by(997)) {
            read_everything(&raw.file[..len]);
        }
        // Bytes changed at random, most of them among the structures.
        for _ in 0..400 {
            let mut bytes = raw.file.clone();
            for _ in 0..1 + rng.below(6) {
                let at = rng.below(dense);
                bytes[at] = rng.next() as u8;
            }
            read_everything(&bytes);
        }
    }
}
