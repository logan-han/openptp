//! MockCamera: opening a folder, storages, handles, listing, details, helpers and the
//! connection state.

use std::collections::HashSet;
use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::TimeZone;
use openptp_core::camera::mock::{MockCamera, MockOptions};
use openptp_core::camera::Camera;
use openptp_core::model::{CameraFile, CatalogProgress, FileFormat, StorageKind, DEMO_CAMERA_ID};
use openptp_core::{CancelToken, ErrorKind};

const INTERNAL: u32 = 0x0001_0001;
const SD: u32 = 0x0002_0001;

fn bytes(len: usize, seed: u8) -> Vec<u8> {
    (0..len)
        .map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed))
        .collect()
}

/// Two storages with nested folders, a RAW+JPEG pair, a video, a non-media file and a file
/// at a storage root.
fn sample(root: &Path, opts: MockOptions) -> MockCamera {
    MockCamera::create(
        root,
        [
            ("Internal memory/DCIM/100MEDIA/IMG_0001.JPG", bytes(1000, 1)),
            ("Internal memory/DCIM/100MEDIA/IMG_0001.DNG", bytes(3000, 2)),
            ("Internal memory/DCIM/100MEDIA/IMG_0002.MOV", bytes(500, 3)),
            ("Internal memory/DCIM/101MEDIA/IMG_0003.JPG", bytes(10, 4)),
            ("Internal memory/MISC/notes.txt", bytes(5, 5)),
            ("Internal memory/ROOT.JPG", bytes(7, 6)),
            ("SD card/DCIM/100MEDIA/IMG_0004.JPG", bytes(2000, 7)),
        ],
        opts,
    )
    .unwrap()
}

async fn list(cam: &MockCamera, storage: u32) -> Vec<CameraFile> {
    cam.list_files(storage, &|_| {}).await.unwrap()
}

fn by_name<'a>(files: &'a [CameraFile], name: &str) -> &'a CameraFile {
    files
        .iter()
        .find(|f| f.filename == name)
        .unwrap_or_else(|| panic!("{name} not listed"))
}

#[tokio::test]
async fn storages_are_the_sorted_sub_directories() {
    let tmp = tempfile::tempdir().unwrap();
    for dir in [
        "SD card",
        "Internal memory",
        "b-extra",
        ".hidden",
        "microsd",
    ] {
        fs::create_dir(tmp.path().join(dir)).unwrap();
    }
    fs::write(tmp.path().join("loose.JPG"), b"belongs to no storage").unwrap();
    fs::write(tmp.path().join("SD card/IMG_0001.JPG"), bytes(1234, 0)).unwrap();
    let cam = MockCamera::open(tmp.path(), MockOptions::default()).unwrap();

    let storages = cam.details().await.unwrap().storages;
    let summary: Vec<(u32, &str, StorageKind)> = storages
        .iter()
        .map(|s| (s.id, s.label.as_str(), s.kind))
        .collect();
    assert_eq!(
        summary,
        vec![
            (0x0001_0001, "Internal memory", StorageKind::Internal),
            (0x0002_0001, "SD card", StorageKind::Removable),
            (0x0003_0001, "b-extra", StorageKind::Internal),
            (0x0004_0001, "microsd", StorageKind::Removable),
        ]
    );
    for storage in &storages {
        assert!(storage.is_media);
        assert!(!storage.read_only);
        assert!(
            storage.capacity_bytes >= 32_000_000_000,
            "plausible capacity"
        );
    }
    let sd = &storages[1];
    assert_eq!(
        sd.capacity_bytes - sd.free_bytes,
        1234,
        "free space is capacity minus files"
    );
    assert_eq!(storages[0].free_bytes, storages[0].capacity_bytes);
    assert!(cam.files().iter().all(|f| f.filename != "loose.JPG"));
}

