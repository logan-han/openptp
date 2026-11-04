//! The built-in demo camera (`MockCamera::open_demo`).

use std::fs;
use std::time::{Duration, Instant};

use grab_core::camera::mock::{MockCamera, MockOptions};
use grab_core::camera::Camera;
use grab_core::catalog::build_items;
use grab_core::model::{CatalogOptions, FileFormat, ItemKind, StorageKind};
use grab_core::ErrorKind;

#[tokio::test]
async fn open_demo_reuses_existing_content_with_demo_latency() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = tmp.path().join("Internal memory/DCIM/100RICOH");
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("R0000001.JPG"), b"already here").unwrap();

    let cam = MockCamera::open_demo(tmp.path()).unwrap();
    assert_eq!(cam.options().latency, MockOptions::demo().latency);
    assert!(
        cam.options().latency >= Duration::from_millis(10),
        "the demo feels like a camera"
    );
    assert_eq!(cam.summary(), MockOptions::demo().summary());
    assert_eq!(cam.summary().model, MockOptions::default().model);

    let started = Instant::now();
    let details = cam.details().await.unwrap();
    assert!(started.elapsed() >= cam.options().latency);
    assert_eq!(details.storages.len(), 1);
    let files = cam
        .list_files(details.storages[0].id, &|_| {})
        .await
        .unwrap();
    assert_eq!(files.len(), 1, "existing content is served as is");
    assert_eq!(
        fs::read(folder.join("R0000001.JPG")).unwrap(),
        b"already here"
    );
}

#[test]
fn open_demo_on_a_file_fails_clearly() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("not-a-folder");
    fs::write(&file, b"x").unwrap();
    let err = MockCamera::open_demo(&file).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Io);
    assert_eq!(
        err.message,
        "Couldn't create the folder for the demo camera."
    );
}

#[tokio::test]
#[ignore = "needs imaging (merge)"]
async fn open_demo_generates_a_realistic_camera() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("demo");
    let cam = MockCamera::open_demo(&dir).unwrap();

    let details = cam.details().await.unwrap();
    let storages: Vec<(&str, StorageKind)> = details
        .storages
        .iter()
        .map(|s| (s.label.as_str(), s.kind))
        .collect();
    assert_eq!(
        storages,
        vec![
            ("Internal memory", StorageKind::Internal),
            ("SD card", StorageKind::Removable)
        ]
    );

    let mut files = Vec::new();
    for storage in &details.storages {
        files.extend(cam.list_files(storage.id, &|_| {}).await.unwrap());
    }
    assert_eq!(files.len(), 30);
    assert!(files.iter().any(|f| f.protected));
    assert_eq!(
        files
            .iter()
            .filter(|f| f.format == FileFormat::Video)
            .count(),
        1
    );

    let items = build_items(
        &files,
        CatalogOptions {
            pair_raw_jpeg: true,
        },
    );
    assert_eq!(items.len(), 25);
    assert_eq!(
        items
            .iter()
            .filter(|i| i.kind == ItemKind::Photo && i.has_raw && i.has_jpeg)
            .count(),
        5
    );

    // The camera serves real pictures: an EXIF thumbnail, and a header that decodes.
    let jpeg = cam
        .handle_of("Internal memory/DCIM/100RICOH/R0001001.JPG")
        .unwrap();
    let thumb = cam
        .camera_thumbnail(jpeg)
        .await
        .unwrap()
        .expect("camera thumbnail");
    assert!(thumb.starts_with(&[0xFF, 0xD8]));
    let head = cam.read_range(jpeg, 0, 128 * 1024).await.unwrap();
    let exif = grab_core::imaging::exif_summary(&head).expect("EXIF in the first 128 KiB");
    assert_eq!(exif.model.as_deref(), Some("RICOH GR IV"));
    assert_eq!(exif.orientation.unwrap_or(1), 1, "landscape shot");

    let portrait = cam
        .handle_of("Internal memory/DCIM/100RICOH/R0001006.JPG")
        .unwrap();
    let head = cam.read_range(portrait, 0, 128 * 1024).await.unwrap();
    assert_eq!(grab_core::imaging::orientation_of(&head), Some(6));

    // A second open finds the content and doesn't regenerate it.
    let before = fs::metadata(dir.join("Internal memory/DCIM/100RICOH/R0001001.JPG"))
        .unwrap()
        .modified()
        .unwrap();
    let again = MockCamera::open_demo(&dir).unwrap();
    let after = fs::metadata(dir.join("Internal memory/DCIM/100RICOH/R0001001.JPG"))
        .unwrap()
        .modified()
        .unwrap();
    assert_eq!(before, after);
    assert_eq!(again.files().len(), 30);
}
