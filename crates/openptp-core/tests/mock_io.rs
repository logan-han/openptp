//! MockCamera data paths: ranged reads, downloads (chunks, cancel, errors), deletes,
//! protection, camera thumbnails, latency and concurrent requests.

use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use openptp_core::camera::mock::{MockCamera, MockOptions};
use openptp_core::camera::{Camera, CHANGED_ON_CAMERA};
use openptp_core::model::CameraFile;
use openptp_core::{CancelToken, CoreError, CoreResult, ErrorKind};

const MIB: usize = 1024 * 1024;
const INTERNAL: u32 = 0x0001_0001;

fn bytes(len: usize, seed: u8) -> Vec<u8> {
    (0..len)
        .map(|i| ((i % 251) as u8).wrapping_mul(7).wrapping_add(seed))
        .collect()
}

const JPEG: &str = "Internal memory/DCIM/100MEDIA/IMG_0001.JPG";
const BIG: &str = "Internal memory/DCIM/100MEDIA/IMG_0002.DNG";
const OTHER_BIG: &str = "Internal memory/DCIM/100MEDIA/IMG_0003.DNG";
const MOVIE: &str = "Internal memory/DCIM/100MEDIA/IMG_0004.MOV";
const EMPTY: &str = "Internal memory/DCIM/100MEDIA/IMG_0005.JPG";
const FOLDER: &str = "Internal memory/DCIM/100MEDIA";

fn camera(root: &Path, opts: MockOptions) -> MockCamera {
    MockCamera::create(
        root,
        [
            (JPEG, bytes(4000, 1)),
            (BIG, bytes(5 * MIB + 123, 2)),
            (OTHER_BIG, bytes(3 * MIB + 7, 3)),
            (MOVIE, bytes(900, 4)),
            (EMPTY, Vec::new()),
        ],
        opts,
    )
    .unwrap()
}

fn handle(cam: &MockCamera, path: &str) -> u32 {
    cam.handle_of(path)
        .unwrap_or_else(|| panic!("no handle for {path}"))
}

/// The catalogue entry of the file at `path`, as a listing would give it now.
fn entry(cam: &MockCamera, path: &str) -> CameraFile {
    cam.file(handle(cam, path))
        .unwrap_or_else(|| panic!("no file {path}"))
}

/// Download into memory, also recording chunk sizes.
async fn download(cam: &MockCamera, handle: u32) -> CoreResult<(Vec<u8>, Vec<usize>)> {
    let mut data = Vec::new();
    let mut chunks = Vec::new();
    let delivered = cam
        .download(
            handle,
            0,
            &mut |chunk: &[u8]| {
                chunks.push(chunk.len());
                data.extend_from_slice(chunk);
                Ok(())
            },
            &CancelToken::new(),
        )
        .await?;
    assert_eq!(
        delivered as usize,
        data.len(),
        "the return value counts what the sink got"
    );
    Ok((data, chunks))
}

fn on_disk(root: &Path, relative: &str) -> Vec<u8> {
    fs::read(root.join(relative)).unwrap()
}

#[tokio::test]
async fn read_range_returns_the_requested_bytes() {
    let tmp = tempfile::tempdir().unwrap();
    let cam = camera(tmp.path(), MockOptions::default());
    let jpeg = handle(&cam, JPEG);
    let original = on_disk(tmp.path(), JPEG);

    assert_eq!(cam.read_range(jpeg, 0, 16).await.unwrap(), original[..16]);
    assert_eq!(
        cam.read_range(jpeg, 1000, 500).await.unwrap(),
        original[1000..1500]
    );
    assert_eq!(
        cam.read_range(jpeg, 3990, 100).await.unwrap(),
        original[3990..],
        "short at end of file"
    );
    assert!(
        cam.read_range(jpeg, 4000, 10).await.unwrap().is_empty(),
        "nothing past the end"
    );
    assert!(cam.read_range(jpeg, u64::MAX, 10).await.unwrap().is_empty());
    assert!(cam.read_range(jpeg, 0, 0).await.unwrap().is_empty());
    assert_eq!(
        cam.read_range(jpeg, 0, u32::MAX).await.unwrap(),
        original,
        "a huge length reads the rest"
    );

    let big = handle(&cam, BIG);
    let big_original = on_disk(tmp.path(), BIG);
    let window = cam
        .read_range(big, 2 * MIB as u64 - 10, 1024 * 1024)
        .await
        .unwrap();
    assert_eq!(window, big_original[2 * MIB - 10..3 * MIB - 10]);
}