#[tokio::test]
async fn files_carry_folder_parent_format_and_size() {
    let tmp = tempfile::tempdir().unwrap();
    let cam = sample(tmp.path(), MockOptions::default());
    let files = list(&cam, INTERNAL).await;
    let names: HashSet<&str> = files.iter().map(|f| f.filename.as_str()).collect();
    assert_eq!(
        names,
        HashSet::from([
            "IMG_0001.JPG",
            "IMG_0001.DNG",
            "IMG_0002.MOV",
            "IMG_0003.JPG",
            "notes.txt",
            "ROOT.JPG"
        ])
    );

    let folder_100 = cam.handle_of("Internal memory/DCIM/100MEDIA").unwrap();
    let folder_101 = cam.handle_of("Internal memory/DCIM/101MEDIA").unwrap();
    let jpeg = by_name(&files, "IMG_0001.JPG");
    assert_eq!(jpeg.storage_id, INTERNAL);
    assert_eq!(jpeg.folder, "DCIM/100MEDIA");
    assert_eq!(jpeg.parent, folder_100);
    assert_eq!(jpeg.format, FileFormat::Jpeg);
    assert_eq!(jpeg.size, 1000);
    assert_eq!((jpeg.width, jpeg.height), (None, None));
    assert!(jpeg.has_thumbnail);
    assert!(!jpeg.protected);
    assert_eq!(
        Some(jpeg.handle),
        cam.handle_of("Internal memory/DCIM/100MEDIA/IMG_0001.JPG")
    );

    let dng = by_name(&files, "IMG_0001.DNG");
    assert_eq!(
        (dng.format, dng.size, dng.has_thumbnail),
        (FileFormat::Dng, 3000, true)
    );
    let mov = by_name(&files, "IMG_0002.MOV");
    assert_eq!((mov.format, mov.has_thumbnail), (FileFormat::Video, false));
    assert_eq!(by_name(&files, "IMG_0003.JPG").parent, folder_101);
    assert_eq!(by_name(&files, "IMG_0003.JPG").folder, "DCIM/101MEDIA");
    let notes = by_name(&files, "notes.txt");
    assert_eq!(
        (notes.format, notes.has_thumbnail, notes.folder.as_str()),
        (FileFormat::Other, false, "MISC")
    );
    let root_file = by_name(&files, "ROOT.JPG");
    assert_eq!(
        (root_file.parent, root_file.folder.as_str()),
        (0, ""),
        "storage root is parent 0"
    );

    let sd_files = list(&cam, SD).await;
    assert_eq!(sd_files.len(), 1);
    assert_eq!(sd_files[0].storage_id, SD);
    assert_eq!(
        sd_files[0].parent,
        cam.handle_of("SD card/DCIM/100MEDIA").unwrap()
    );
}

#[tokio::test]
async fn dot_files_and_dot_folders_are_ignored() {
    let tmp = tempfile::tempdir().unwrap();
    let cam = MockCamera::create(
        tmp.path(),
        [
            ("SD card/DCIM/100MEDIA/IMG_0001.JPG", b"jpeg".as_slice()),
            ("SD card/DCIM/100MEDIA/.DS_Store", b"finder"),
            ("SD card/DCIM/100MEDIA/._IMG_0001.JPG", b"resource fork"),
            ("SD card/.Trashes/501/IMG_0009.JPG", b"trash"),
            ("SD card/.hidden.JPG", b"hidden"),
        ],
        MockOptions::default(),
    )
    .unwrap();
    // The only storage, so it gets the first storage id.
    let files = list(&cam, 0x0001_0001).await;
    let names: Vec<&str> = files.iter().map(|f| f.filename.as_str()).collect();
    assert_eq!(names, vec!["IMG_0001.JPG"]);
    assert_eq!(cam.handle_of("SD card/.Trashes/501/IMG_0009.JPG"), None);
    assert_eq!(cam.handle_of("SD card/DCIM/100MEDIA/.DS_Store"), None);
}

