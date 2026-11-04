//! A card formatted in the camera, or swapped for another, can give a new photo the handle,
//! name and size an old one had. The cache keeps entries across sessions, so nothing may
//! show the old photo's pictures for the new one, and nothing that deletes from the camera
//! may copy or crop the old photo's cached bytes.

mod media_support;

use std::fs;
use std::path::Path;
use std::sync::Arc;

use openptp_core::cache::{Cache, CacheKind};
use openptp_core::camera::mock::{MockCamera, MockOptions};
use openptp_core::camera::Camera;
use openptp_core::editing::crop_and_save;
use openptp_core::imaging::fixtures::{synthetic_jpeg, FixtureExif};
use openptp_core::media::MediaService;
use openptp_core::model::{
    ConflictPolicy, CropRequest, FileStatus, FolderLayout, NormRect, TransferMode,
};
use openptp_core::CancelToken;

use media_support::{
    bytes, dated_camera, files_under, local, media, request, set_mtime, transfer, Probe,
};

const A: &str = "Internal memory/DCIM/100MEDIA/IMG_0001.JPG";

/// Whether any file below `dest` holds exactly `bytes`.
fn saved(dest: &Path, bytes: &[u8]) -> bool {
    files_under(dest)
        .iter()
        .any(|f| fs::read(dest.join(f)).map(|b| b == bytes).unwrap_or(false))
}

/// A camera over `root` again, as after reconnecting: the same tree gets the same handles.
fn reopen(root: &Path) -> Arc<Probe> {
    Probe::new(MockCamera::open(root, MockOptions::default()).unwrap())
}

/// Session 1 caches the original (as viewing a JPEG does) and copies it. Then the card is
/// formatted in the camera and a new shot gets the old one's name, size and handle; session 2
/// moves it.
async fn card_reuse(layout: FolderLayout, policy: ConflictPolicy) {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("camera");
    let old = bytes(50_000, 1);
    let new = bytes(50_000, 2);
    assert_ne!(old, new);
    let media = media(&tmp.path().join("cache"));
    let dest = tmp.path().join("Pictures");

    let first_handle;
    {
        let cam = dated_camera(
            &root,
            vec![(A.into(), old.clone(), local(2026, 10, 1, 9, 0, 0))],
            MockOptions::default(),
        );
        let file = cam.file(A);
        first_handle = file.handle;
        media
            .original(cam.as_ref(), &file, &CancelToken::new())
            .await
            .unwrap();
        let files = vec![file];
        let run = transfer(
            cam.clone(),
            media.clone(),
            files.clone(),
            request(&files, TransferMode::Copy, &dest, layout, policy),
        )
        .await;
        assert_eq!(run.statuses(), [FileStatus::Copied]);
        cam.close().await.unwrap();
    }

    fs::write(root.join(A), &new).unwrap();
    set_mtime(&root.join(A), local(2026, 11, 3, 10, 0, 0));
    media.begin_connection();
    let cam = reopen(&root);
    let file = cam.file(A);
    assert_eq!(file.handle, first_handle, "same tree, same handle");
    let files = vec![file];
    let run = transfer(
        cam.clone(),
        media.clone(),
        files.clone(),
        request(&files, TransferMode::Move, &dest, layout, policy),
    )
    .await;
    assert!(
        saved(&dest, &new),
        "the new photo reached the computer: {:?}",
        run.done()
    );
    assert!(saved(&dest, &old), "the old copy is still there");
    assert_eq!(
        cam.calls.downloads(),
        1,
        "the new photo came from the camera"
    );
    if !cam.has(A) {
        assert_eq!(run.statuses(), [FileStatus::Moved]);
    }
}

#[tokio::test]
async fn card_reuse_flat_skip_identical() {
    card_reuse(FolderLayout::Flat, ConflictPolicy::SkipIdentical).await;
}

#[tokio::test]
async fn card_reuse_by_date_skip_identical() {
    card_reuse(FolderLayout::ByDate, ConflictPolicy::SkipIdentical).await;
}

#[tokio::test]
async fn card_reuse_by_date_rename() {
    card_reuse(FolderLayout::ByDate, ConflictPolicy::Rename).await;
}