#[tokio::test]
async fn read_range_is_unsupported_without_partial_reads() {
    let tmp = tempfile::tempdir().unwrap();
    let cam = camera(
        tmp.path(),
        MockOptions {
            can_partial_read: false,
            ..MockOptions::default()
        },
    );
    let err = cam.read_range(handle(&cam, JPEG), 0, 16).await.unwrap_err();
    assert_eq!(err.kind, ErrorKind::Unsupported);
    assert_eq!(err.message, "This camera can't send part of a file.");
    assert!(err.detail.unwrap().contains("0x101B"));
    // Whole downloads still work.
    assert_eq!(
        download(&cam, handle(&cam, JPEG)).await.unwrap().0,
        on_disk(tmp.path(), JPEG)
    );
}

#[tokio::test]
async fn reads_of_unknown_handles_and_folders_fail() {
    let tmp = tempfile::tempdir().unwrap();
    let cam = camera(tmp.path(), MockOptions::default());
    let err = cam.read_range(77_777, 0, 16).await.unwrap_err();
    assert_eq!(err.kind, ErrorKind::NotFound);
    assert_eq!(err.message, "This file is no longer on the camera.");
    let folder = handle(&cam, FOLDER);
    assert_eq!(
        cam.read_range(folder, 0, 16).await.unwrap_err().kind,
        ErrorKind::InvalidInput
    );
    assert_eq!(
        download(&cam, 77_777).await.unwrap_err().kind,
        ErrorKind::NotFound
    );
    assert_eq!(
        download(&cam, folder).await.unwrap_err().kind,
        ErrorKind::InvalidInput
    );
}

#[tokio::test]
async fn a_file_removed_behind_the_cameras_back_is_not_found() {
    let tmp = tempfile::tempdir().unwrap();
    let cam = camera(tmp.path(), MockOptions::default());
    let jpeg = handle(&cam, JPEG);
    let jpeg_entry = entry(&cam, JPEG);
    fs::remove_file(tmp.path().join(JPEG)).unwrap();

    assert_eq!(
        cam.read_range(jpeg, 0, 1).await.unwrap_err().kind,
        ErrorKind::NotFound
    );
    assert_eq!(
        download(&cam, jpeg).await.unwrap_err().kind,
        ErrorKind::NotFound
    );
    let listed = cam.list_files(INTERNAL, &|_| {}).await.unwrap();
    assert!(
        listed.iter().all(|f| f.handle != jpeg),
        "vanished files are not listed"
    );
    let err = cam.delete(&jpeg_entry).await.unwrap_err();
    assert_eq!(err.kind, ErrorKind::NotFound);
    assert_eq!(cam.handle_of(JPEG), None, "the handle is dropped");
}

#[tokio::test]
async fn download_streams_the_whole_file_in_one_mib_chunks() {
    let tmp = tempfile::tempdir().unwrap();
    let cam = camera(tmp.path(), MockOptions::default());
    let (data, chunks) = download(&cam, handle(&cam, BIG)).await.unwrap();
    assert_eq!(data, on_disk(tmp.path(), BIG));
    assert_eq!(chunks, vec![MIB, MIB, MIB, MIB, MIB, 123]);

    let (data, chunks) = download(&cam, handle(&cam, JPEG)).await.unwrap();
    assert_eq!(data, on_disk(tmp.path(), JPEG));
    assert_eq!(chunks, vec![4000]);
}