#[cfg(unix)]
#[tokio::test]
async fn symlinked_storages_and_files_are_served_but_folder_links_are_not_followed() {
    use std::os::unix::fs::symlink;
    let tmp = tempfile::tempdir().unwrap();
    let photos = tmp.path().join("photos");
    fs::create_dir_all(photos.join("DCIM/100MEDIA")).unwrap();
    fs::write(photos.join("DCIM/100MEDIA/IMG_0001.JPG"), bytes(300, 1)).unwrap();
    fs::write(photos.join("elsewhere.JPG"), bytes(200, 2)).unwrap();
    // A loop back to the top of the storage must not be walked.
    symlink(&photos, photos.join("DCIM/100MEDIA/loop")).unwrap();
    symlink(
        photos.join("elsewhere.JPG"),
        photos.join("DCIM/100MEDIA/IMG_0002.JPG"),
    )
    .unwrap();
    symlink(
        tmp.path().join("missing.JPG"),
        photos.join("DCIM/100MEDIA/broken.JPG"),
    )
    .unwrap();

    let root = tmp.path().join("camera");
    fs::create_dir(&root).unwrap();
    symlink(&photos, root.join("SD card")).unwrap();
    let cam = MockCamera::open(&root, MockOptions::default()).unwrap();

    let files = list(&cam, 0x0001_0001).await;
    let mut names: Vec<&str> = files.iter().map(|f| f.filename.as_str()).collect();
    names.sort_unstable();
    assert_eq!(names, vec!["IMG_0001.JPG", "IMG_0002.JPG", "elsewhere.JPG"]);
    assert_eq!(
        by_name(&files, "IMG_0002.JPG").size,
        200,
        "a file link serves its target"
    );
    assert_eq!(cam.handle_of("SD card/DCIM/100MEDIA/loop"), None);
    let storages = cam.details().await.unwrap().storages;
    assert_eq!(storages[0].kind, StorageKind::Removable);
}

#[tokio::test]
async fn handles_are_unique_stable_and_repeatable() {
    let tmp = tempfile::tempdir().unwrap();
    let cam = sample(tmp.path(), MockOptions::default());
    let mut all = list(&cam, INTERNAL).await;
    all.extend(list(&cam, SD).await);
    let handles: HashSet<u32> = all.iter().map(|f| f.handle).collect();
    assert_eq!(
        handles.len(),
        all.len(),
        "file handles are unique across storages"
    );
    assert!(handles.iter().all(|&h| h != 0 && h != u32::MAX));
    let folders = [
        "Internal memory/DCIM",
        "Internal memory/DCIM/100MEDIA",
        "SD card/DCIM/100MEDIA",
    ];
    for folder in folders {
        let handle = cam.handle_of(folder).unwrap();
        assert!(!handles.contains(&handle), "folders have their own handles");
    }

    // Asking again, or opening the same tree again, gives the same handles.
    assert_eq!(list(&cam, INTERNAL).await, list(&cam, INTERNAL).await);
    let again = MockCamera::open(tmp.path(), MockOptions::default()).unwrap();
    for file in &all {
        let relative = Path::new(if file.storage_id == INTERNAL {
            "Internal memory"
        } else {
            "SD card"
        })
        .join(&file.folder)
        .join(&file.filename);
        assert_eq!(
            again.handle_of(&relative),
            Some(file.handle),
            "{}",
            relative.display()
        );
    }
}

#[test]
fn handle_of_normalises_paths_and_rejects_escapes() {
    let tmp = tempfile::tempdir().unwrap();
    let cam = sample(tmp.path(), MockOptions::default());
    let handle = cam
        .handle_of("Internal memory/DCIM/100MEDIA/IMG_0001.JPG")
        .unwrap();
    assert_eq!(
        cam.handle_of("./Internal memory//DCIM/./100MEDIA/IMG_0001.JPG"),
        Some(handle)
    );
    assert_eq!(
        cam.handle_of(Path::new("Internal memory").join("DCIM/100MEDIA/IMG_0001.JPG")),
        Some(handle)
    );
    assert_eq!(
        cam.handle_of("Internal memory/DCIM/../DCIM/100MEDIA/IMG_0001.JPG"),
        None
    );
    assert_eq!(
        cam.handle_of(
            tmp.path()
                .join("Internal memory/DCIM/100MEDIA/IMG_0001.JPG")
        ),
        None
    );
    assert_eq!(
        cam.handle_of("Internal memory"),
        None,
        "a storage is not an object"
    );
    assert_eq!(
        cam.handle_of("Internal memory/DCIM/100MEDIA/img_0001.jpg"),
        None,
        "names are exact"
    );
    assert_eq!(cam.handle_of(""), None);
    assert_eq!(
        cam.path_of(handle),
        Some(
            tmp.path()
                .join("Internal memory/DCIM/100MEDIA/IMG_0001.JPG")
        )
    );
    assert_eq!(cam.path_of(9999), None);
}