/// The worst case: the new photo also has the old one's times, so even the cache entry name
/// matches. Only the connection rule stops the old bytes from being used.
async fn same_identity_in_a_new_connection(mode: TransferMode) {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("camera");
    let taken = local(2026, 10, 1, 9, 0, 0);
    let old = bytes(50_000, 1);
    let new = bytes(50_000, 2);
    let media = media(&tmp.path().join("cache"));
    {
        let cam = dated_camera(
            &root,
            vec![(A.into(), old.clone(), taken)],
            MockOptions::default(),
        );
        media
            .original(cam.as_ref(), &cam.file(A), &CancelToken::new())
            .await
            .unwrap();
        cam.close().await.unwrap();
    }
    fs::write(root.join(A), &new).unwrap();
    set_mtime(&root.join(A), taken);
    media.begin_connection();
    let cam = reopen(&root);
    let file = cam.file(A);
    let cached = media
        .cache()
        .path_for(CacheKind::Original, &cam.cache_key(), &file);
    assert_eq!(
        fs::read(&cached).unwrap(),
        old,
        "the old copy is still cached under the new photo's entry name"
    );
    let dest = tmp.path().join("Pictures");
    let files = vec![file];
    let run = transfer(
        cam.clone(),
        media.clone(),
        files.clone(),
        request(
            &files,
            mode,
            &dest,
            FolderLayout::ByDate,
            ConflictPolicy::Rename,
        ),
    )
    .await;
    assert_eq!(
        cam.calls.downloads(),
        1,
        "downloaded again: {:?}",
        run.done()
    );
    assert!(saved(&dest, &new));
    assert!(!saved(&dest, &old), "the old photo's bytes were never used");
    match mode {
        TransferMode::Move => {
            assert_eq!(run.statuses(), [FileStatus::Moved]);
            assert!(!cam.has(A));
        }
        TransferMode::Copy => assert_eq!(run.statuses(), [FileStatus::Copied]),
    }
}

#[tokio::test]
async fn a_move_never_copies_an_original_cached_in_an_earlier_connection() {
    same_identity_in_a_new_connection(TransferMode::Move).await;
}

#[tokio::test]
async fn a_copy_never_copies_an_original_cached_in_an_earlier_connection() {
    same_identity_in_a_new_connection(TransferMode::Copy).await;
}

#[tokio::test]
async fn originals_downloaded_this_connection_are_reused() {
    let tmp = tempfile::tempdir().unwrap();
    let cam = dated_camera(
        &tmp.path().join("camera"),
        vec![(A.into(), bytes(50_000, 1), local(2026, 10, 1, 9, 0, 0))],
        MockOptions::default(),
    );
    let media = media(&tmp.path().join("cache"));
    let file = cam.file(A);
    media
        .original(cam.as_ref(), &file, &CancelToken::new())
        .await
        .unwrap();
    assert!(media
        .connection_original(&cam.cache_key(), &file)
        .await
        .is_some());
    let files = vec![file.clone()];
    let run = transfer(
        cam.clone(),
        media.clone(),
        files.clone(),
        request(
            &files,
            TransferMode::Move,
            &tmp.path().join("Pictures"),
            FolderLayout::ByDate,
            ConflictPolicy::SkipIdentical,
        ),
    )
    .await;
    assert_eq!(run.statuses(), [FileStatus::Moved]);
    assert_eq!(cam.calls.downloads(), 1, "the earlier download was enough");
}

#[tokio::test]
async fn nothing_counts_as_this_connections_before_one_begins() {
    // A service the app never told about a connection trusts no cached original.
    let tmp = tempfile::tempdir().unwrap();
    let cam = dated_camera(
        &tmp.path().join("camera"),
        vec![(A.into(), bytes(50_000, 1), local(2026, 10, 1, 9, 0, 0))],
        MockOptions::default(),
    );
    let cache = Cache::new(tmp.path().join("cache")).unwrap();
    let media = Arc::new(MediaService::new(Arc::new(cache)));
    let file = cam.file(A);
    media
        .original(cam.as_ref(), &file, &CancelToken::new())
        .await
        .unwrap();
    assert!(media
        .connection_original(&cam.cache_key(), &file)
        .await
        .is_none());
    let fresh = media
        .fresh_original(cam.as_ref(), &file, &CancelToken::new())
        .await
        .unwrap();
    assert_eq!(fs::read(fresh).unwrap(), bytes(50_000, 1));
    assert_eq!(cam.calls.downloads(), 2);
}