#[tokio::test]
async fn downloading_an_empty_file_delivers_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let cam = camera(tmp.path(), MockOptions::default());
    let (data, chunks) = download(&cam, handle(&cam, EMPTY)).await.unwrap();
    assert!(data.is_empty() && chunks.is_empty());
}

#[tokio::test]
async fn cancelling_stops_the_download_after_the_current_chunk() {
    let tmp = tempfile::tempdir().unwrap();
    let cam = camera(tmp.path(), MockOptions::default());
    let cancel = CancelToken::new();
    let mut received = Vec::new();
    let result = cam
        .download(
            handle(&cam, BIG),
            0,
            &mut |chunk: &[u8]| {
                received.push(chunk.len());
                cancel.cancel();
                Ok(())
            },
            &cancel,
        )
        .await;
    assert!(result.unwrap_err().is_cancelled());
    assert_eq!(received, vec![MIB], "exactly one chunk arrived");

    // The camera is still usable afterwards.
    assert_eq!(
        download(&cam, handle(&cam, JPEG)).await.unwrap().0,
        on_disk(tmp.path(), JPEG)
    );
}

#[tokio::test]
async fn a_cancelled_token_stops_the_download_before_it_starts() {
    let tmp = tempfile::tempdir().unwrap();
    let cam = camera(tmp.path(), MockOptions::default());
    let cancel = CancelToken::new();
    cancel.cancel();
    let mut calls = 0;
    let err = cam
        .download(
            handle(&cam, JPEG),
            4000,
            &mut |_: &[u8]| {
                calls += 1;
                Ok(())
            },
            &cancel,
        )
        .await
        .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Cancelled);
    assert_eq!(calls, 0);
}

#[tokio::test]
async fn a_failing_sink_stops_the_download_with_its_error() {
    let tmp = tempfile::tempdir().unwrap();
    let cam = camera(tmp.path(), MockOptions::default());
    let mut calls = 0;
    let err = cam
        .download(
            handle(&cam, BIG),
            0,
            &mut |_: &[u8]| {
                calls += 1;
                if calls == 2 {
                    return Err(
                        CoreError::new(ErrorKind::Io, "The disk is full.").with_detail("ENOSPC")
                    );
                }
                Ok(())
            },
            &CancelToken::new(),
        )
        .await
        .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Io);
    assert_eq!(err.message, "The disk is full.");
    assert_eq!(calls, 2);
}

#[tokio::test]
async fn a_disconnect_mid_download_is_reported_before_the_next_chunk() {
    let tmp = tempfile::tempdir().unwrap();
    let cam = camera(tmp.path(), MockOptions::default());
    let mut received = 0;
    let err = cam
        .download(
            handle(&cam, BIG),
            0,
            &mut |chunk: &[u8]| {
                received += chunk.len();
                cam.simulate_disconnect();
                Ok(())
            },
            &CancelToken::new(),
        )
        .await
        .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Disconnected);
    assert_eq!(received, MIB);
}