#[tokio::test]
async fn dates_come_from_the_modification_time_in_local_time() {
    let tmp = tempfile::tempdir().unwrap();
    let cam = sample(tmp.path(), MockOptions::default());
    let handle = cam
        .handle_of("Internal memory/DCIM/100MEDIA/IMG_0001.JPG")
        .unwrap();
    let local = chrono::Local
        .with_ymd_and_hms(2026, 11, 2, 18, 31, 45)
        .earliest()
        .unwrap();
    filetime::set_file_mtime(
        cam.path_of(handle).unwrap(),
        filetime::FileTime::from_system_time(local.into()),
    )
    .unwrap();

    let files = list(&cam, INTERNAL).await;
    let file = files.iter().find(|f| f.handle == handle).unwrap();
    assert_eq!(file.captured_at.as_deref(), Some("2026-11-02T18:31:45"));
    assert_eq!(file.modified_at.as_deref(), Some("2026-11-02T18:31:45"));
    for other in &files {
        let date = other.captured_at.as_deref().unwrap();
        assert_eq!(date.len(), 19, "YYYY-MM-DDTHH:MM:SS: {date}");
        assert_eq!(&date[10..11], "T");
    }
}

#[tokio::test]
async fn read_only_files_are_protected() {
    let tmp = tempfile::tempdir().unwrap();
    let cam = sample(tmp.path(), MockOptions::default());
    let handle = cam
        .handle_of("Internal memory/DCIM/100MEDIA/IMG_0001.JPG")
        .unwrap();
    let path = cam.path_of(handle).unwrap();
    let mut perms = fs::metadata(&path).unwrap().permissions();
    perms.set_readonly(true);
    fs::set_permissions(&path, perms).unwrap();

    let protected: Vec<u32> = list(&cam, INTERNAL)
        .await
        .iter()
        .filter(|f| f.protected)
        .map(|f| f.handle)
        .collect();
    assert_eq!(protected, vec![handle]);

    cam.set_protected(handle, false).unwrap();
    assert!(!cam.file(handle).unwrap().protected);
    assert!(!fs::metadata(&path).unwrap().permissions().readonly());
    cam.set_protected(handle, true).unwrap();
    assert!(cam.file(handle).unwrap().protected);
    let folder = cam.handle_of("Internal memory/DCIM").unwrap();
    assert_eq!(
        cam.set_protected(folder, true).unwrap_err().kind,
        ErrorKind::InvalidInput
    );
    assert_eq!(
        cam.set_protected(4242, true).unwrap_err().kind,
        ErrorKind::NotFound
    );
}

#[test]
fn opening_a_missing_or_wrong_root_fails_clearly() {
    let tmp = tempfile::tempdir().unwrap();
    let err = MockCamera::open(&tmp.path().join("nope"), MockOptions::default()).unwrap_err();
    assert_eq!(err.kind, ErrorKind::NotFound);
    assert_eq!(err.message, "The demo camera's folder couldn't be found.");
    assert!(err.detail.unwrap().contains("nope"));

    let file = tmp.path().join("file");
    fs::write(&file, b"x").unwrap();
    let err = MockCamera::open(&file, MockOptions::default()).unwrap_err();
    assert_eq!(err.kind, ErrorKind::InvalidInput);
}