/// A JPEG of `len` bytes: the fixture padded with zeros after its end marker.
fn padded_jpeg(width: u32, height: u32, seed: u32, len: usize) -> Vec<u8> {
    let mut jpeg = synthetic_jpeg(width, height, seed, &FixtureExif::default());
    assert!(jpeg.len() <= len);
    jpeg.resize(len, 0);
    jpeg
}

/// A crop that deletes the originals, after the card was reused. `same_times` makes the new
/// shot's entry name match the old one's too.
async fn crop_after_card_reuse(same_times: bool) {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("camera");
    let len = 80_000;
    let old = padded_jpeg(640, 480, 1, len);
    let new = padded_jpeg(320, 240, 2, len);
    let taken = local(2026, 10, 1, 9, 0, 0);
    let media = media(&tmp.path().join("cache"));
    {
        let cam = dated_camera(
            &root,
            vec![(A.into(), old.clone(), taken)],
            MockOptions::default(),
        );
        media
            .original(cam.as_ref(), &cam.file(A), &CancelToken::new())
            .await
            .unwrap();
        cam.close().await.unwrap();
    }
    fs::write(root.join(A), &new).unwrap();
    let retaken = if same_times {
        taken
    } else {
        local(2026, 11, 3, 10, 0, 0)
    };
    set_mtime(&root.join(A), retaken);
    media.begin_connection();
    let cam = reopen(&root);
    let file = cam.file(A);
    let req = CropRequest {
        handle: file.handle,
        rect: NormRect::FULL,
        rotate_quarter_turns: 0,
        flip_horizontal: false,
        quality: 90,
        destination_dir: tmp.path().join("Crops").to_string_lossy().into_owned(),
        file_name: None,
        delete_handles: vec![file.handle],
    };
    let result = crop_and_save(
        cam.clone(),
        media.clone(),
        file.clone(),
        vec![file.clone()],
        req,
        "_crop",
    )
    .await
    .unwrap();
    assert_eq!(
        (result.width, result.height),
        (320, 240),
        "cropped the photo on the camera, not the one cached before"
    );
    assert_eq!(result.deleted, [file.handle]);
    assert_eq!(cam.calls.downloads(), 1);
}

#[tokio::test]
async fn a_crop_that_deletes_uses_the_camera_photo_after_card_reuse() {
    crop_after_card_reuse(false).await;
}

#[tokio::test]
async fn a_crop_that_deletes_never_uses_an_earlier_connections_copy() {
    crop_after_card_reuse(true).await;
}

#[tokio::test]
async fn a_new_photo_with_an_old_handle_gets_its_own_thumbnail_and_metadata() {
    let tmp = tempfile::tempdir().unwrap();
    let len = 80_000;
    let media = media(&tmp.path().join("cache"));
    let card = |dir: &str, seed: u32, width: u32, when| {
        let cam = dated_camera(
            &tmp.path().join(dir),
            vec![(A.into(), padded_jpeg(width, width * 3 / 4, seed, len), when)],
            MockOptions::default(),
        );
        let file = cam.file(A);
        (cam, file)
    };
    let (cam_a, file_a) = card("card-a", 1, 640, local(2026, 10, 1, 9, 0, 0));
    let thumb_a = media.thumbnail(cam_a.as_ref(), &file_a).await.unwrap();
    let preview_a = media.preview(cam_a.as_ref(), &file_a).await.unwrap();
    let meta_a = media.metadata(cam_a.as_ref(), &file_a).await.unwrap();

    // The same camera with card B: same storage, handle, name and size.
    media.begin_connection();
    let (cam_b, file_b) = card("card-b", 2, 320, local(2026, 11, 3, 10, 0, 0));
    assert_eq!(cam_a.cache_key(), cam_b.cache_key());
    assert_eq!(
        (file_a.handle, file_a.storage_id, file_a.size),
        (file_b.handle, file_b.storage_id, file_b.size)
    );
    let thumb_b = media.thumbnail(cam_b.as_ref(), &file_b).await.unwrap();
    let preview_b = media.preview(cam_b.as_ref(), &file_b).await.unwrap();
    let meta_b = media.metadata(cam_b.as_ref(), &file_b).await.unwrap();
    assert_ne!(thumb_a, thumb_b, "card B shows its own thumbnail");
    assert_ne!(preview_a, preview_b, "and its own preview");
    assert_eq!(meta_a.crop_source_width, Some(640));
    assert_eq!(meta_b.crop_source_width, Some(320), "and its own metadata");
}