#[tokio::test]
async fn a_file_that_shrinks_mid_download_ends_early() {
    let tmp = tempfile::tempdir().unwrap();
    let cam = camera(tmp.path(), MockOptions::default());
    let path = tmp.path().join(BIG);
    let mut received = 0;
    let delivered = cam
        .download(
            handle(&cam, BIG),
            0,
            &mut |chunk: &[u8]| {
                received += chunk.len();
                fs::OpenOptions::new()
                    .write(true)
                    .open(&path)
                    .unwrap()
                    .set_len(2 * MIB as u64 + 5)
                    .unwrap();
                Ok(())
            },
            &CancelToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(delivered as usize, received);
    assert_eq!(
        delivered,
        2 * MIB as u64 + 5,
        "the caller sees the short count and can reject it"
    );
}

#[tokio::test]
async fn delete_removes_the_file_and_its_handle() {
    let tmp = tempfile::tempdir().unwrap();
    let cam = camera(tmp.path(), MockOptions::default());
    let jpeg = handle(&cam, JPEG);
    let jpeg_entry = entry(&cam, JPEG);
    cam.delete(&jpeg_entry).await.unwrap();

    assert!(!tmp.path().join(JPEG).exists());
    assert!(tmp.path().join(FOLDER).is_dir(), "the folder stays");
    assert_eq!(cam.handle_of(JPEG), None);
    assert_eq!(cam.path_of(jpeg), None);
    let listed = cam.list_files(INTERNAL, &|_| {}).await.unwrap();
    assert_eq!(listed.len(), 4);
    assert!(listed.iter().all(|f| f.handle != jpeg));
    assert_eq!(
        cam.delete(&jpeg_entry).await.unwrap_err().kind,
        ErrorKind::NotFound,
        "deleting twice fails"
    );
    assert_eq!(
        cam.read_range(jpeg, 0, 1).await.unwrap_err().kind,
        ErrorKind::NotFound
    );
    assert_eq!(
        on_disk(tmp.path(), MOVIE),
        bytes(900, 4),
        "other files are untouched"
    );
}

#[tokio::test]
async fn protected_files_are_not_deleted() {
    let tmp = tempfile::tempdir().unwrap();
    let cam = camera(tmp.path(), MockOptions::default());
    let jpeg = handle(&cam, JPEG);
    cam.set_protected(jpeg, true).unwrap();

    let err = cam.delete(&entry(&cam, JPEG)).await.unwrap_err();
    assert_eq!(err.kind, ErrorKind::WriteProtected);
    assert_eq!(err.message, "This file is protected on the camera.");
    assert!(tmp.path().join(JPEG).exists());
    assert_eq!(cam.handle_of(JPEG), Some(jpeg));
    assert!(cam.file(jpeg).unwrap().protected);

    cam.set_protected(jpeg, false).unwrap();
    cam.delete(&entry(&cam, JPEG)).await.unwrap();
    assert!(!tmp.path().join(JPEG).exists());
}

#[tokio::test]
async fn cameras_that_cannot_delete_refuse_politely() {
    let tmp = tempfile::tempdir().unwrap();
    let cam = camera(
        tmp.path(),
        MockOptions {
            can_delete: false,
            ..MockOptions::default()
        },
    );
    let err = cam.delete(&entry(&cam, JPEG)).await.unwrap_err();
    assert_eq!(err.kind, ErrorKind::Unsupported);
    assert_eq!(
        err.message,
        "This camera doesn't allow deleting files over USB."
    );
    assert!(err.detail.unwrap().contains("0x100B"));
    assert!(tmp.path().join(JPEG).exists());
}

#[tokio::test]
async fn folders_cannot_be_deleted() {
    let tmp = tempfile::tempdir().unwrap();
    let cam = camera(tmp.path(), MockOptions::default());
    let folder = CameraFile {
        handle: handle(&cam, FOLDER),
        ..entry(&cam, JPEG)
    };
    let err = cam.delete(&folder).await.unwrap_err();
    assert_eq!(err.kind, ErrorKind::InvalidInput);
    assert_eq!(err.message, "Only files can be deleted, not folders.");
    assert!(tmp.path().join(JPEG).exists());
}

/// Right before a delete the camera looks at the file again: one that changed since the
/// catalogue listed it stays.
#[tokio::test]
async fn a_file_that_changed_since_it_was_listed_stays() {
    let tmp = tempfile::tempdir().unwrap();
    let cam = camera(tmp.path(), MockOptions::default());
    let listed = entry(&cam, JPEG);
    fs::write(tmp.path().join(JPEG), bytes(4001, 9)).unwrap();
    let err = cam.delete(&listed).await.unwrap_err();
    assert_eq!(err.kind, ErrorKind::InvalidInput);
    assert_eq!(err.message, CHANGED_ON_CAMERA);
    assert!(err.detail.unwrap().contains("size 4000 listed, 4001 now"));
    assert_eq!(on_disk(tmp.path(), JPEG), bytes(4001, 9));

    // Another capture time.
    let listed = entry(&cam, MOVIE);
    let older = filetime::FileTime::from_unix_time(1_000_000_000, 0);
    filetime::set_file_mtime(tmp.path().join(MOVIE), older).unwrap();
    let err = cam.delete(&listed).await.unwrap_err();
    assert_eq!(err.message, CHANGED_ON_CAMERA);
    assert!(err.detail.unwrap().contains("taken"));
    assert!(tmp.path().join(MOVIE).exists());

    // As listed now: deleted.
    cam.delete(&entry(&cam, MOVIE)).await.unwrap();
    assert!(!tmp.path().join(MOVIE).exists());
}

#[cfg(unix)]
#[tokio::test]
async fn a_read_only_folder_makes_deletes_write_protected() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let cam = camera(tmp.path(), MockOptions::default());
    let folder = tmp.path().join(FOLDER);
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o555)).unwrap();
    let root_ignores_permissions = fs::write(folder.join("probe"), b"x").is_ok();
    let result = cam.delete(&entry(&cam, JPEG)).await;
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o755)).unwrap();
    if root_ignores_permissions {
        return;
    }
    assert_eq!(result.unwrap_err().kind, ErrorKind::WriteProtected);
    assert!(tmp.path().join(JPEG).exists());
}