#[tokio::test]
async fn an_empty_root_is_a_camera_without_storages() {
    let tmp = tempfile::tempdir().unwrap();
    let cam = MockCamera::create(
        tmp.path().join("cam").as_path(),
        Vec::<(&str, &[u8])>::new(),
        MockOptions::default(),
    )
    .unwrap();
    assert!(cam.details().await.unwrap().storages.is_empty());
    assert!(cam.files().is_empty());
    let err = cam.list_files(INTERNAL, &|_| {}).await.unwrap_err();
    assert_eq!(err.kind, ErrorKind::NotFound);
    assert_eq!(
        err.message,
        "This storage is no longer available on the camera."
    );
}

#[tokio::test]
async fn unknown_storages_are_not_found() {
    let tmp = tempfile::tempdir().unwrap();
    let cam = sample(tmp.path(), MockOptions::default());
    let err = cam.list_files(0x0009_0001, &|_| {}).await.unwrap_err();
    assert_eq!(err.kind, ErrorKind::NotFound);
    assert!(err.detail.unwrap().contains("0x00090001"));
}

#[tokio::test]
async fn progress_is_reported_for_every_folder() {
    let tmp = tempfile::tempdir().unwrap();
    let cam = sample(tmp.path(), MockOptions::default());
    let events: Mutex<Vec<CatalogProgress>> = Mutex::new(Vec::new());
    let files = cam
        .list_files(INTERNAL, &|p| events.lock().unwrap().push(p))
        .await
        .unwrap();
    let events = events.into_inner().unwrap();

    // Newest (highest handle) first, as on a camera.
    let folders: Vec<&str> = events
        .iter()
        .filter_map(|e| e.current_folder.as_deref())
        .collect();
    assert_eq!(
        folders,
        vec!["MISC", "DCIM/101MEDIA", "DCIM/100MEDIA", "DCIM"]
    );
    assert!(events.iter().all(|e| e.storage_id == INTERNAL));
    assert!(events
        .iter()
        .all(|e| e.total == Some(files.len() as u32 + 4)));
    assert!(events
        .windows(2)
        .all(|w| w[0].scanned <= w[1].scanned && w[0].folders_scanned <= w[1].folders_scanned));
    let last = events.last().unwrap();
    assert_eq!(last.current_folder, None);
    assert_eq!(last.folders_scanned, 4);
    assert_eq!(
        last.scanned as usize,
        files.len() + 4,
        "files and folders are counted"
    );
}

#[tokio::test]
async fn summary_and_cache_key_come_from_the_options() {
    let tmp = tempfile::tempdir().unwrap();
    let opts = MockOptions {
        model: "Test Camera".into(),
        serial: "AB/CD 01".into(),
        ..MockOptions::default()
    };
    let cam = sample(tmp.path(), opts);
    let summary = cam.summary();
    assert_eq!(summary.id, DEMO_CAMERA_ID);
    assert_eq!(summary.model, "Test Camera");
    assert_eq!(summary.serial.as_deref(), Some("AB/CD 01"));
    assert!(summary.is_demo);
    assert_eq!((summary.vendor_id, summary.product_id), (0, 0));
    assert_eq!(summary.usb_speed, None);
    assert!(!summary.slow_link);
    assert_eq!(
        cam.cache_key(),
        "demo-AB_CD_01",
        "no path separators in cache keys"
    );
    assert_eq!(cam.details().await.unwrap().summary, summary);
    assert_eq!(
        MockOptions::default().summary().model,
        "OpenPTP Demo Camera"
    );

    let no_serial = sample(
        &tmp.path().join("other"),
        MockOptions {
            serial: String::new(),
            ..MockOptions::default()
        },
    );
    assert_eq!(no_serial.summary().serial, None);
    assert_eq!(no_serial.cache_key(), "demo");
    assert_eq!(
        sample(&tmp.path().join("third"), MockOptions::default()).cache_key(),
        "demo-DEMO0001"
    );
}

