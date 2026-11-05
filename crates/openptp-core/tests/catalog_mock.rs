//! The catalogue built from a real MockCamera listing: what the app does on connect.

use std::path::Path;

use chrono::TimeZone;
use openptp_core::camera::mock::{MockCamera, MockOptions};
use openptp_core::camera::Camera;
use openptp_core::catalog::{build_items, item_id};
use openptp_core::model::{CameraFile, CatalogOptions, ItemKind};

/// (path, capture time as hours past 2026-11-01 00:00 local)
const LAYOUT: &[(&str, u32)] = &[
    ("Internal memory/DCIM/100MEDIA/IMG_0001.JPG", 9),
    ("Internal memory/DCIM/100MEDIA/IMG_0001.DNG", 9),
    ("Internal memory/DCIM/100MEDIA/IMG_0002.JPG", 10),
    ("Internal memory/DCIM/100MEDIA/img_0003.dng", 11),
    ("Internal memory/DCIM/100MEDIA/IMG_0003.JPG", 11),
    ("Internal memory/DCIM/100MEDIA/IMG_0004.MOV", 12),
    ("Internal memory/DCIM/100MEDIA/IMG_0004.JPG", 12),
    ("Internal memory/DCIM/101MEDIA/IMG_0001.DNG", 13),
    ("SD card/DCIM/100MEDIA/IMG_0001.JPG", 14),
];

fn camera(root: &Path) -> MockCamera {
    let cam = MockCamera::create(
        root,
        LAYOUT.iter().map(|(path, _)| (*path, path.as_bytes())),
        MockOptions::default(),
    )
    .unwrap();
    for (path, hours) in LAYOUT {
        let when = chrono::Local
            .with_ymd_and_hms(2026, 11, 1, *hours, 0, 0)
            .earliest()
            .unwrap();
        filetime::set_file_mtime(
            root.join(path),
            filetime::FileTime::from_system_time(when.into()),
        )
        .unwrap();
    }
    cam
}

async fn all_files(cam: &MockCamera) -> Vec<CameraFile> {
    let mut files = Vec::new();
    for storage in cam.details().await.unwrap().storages {
        files.extend(cam.list_files(storage.id, &|_| {}).await.unwrap());
    }
    files
}

fn shape(cam: &MockCamera, items: &[openptp_core::model::PhotoItem]) -> Vec<Vec<String>> {
    items
        .iter()
        .map(|item| {
            item.files
                .iter()
                .map(|f| {
                    cam.path_of(f.handle)
                        .unwrap()
                        .strip_prefix(cam.root())
                        .unwrap()
                        .to_string_lossy()
                        .into_owned()
                })
                .collect()
        })
        .collect()
}

#[tokio::test]
async fn pairs_raw_and_jpeg_from_a_camera_listing() {
    let tmp = tempfile::tempdir().unwrap();
    let cam = camera(tmp.path());
    let files = all_files(&cam).await;
    let items = build_items(
        &files,
        CatalogOptions {
            pair_raw_jpeg: true,
        },
    );

    assert_eq!(
        shape(&cam, &items),
        vec![
            vec!["SD card/DCIM/100MEDIA/IMG_0001.JPG"],
            vec!["Internal memory/DCIM/101MEDIA/IMG_0001.DNG"],
            vec!["Internal memory/DCIM/100MEDIA/IMG_0004.MOV"],
            vec!["Internal memory/DCIM/100MEDIA/IMG_0004.JPG"],
            vec![
                "Internal memory/DCIM/100MEDIA/IMG_0003.JPG",
                "Internal memory/DCIM/100MEDIA/img_0003.dng"
            ],
            vec!["Internal memory/DCIM/100MEDIA/IMG_0002.JPG"],
            vec![
                "Internal memory/DCIM/100MEDIA/IMG_0001.JPG",
                "Internal memory/DCIM/100MEDIA/IMG_0001.DNG"
            ],
        ]
    );
    let movie = &items[2];
    assert_eq!(movie.kind, ItemKind::Video);
    let pair = &items[6];
    assert_eq!(pair.id, item_id(pair.storage_id, pair.primary));
    assert_eq!(pair.captured_at.as_deref(), Some("2026-11-01T09:00:00"));
    assert_eq!(
        pair.total_size,
        pair.files.iter().map(|f| f.size).sum::<u64>()
    );
    assert!(pair.has_raw && pair.has_jpeg);
    assert_eq!(
        pair.files[0].parent,
        cam.handle_of("Internal memory/DCIM/100MEDIA").unwrap()
    );
}

#[tokio::test]
async fn without_pairing_every_camera_file_is_an_item() {
    let tmp = tempfile::tempdir().unwrap();
    let cam = camera(tmp.path());
    let files = all_files(&cam).await;
    let items = build_items(
        &files,
        CatalogOptions {
            pair_raw_jpeg: false,
        },
    );
    assert_eq!(items.len(), LAYOUT.len());
    assert!(items
        .iter()
        .all(|i| i.files.len() == 1 && i.primary == i.files[0].handle));
}

#[tokio::test]
async fn deleting_a_file_splits_its_pair() {
    let tmp = tempfile::tempdir().unwrap();
    let cam = camera(tmp.path());
    let jpeg = cam
        .handle_of("Internal memory/DCIM/100MEDIA/IMG_0001.JPG")
        .unwrap();
    cam.delete(&cam.file(jpeg).unwrap()).await.unwrap();

    let items = build_items(
        &all_files(&cam).await,
        CatalogOptions {
            pair_raw_jpeg: true,
        },
    );
    let dng_handle = cam
        .handle_of("Internal memory/DCIM/100MEDIA/IMG_0001.DNG")
        .unwrap();
    let internal = cam.file(dng_handle).unwrap().storage_id;
    let same_shot: Vec<_> = items
        .iter()
        .filter(|i| {
            i.storage_id == internal && i.folder == "DCIM/100MEDIA" && i.base_name == "IMG_0001"
        })
        .collect();
    assert_eq!(same_shot.len(), 1);
    let dng = same_shot[0];
    assert_eq!(dng.files.len(), 1);
    assert!(dng.has_raw && !dng.has_jpeg);
    assert_eq!(dng.primary, dng_handle);
    assert_eq!(
        items.len(),
        LAYOUT.len() - 2,
        "one file deleted, one pair left"
    );
}