#[tokio::test]
async fn camera_thumbnails_are_absent_when_the_camera_has_none() {
    let tmp = tempfile::tempdir().unwrap();
    let cam = camera(
        tmp.path(),
        MockOptions {
            can_thumbnail: false,
            ..MockOptions::default()
        },
    );
    let jpeg = handle(&cam, JPEG);
    assert_eq!(cam.camera_thumbnail(jpeg).await.unwrap(), None);
    assert!(!cam.file(jpeg).unwrap().has_thumbnail);
    assert_eq!(
        cam.camera_thumbnail(55_555).await.unwrap_err().kind,
        ErrorKind::NotFound
    );
}

#[tokio::test]
async fn videos_folders_and_unknown_handles_have_no_camera_thumbnail() {
    let tmp = tempfile::tempdir().unwrap();
    let cam = camera(tmp.path(), MockOptions::default());
    assert_eq!(
        cam.camera_thumbnail(handle(&cam, MOVIE)).await.unwrap(),
        None
    );
    assert_eq!(
        cam.camera_thumbnail(handle(&cam, FOLDER)).await.unwrap(),
        None
    );
    assert_eq!(
        cam.camera_thumbnail(55_555).await.unwrap_err().kind,
        ErrorKind::NotFound
    );
}

#[tokio::test]
async fn camera_thumbnails_come_from_the_embedded_exif_thumbnail() {
    use openptp_core::imaging::fixtures::{synthetic_jpeg, FixtureExif};
    let tmp = tempfile::tempdir().unwrap();
    let with_thumb = synthetic_jpeg(640, 480, 7, &FixtureExif::default());
    let without = synthetic_jpeg(
        640,
        480,
        8,
        &FixtureExif {
            with_thumbnail: false,
            ..FixtureExif::default()
        },
    );
    let cam = MockCamera::create(
        tmp.path(),
        [
            ("SD card/DCIM/IMG_0001.JPG", &with_thumb),
            ("SD card/DCIM/IMG_0002.JPG", &without),
        ],
        MockOptions::default(),
    )
    .unwrap();

    let thumb = cam
        .camera_thumbnail(handle(&cam, "SD card/DCIM/IMG_0001.JPG"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        Some(thumb.clone()),
        openptp_core::imaging::embedded_thumbnail(&with_thumb)
    );
    assert!(thumb.starts_with(&[0xFF, 0xD8]));
    assert!(thumb.len() < with_thumb.len());
    assert_eq!(
        cam.camera_thumbnail(handle(&cam, "SD card/DCIM/IMG_0002.JPG"))
            .await
            .unwrap(),
        None
    );
}

#[tokio::test]
async fn every_request_costs_the_configured_latency() {
    let tmp = tempfile::tempdir().unwrap();
    let latency = Duration::from_millis(40);
    let cam = camera(
        tmp.path(),
        MockOptions {
            latency,
            ..MockOptions::default()
        },
    );
    let jpeg = handle(&cam, JPEG);
    let movie = handle(&cam, MOVIE);
    let listed_movie = entry(&cam, MOVIE);

    let started = Instant::now();
    cam.details().await.unwrap();
    assert!(started.elapsed() >= latency, "details");
    let started = Instant::now();
    cam.list_files(INTERNAL, &|_| {}).await.unwrap();
    assert!(started.elapsed() >= latency, "list_files");
    let started = Instant::now();
    cam.read_range(jpeg, 0, 10).await.unwrap();
    assert!(started.elapsed() >= latency, "read_range");
    let started = Instant::now();
    cam.camera_thumbnail(movie).await.unwrap();
    assert!(started.elapsed() >= latency, "camera_thumbnail");
    let started = Instant::now();
    cam.delete(&listed_movie).await.unwrap();
    assert!(started.elapsed() >= latency, "delete");
}

#[tokio::test]
async fn downloads_cost_latency_per_four_mib() {
    let tmp = tempfile::tempdir().unwrap();
    let latency = Duration::from_millis(30);
    let cam = camera(
        tmp.path(),
        MockOptions {
            latency,
            ..MockOptions::default()
        },
    );
    let started = Instant::now();
    download(&cam, handle(&cam, BIG)).await.unwrap();
    // One request plus 5 MiB of data: at least 30 ms + 5/4 x 30 ms.
    assert!(
        started.elapsed() >= Duration::from_micros(30_000 + 37_500),
        "{:?}",
        started.elapsed()
    );
}

#[tokio::test]
async fn requests_are_answered_one_at_a_time() {
    let tmp = tempfile::tempdir().unwrap();
    let latency = Duration::from_millis(50);
    let cam = camera(
        tmp.path(),
        MockOptions {
            latency,
            ..MockOptions::default()
        },
    );
    let started = Instant::now();
    let (a, b, c) = tokio::join!(
        cam.details(),
        cam.details(),
        cam.read_range(handle(&cam, JPEG), 0, 8)
    );
    a.unwrap();
    b.unwrap();
    c.unwrap();
    assert!(started.elapsed() >= 3 * latency, "{:?}", started.elapsed());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_requests_interleave_between_chunks() {
    let tmp = tempfile::tempdir().unwrap();
    let cam = Arc::new(camera(
        tmp.path(),
        MockOptions {
            latency: Duration::from_millis(8),
            ..MockOptions::default()
        },
    ));
    let big = handle(&cam, BIG);
    let other = handle(&cam, OTHER_BIG);
    let jpeg = handle(&cam, JPEG);
    let movie = entry(&cam, MOVIE);

    let downloads = [big, other].map(|h| {
        let cam = cam.clone();
        tokio::spawn(async move { download(&cam, h).await.map(|(data, _)| data) })
    });
    let reads: Vec<_> = (0..20u64)
        .map(|i| {
            let cam = cam.clone();
            tokio::spawn(async move { cam.read_range(jpeg, i * 100, 100).await })
        })
        .collect();
    let deleter = {
        let cam = cam.clone();
        tokio::spawn(async move { cam.delete(&movie).await })
    };

    let original_jpeg = on_disk(tmp.path(), JPEG);
    for (i, read) in reads.into_iter().enumerate() {
        assert_eq!(
            read.await.unwrap().unwrap(),
            original_jpeg[i * 100..(i + 1) * 100]
        );
    }
    deleter.await.unwrap().unwrap();
    let [first, second] = downloads;
    assert_eq!(first.await.unwrap().unwrap(), on_disk(tmp.path(), BIG));
    assert_eq!(
        second.await.unwrap().unwrap(),
        on_disk(tmp.path(), OTHER_BIG)
    );
    assert!(!tmp.path().join(MOVIE).exists());
}