#[tokio::test]
async fn capabilities_follow_the_options() {
    let tmp = tempfile::tempdir().unwrap();
    let details = sample(tmp.path(), MockOptions::default())
        .details()
        .await
        .unwrap();
    let caps = &details.capabilities;
    assert!(caps.can_delete && caps.can_partial_read && caps.can_thumbnail);
    assert!(!caps.can_upload);
    for op in [
        "0x1001", "0x1002", "0x1007", "0x1008", "0x1009", "0x100A", "0x100B", "0x1014", "0x1015",
        "0x101B",
    ] {
        assert!(
            caps.supported_operations.iter().any(|o| o == op),
            "{op} listed"
        );
    }
    let mut sorted = caps.supported_operations.clone();
    sorted.sort();
    assert_eq!(sorted, caps.supported_operations);
    assert_eq!(details.battery_percent, Some(76));
    assert!(details.firmware.is_some());
    assert_eq!(details.session, 0);

    let limited = MockOptions {
        can_delete: false,
        can_thumbnail: false,
        can_partial_read: false,
        battery_percent: None,
        ..MockOptions::default()
    };
    let details = sample(&tmp.path().join("limited"), limited)
        .details()
        .await
        .unwrap();
    let caps = &details.capabilities;
    assert!(!caps.can_delete && !caps.can_partial_read && !caps.can_thumbnail);
    for op in ["0x100A", "0x100B", "0x1014", "0x1015", "0x101B"] {
        assert!(
            !caps.supported_operations.iter().any(|o| o == op),
            "{op} not listed"
        );
    }
    assert!(
        caps.supported_operations.iter().any(|o| o == "0x1009"),
        "GetObject is always there"
    );
    assert_eq!(details.battery_percent, None);
}

#[tokio::test]
async fn free_space_is_read_again_on_every_call() {
    let tmp = tempfile::tempdir().unwrap();
    let cam = sample(tmp.path(), MockOptions::default());
    let free = |details: &openptp_core::model::CameraDetails| details.storages[0].free_bytes;
    let before = free(&cam.details().await.unwrap());
    let dng = cam
        .handle_of("Internal memory/DCIM/100MEDIA/IMG_0001.DNG")
        .unwrap();
    cam.delete(&cam.file(dng).unwrap()).await.unwrap();
    assert_eq!(free(&cam.details().await.unwrap()), before + 3000);
}

#[tokio::test]
async fn file_helpers_match_the_listing() {
    let tmp = tempfile::tempdir().unwrap();
    let cam = sample(tmp.path(), MockOptions::default());
    let mut listed = list(&cam, INTERNAL).await;
    listed.extend(list(&cam, SD).await);
    listed.sort_by_key(|f| f.handle);
    assert_eq!(cam.files(), listed);
    for file in &listed {
        assert_eq!(cam.file(file.handle).as_ref(), Some(file));
    }
    assert_eq!(
        cam.file(cam.handle_of("Internal memory/DCIM").unwrap()),
        None,
        "folders are not files"
    );
    assert_eq!(cam.file(123_456), None);
    assert_eq!(cam.root(), tmp.path());
    assert_eq!(cam.options().model, MockOptions::default().model);

    cam.close().await.unwrap();
    assert_eq!(
        cam.files(),
        listed,
        "helpers keep working for test assertions after close"
    );
}

#[test]
fn create_only_accepts_paths_inside_a_storage() {
    let tmp = tempfile::tempdir().unwrap();
    for bad in [
        "IMG_0001.JPG",
        "../outside/IMG_0001.JPG",
        "/abs/IMG_0001.JPG",
        "SD card/../../R1.JPG",
    ] {
        let err = MockCamera::create(tmp.path(), [(bad, b"x".as_slice())], MockOptions::default())
            .unwrap_err();
        assert_eq!(err.kind, ErrorKind::InvalidInput, "{bad}");
    }
    assert!(!tmp.path().join("IMG_0001.JPG").exists());
    assert!(!tmp.path().parent().unwrap().join("outside").exists());
}

#[tokio::test]
async fn closing_makes_every_call_fail_with_not_connected() {
    let tmp = tempfile::tempdir().unwrap();
    let cam = sample(tmp.path(), MockOptions::default());
    let jpeg = cam
        .handle_of("Internal memory/DCIM/100MEDIA/IMG_0001.JPG")
        .unwrap();
    cam.close().await.unwrap();
    cam.close().await.unwrap();

    let kinds = [
        cam.details().await.map(|_| ()).unwrap_err().kind,
        cam.list_files(INTERNAL, &|_| {})
            .await
            .map(|_| ())
            .unwrap_err()
            .kind,
        cam.camera_thumbnail(jpeg)
            .await
            .map(|_| ())
            .unwrap_err()
            .kind,
        cam.read_range(jpeg, 0, 10)
            .await
            .map(|_| ())
            .unwrap_err()
            .kind,
        cam.download(jpeg, 0, &mut |_| Ok(()), &CancelToken::new())
            .await
            .map(|_| ())
            .unwrap_err()
            .kind,
        cam.delete(&cam.file(jpeg).unwrap()).await.unwrap_err().kind,
    ];
    assert!(
        kinds.iter().all(|&k| k == ErrorKind::NotConnected),
        "{kinds:?}"
    );
    assert!(
        tmp.path()
            .join("Internal memory/DCIM/100MEDIA/IMG_0001.JPG")
            .exists(),
        "nothing was deleted"
    );
    // Identity stays available without I/O.
    assert_eq!(cam.summary().id, DEMO_CAMERA_ID);
    assert_eq!(cam.cache_key(), "demo-DEMO0001");

    let without_thumbnails = sample(
        &tmp.path().join("b"),
        MockOptions {
            can_thumbnail: false,
            ..MockOptions::default()
        },
    );
    without_thumbnails.close().await.unwrap();
    assert_eq!(
        without_thumbnails
            .camera_thumbnail(jpeg)
            .await
            .unwrap_err()
            .kind,
        ErrorKind::NotConnected
    );
}

#[tokio::test]
async fn close_waits_for_the_request_in_flight() {
    let tmp = tempfile::tempdir().unwrap();
    let cam = Arc::new(sample(
        tmp.path(),
        MockOptions {
            latency: Duration::from_millis(150),
            ..MockOptions::default()
        },
    ));
    let busy = tokio::spawn({
        let cam = cam.clone();
        async move { cam.details().await }
    });
    tokio::time::sleep(Duration::from_millis(30)).await;
    let started = Instant::now();
    cam.close().await.unwrap();
    assert!(
        started.elapsed() >= Duration::from_millis(80),
        "close waited for the request"
    );
    let err = busy.await.unwrap().unwrap_err();
    assert_eq!(
        err.kind,
        ErrorKind::NotConnected,
        "the request saw the camera close"
    );
}

#[tokio::test]
async fn a_simulated_disconnect_fails_calls_until_closed() {
    let tmp = tempfile::tempdir().unwrap();
    let cam = sample(tmp.path(), MockOptions::default());
    let jpeg = cam
        .handle_of("Internal memory/DCIM/100MEDIA/IMG_0001.JPG")
        .unwrap();
    cam.simulate_disconnect();
    let err = cam.read_range(jpeg, 0, 4).await.unwrap_err();
    assert_eq!(err.kind, ErrorKind::Disconnected);
    assert_eq!(err.message, "The camera was disconnected.");
    assert!(err.is_disconnect());
    assert_eq!(
        cam.details().await.unwrap_err().kind,
        ErrorKind::Disconnected
    );
    assert_eq!(
        cam.delete(&cam.file(jpeg).unwrap()).await.unwrap_err().kind,
        ErrorKind::Disconnected
    );

    cam.close().await.unwrap();
    assert_eq!(
        cam.details().await.unwrap_err().kind,
        ErrorKind::NotConnected
    );
    cam.simulate_disconnect();
    assert_eq!(
        cam.details().await.unwrap_err().kind,
        ErrorKind::NotConnected,
        "closed stays closed"
    );
}
