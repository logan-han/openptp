//! The data safety rules under failure: protected files, cameras that can't delete,
//! destinations that can't be written, camera errors mid-file, and `delete_files`.

mod media_support;

use std::fs;
use std::sync::atomic::Ordering;
use std::sync::Arc;

use openptp_core::cache::CacheKind;
use openptp_core::camera::mock::MockOptions;
use openptp_core::camera::Camera;
use openptp_core::model::{CameraFile, ConflictPolicy, FileStatus, FolderLayout, TransferMode};
use openptp_core::transfer::delete_files;
use openptp_core::{CoreError, ErrorKind};

use media_support::{
    assert_no_temp_files, bytes, dated_camera, files_under, local, media, request, transfer, Probe,
};

const A: &str = "Internal memory/DCIM/100MEDIA/IMG_0001.JPG";
const B: &str = "Internal memory/DCIM/100MEDIA/IMG_0002.JPG";
const C: &str = "Internal memory/DCIM/100MEDIA/IMG_0003.DNG";

fn camera(root: &std::path::Path, opts: MockOptions) -> Arc<Probe> {
    dated_camera(
        &root.join("camera"),
        vec![
            (A.into(), bytes(40_000, 1), local(2026, 11, 1, 8, 0, 0)),
            (B.into(), bytes(1_500_000, 2), local(2026, 11, 1, 8, 0, 1)),
            (C.into(), bytes(2_200_000, 3), local(2026, 11, 1, 8, 0, 2)),
        ],
        opts,
    )
}

fn all(cam: &Probe) -> Vec<CameraFile> {
    vec![cam.file(A), cam.file(B), cam.file(C)]
}

#[tokio::test]
async fn protected_files_are_copied_but_stay_on_the_camera() {
    let tmp = tempfile::tempdir().unwrap();
    let cam = camera(tmp.path(), MockOptions::default());
    cam.mock.set_protected(cam.handle(B), true).unwrap();
    let files = all(&cam);
    let dest = tmp.path().join("Pictures");
    let run = transfer(
        cam.clone(),
        media(&tmp.path().join("cache")),
        files.clone(),
        request(
            &files,
            TransferMode::Move,
            &dest,
            FolderLayout::Flat,
            ConflictPolicy::SkipIdentical,
        ),
    )
    .await;
    let done = run.done();
    assert_eq!(
        done.iter().map(|d| d.1).collect::<Vec<_>>(),
        [
            FileStatus::Moved,
            FileStatus::CopiedNotDeleted,
            FileStatus::Moved
        ]
    );
    assert_eq!(
        done[1].3.as_deref(),
        Some("Copied, and kept on the camera because it's protected there.")
    );
    assert_eq!(run.on_computer(), [true; 3], "protected or not");
    assert_eq!(
        cam.calls.deletes(),
        2,
        "the protected file was never sent to DeleteObject"
    );
    assert!(cam.has(B) && !cam.has(A) && !cam.has(C));
    assert_eq!(
        fs::read(dest.join("IMG_0002.JPG")).unwrap(),
        bytes(1_500_000, 2)
    );
    let o = &run.outcome;
    assert_eq!((o.moved, o.not_deleted, o.failed), (2, 1, 0));
    assert_eq!(o.removed_handles, [files[0].handle, files[2].handle]);
    assert_eq!(o.saved_paths.len(), 3);
    // Not a failed copy, but listed with why the camera kept it.
    assert_eq!(o.failures.len(), 1);
    let kept = &o.failures[0];
    assert_eq!(
        (kept.handle, kept.filename.as_str(), kept.kind),
        (files[1].handle, "IMG_0002.JPG", ErrorKind::WriteProtected)
    );
    assert_eq!(kept.message, done[1].3.clone().unwrap());
    assert!(kept.detail.is_some(), "the technical reason is kept");
}

#[tokio::test]
async fn cameras_that_cant_delete_copy_instead() {
    let tmp = tempfile::tempdir().unwrap();
    let cam = camera(
        tmp.path(),
        MockOptions {
            can_delete: false,
            ..MockOptions::default()
        },
    );
    let files = all(&cam);
    let dest = tmp.path().join("Pictures");
    // The third file came over in an earlier import, with its capture time as mtime.
    fs::create_dir_all(&dest).unwrap();
    fs::write(dest.join("IMG_0003.DNG"), bytes(2_200_000, 3)).unwrap();
    media_support::set_mtime(&dest.join("IMG_0003.DNG"), local(2026, 11, 1, 8, 0, 2));
    let run = transfer(
        cam.clone(),
        media(&tmp.path().join("cache")),
        files.clone(),
        request(
            &files,
            TransferMode::Move,
            &dest,
            FolderLayout::Flat,
            ConflictPolicy::SkipIdentical,
        ),
    )
    .await;
    let done = run.done();
    for d in &done[..2] {
        assert_eq!(d.1, FileStatus::CopiedNotDeleted);
        assert_eq!(
            d.3.as_deref(),
            Some("Copied, but the camera didn't delete it: This camera doesn't allow deleting files over USB.")
        );
    }
    let failures = &run.outcome.failures;
    assert_eq!(
        failures.iter().map(|f| f.handle).collect::<Vec<_>>(),
        [files[0].handle, files[1].handle],
        "the skipped file isn't a problem"
    );
    assert!(failures.iter().all(|f| f.kind == ErrorKind::Unsupported));
    assert_eq!(done[2].1, FileStatus::Skipped);
    assert!(done[2]
        .3
        .as_deref()
        .unwrap()
        .contains("already on the computer"));
    assert_eq!(
        cam.calls.deletes(),
        0,
        "the camera is never asked to delete"
    );
    assert_eq!(
        cam.calls.downloads(),
        2,
        "nothing downloaded just to compare"
    );
    assert!(cam.has(A) && cam.has(B) && cam.has(C));
    assert_eq!(
        files_under(&dest),
        ["IMG_0001.JPG", "IMG_0002.JPG", "IMG_0003.DNG"]
    );
    assert!(run.outcome.removed_handles.is_empty());
}

#[cfg(unix)]
#[tokio::test]
async fn read_only_destinations_fail_without_deleting_anything() {
    let tmp = tempfile::tempdir().unwrap();
    let cam = camera(tmp.path(), MockOptions::default());
    let files = all(&cam);
    let dest = tmp.path().join("Locked");
    fs::create_dir_all(&dest).unwrap();
    media_support::set_mode(&dest, 0o555);
    if media_support::permissions_ignored(&dest) {
        media_support::set_mode(&dest, 0o755);
        eprintln!("skipped: permissions don't apply to this user");
        return;
    }
    let cases = [
        (
            FolderLayout::ByDate,
            "OpenPTP isn't allowed to create folders there. Choose another destination folder.",
        ),
        (
            FolderLayout::Flat,
            "OpenPTP isn't allowed to save files there. Choose another destination folder.",
        ),
    ];
    for (layout, message) in cases {
        let run = transfer(
            cam.clone(),
            media(&tmp.path().join("cache")),
            files.clone(),
            request(
                &files,
                TransferMode::Move,
                &dest,
                layout,
                ConflictPolicy::SkipIdentical,
            ),
        )
        .await;
        assert_eq!(run.outcome.failed, 3, "{layout:?}");
        for d in run.done() {
            assert_eq!(d.1, FileStatus::Failed);
            assert_eq!(d.3.as_deref(), Some(message), "{layout:?}");
        }
        assert_eq!(run.outcome.failures.len(), 3);
    }
    media_support::set_mode(&dest, 0o755);
    assert_eq!(cam.calls.deletes(), 0);
    assert!(cam.has(A) && cam.has(B) && cam.has(C));
    assert!(files_under(&dest).is_empty());
}

#[tokio::test]
async fn a_camera_error_mid_file_fails_only_that_file() {
    let tmp = tempfile::tempdir().unwrap();
    let cam = camera(tmp.path(), MockOptions::default());
    let broken = cam.handle(B);
    cam.on_chunk(move |handle, chunk| {
        if handle == broken && chunk == 1 {
            Err(
                CoreError::new(ErrorKind::Protocol, "The camera reported an error.")
                    .with_detail("GeneralError (0x2002) during GetObject (0x1009)"),
            )
        } else {
            Ok(())
        }
    });
    let files = all(&cam);
    let dest = tmp.path().join("Pictures");
    let run = transfer(
        cam.clone(),
        media(&tmp.path().join("cache")),
        files.clone(),
        request(
            &files,
            TransferMode::Move,
            &dest,
            FolderLayout::Flat,
            ConflictPolicy::SkipIdentical,
        ),
    )
    .await;
    assert_eq!(
        run.statuses(),
        [FileStatus::Moved, FileStatus::Failed, FileStatus::Moved]
    );
    assert_eq!(
        run.done()[1].3.as_deref(),
        Some("The camera reported an error.")
    );
    assert!(cam.has(B), "a failed copy never deletes");
    assert_eq!(files_under(&dest), ["IMG_0001.JPG", "IMG_0003.DNG"]);
    assert_no_temp_files(&dest);
    let failure = &run.outcome.failures[0];
    assert_eq!(failure.filename, "IMG_0002.JPG");
    assert_eq!(failure.kind, ErrorKind::Protocol);
    assert_eq!(
        failure.detail.as_deref(),
        Some("GeneralError (0x2002) during GetObject (0x1009)")
    );
}

/// Wait for the download's part file in `dir` to hold `len` bytes, then change its first one, as
/// a failing disk might: the size stays right.
fn damage_part_file(dir: &std::path::Path, name: &str, len: u64) {
    use std::io::{Seek, Write};
    let part = dir.join(format!(".{name}.openptp-part"));
    for _ in 0..500 {
        if fs::metadata(&part).is_ok_and(|meta| meta.len() >= len) {
            let mut file = fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(&part)
                .unwrap();
            let first = fs::read(&part).unwrap()[0];
            file.rewind().unwrap();
            file.write_all(&[first ^ 0xFF]).unwrap();
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("{} never got its first {len} bytes", part.display());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_move_discards_a_copy_the_disk_got_wrong_and_keeps_the_original() {
    let tmp = tempfile::tempdir().unwrap();
    let cam = camera(tmp.path(), MockOptions::default());
    let files = all(&cam);
    let dest = tmp.path().join("Pictures");
    let bad = cam.handle(C);
    {
        // The first chunk is on the disk by the time it is damaged; the others follow it.
        let dest = dest.clone();
        cam.on_chunk(move |handle, chunk| {
            if handle == bad && chunk == 2 {
                damage_part_file(&dest, "IMG_0003.DNG", 1024 * 1024);
            }
            Ok(())
        });
    }
    let run = transfer(
        cam.clone(),
        media(&tmp.path().join("cache")),
        files.clone(),
        request(
            &files,
            TransferMode::Move,
            &dest,
            FolderLayout::Flat,
            ConflictPolicy::SkipIdentical,
        ),
    )
    .await;
    assert_eq!(
        run.statuses(),
        [FileStatus::Moved, FileStatus::Moved, FileStatus::Failed]
    );
    assert_eq!(run.on_computer(), [true, true, false]);
    let failure = &run.outcome.failures[0];
    assert_eq!(failure.kind, ErrorKind::Io);
    assert!(
        failure
            .message
            .starts_with("The copy didn't match the photo when OpenPTP read it back"),
        "{}",
        failure.message
    );
    assert!(cam.has(C), "the original stays on the camera");
    assert_eq!(cam.calls.deletes(), 2);
    // Nothing of the bad copy is left behind.
    assert_eq!(files_under(&dest), ["IMG_0001.JPG", "IMG_0002.JPG"]);
}

#[tokio::test]
async fn a_move_never_trusts_a_cached_original_that_went_bad() {
    let tmp = tempfile::tempdir().unwrap();
    let cam = camera(tmp.path(), MockOptions::default());
    let file = cam.file(B);
    let media = media(&tmp.path().join("cache"));
    let cached = media
        .original(cam.as_ref(), &file, &openptp_core::CancelToken::new())
        .await
        .unwrap();
    // The same file on the disk with the same size, but one byte has changed since.
    let mut damaged = fs::read(&cached).unwrap();
    damaged[700_000] ^= 0xFF;
    {
        use std::io::Write;
        let mut in_place = fs::OpenOptions::new().write(true).open(&cached).unwrap();
        in_place.write_all(&damaged).unwrap();
    }
    assert_eq!(cam.calls.downloads(), 1);
    let dest = tmp.path().join("Pictures");
    let files = vec![file];
    let run = transfer(
        cam.clone(),
        media,
        files.clone(),
        request(
            &files,
            TransferMode::Move,
            &dest,
            FolderLayout::Flat,
            ConflictPolicy::SkipIdentical,
        ),
    )
    .await;
    assert_eq!(run.statuses(), [FileStatus::Moved]);
    assert_eq!(cam.calls.downloads(), 2, "downloaded again");
    assert_eq!(
        fs::read(dest.join("IMG_0002.JPG")).unwrap(),
        bytes(1_500_000, 2)
    );
    assert_no_temp_files(&dest);
}

#[tokio::test]
async fn once_the_disk_is_full_only_files_that_fit_are_downloaded() {
    let tmp = tempfile::tempdir().unwrap();
    let cam = camera(tmp.path(), MockOptions::default());
    let mut files = all(&cam);
    // Far more than any disk has room for.
    files[1].size = 1 << 60;
    let full = cam.handle(A);
    cam.on_chunk(move |handle, _| {
        if handle == full {
            return Err(CoreError::new(
                ErrorKind::DiskFull,
                "The destination disk is full.",
            ));
        }
        Ok(())
    });
    let dest = tmp.path().join("Pictures");
    let run = transfer(
        cam.clone(),
        media(&tmp.path().join("cache")),
        files.clone(),
        request(
            &files,
            TransferMode::Copy,
            &dest,
            FolderLayout::Flat,
            ConflictPolicy::SkipIdentical,
        ),
    )
    .await;
    assert_eq!(
        run.statuses(),
        [FileStatus::Failed, FileStatus::Failed, FileStatus::Copied]
    );
    assert!(run
        .outcome
        .failures
        .iter()
        .all(|f| f.kind == ErrorKind::DiskFull));
    assert_eq!(
        cam.calls.downloads(),
        2,
        "the camera wasn't asked for the file that can't fit"
    );
    assert_eq!(files_under(&dest), ["IMG_0003.DNG"]);
}

#[tokio::test]
async fn a_file_that_changed_on_the_camera_is_not_saved_or_deleted() {
    let tmp = tempfile::tempdir().unwrap();
    let cam = camera(tmp.path(), MockOptions::default());
    let files = all(&cam);
    // B grows after the catalogue was read: the size check must catch it.
    let path = cam.mock.root().join(B);
    let mut grown = fs::read(&path).unwrap();
    grown.extend_from_slice(&[0; 10]);
    fs::write(&path, grown).unwrap();
    let dest = tmp.path().join("Pictures");
    let run = transfer(
        cam.clone(),
        media(&tmp.path().join("cache")),
        files.clone(),
        request(
            &files,
            TransferMode::Move,
            &dest,
            FolderLayout::Flat,
            ConflictPolicy::SkipIdentical,
        ),
    )
    .await;
    assert_eq!(
        run.statuses(),
        [FileStatus::Moved, FileStatus::Failed, FileStatus::Moved]
    );
    assert!(cam.has(B));
    assert!(!dest.join("IMG_0002.JPG").exists());
    assert_no_temp_files(&dest);
}

#[tokio::test]
async fn delete_files_reports_each_failure_and_forgets_the_cache() {
    let tmp = tempfile::tempdir().unwrap();
    let cam = camera(tmp.path(), MockOptions::default());
    let media = media(&tmp.path().join("cache"));
    let files = all(&cam);
    cam.mock.set_protected(files[1].handle, true).unwrap();
    // C vanished from the camera since it was listed.
    fs::remove_file(cam.mock.root().join(C)).unwrap();
    let key = cam.cache_key();
    for f in &files {
        media
            .cache()
            .put(CacheKind::Thumb, &key, f, b"thumb")
            .await
            .unwrap();
    }

    let mut twice = files.clone();
    twice.push(files[0].clone());
    let outcome = delete_files(cam.as_ref(), &media, &twice).await;
    assert_eq!(outcome.deleted, [files[0].handle, files[2].handle]);
    assert_eq!(outcome.failed.len(), 1);
    assert_eq!(outcome.failed[0].handle, files[1].handle);
    assert_eq!(outcome.failed[0].filename, "IMG_0002.JPG");
    assert_eq!(
        outcome.failed[0].message,
        "This file is protected on the camera."
    );
    assert_eq!(outcome.failed[0].kind, ErrorKind::WriteProtected);
    assert!(!cam.has(A) && cam.has(B));
    assert_eq!(cam.calls.deletes(), 3, "each file once");
    let cache = media.cache();
    assert_eq!(cache.get(CacheKind::Thumb, &key, &files[0]).await, None);
    assert_eq!(cache.get(CacheKind::Thumb, &key, &files[2]).await, None);
    assert!(
        cache.get(CacheKind::Thumb, &key, &files[1]).await.is_some(),
        "a file still on the camera keeps its thumbnail"
    );
}

/// A camera (or MTP device) that lists a file as protected but would still delete it over
/// USB: the catalogue entry says protected, the file underneath isn't locked.
fn protected_in_the_catalogue(cam: &Probe, relative: &str) -> CameraFile {
    let mut file = cam.file(relative);
    assert!(!file.protected);
    file.protected = true;
    file
}

#[tokio::test]
async fn protected_files_are_never_sent_to_delete() {
    let tmp = tempfile::tempdir().unwrap();
    let cam = camera(tmp.path(), MockOptions::default());
    let media = media(&tmp.path().join("cache"));
    let files = vec![cam.file(A), protected_in_the_catalogue(&cam, B)];
    let outcome = delete_files(cam.as_ref(), &media, &files).await;
    assert_eq!(outcome.deleted, [files[0].handle]);
    assert_eq!(outcome.failed.len(), 1);
    let failure = &outcome.failed[0];
    assert_eq!(
        (failure.handle, failure.kind, failure.message.as_str()),
        (
            files[1].handle,
            ErrorKind::WriteProtected,
            "This file is protected on the camera."
        )
    );
    assert!(failure.detail.as_deref().unwrap().contains("didn't ask"));
    assert_eq!(
        cam.calls.deletes(),
        1,
        "only the unprotected file was asked for"
    );
    assert!(
        cam.has(B),
        "the protected file stays even on a lenient camera"
    );
}

#[tokio::test]
async fn moving_a_protected_file_copies_it_and_never_asks_to_delete() {
    let tmp = tempfile::tempdir().unwrap();
    let cam = camera(tmp.path(), MockOptions::default());
    let files = vec![cam.file(A), protected_in_the_catalogue(&cam, B)];
    let dest = tmp.path().join("Pictures");
    let run = transfer(
        cam.clone(),
        media(&tmp.path().join("cache")),
        files.clone(),
        request(
            &files,
            TransferMode::Move,
            &dest,
            FolderLayout::Flat,
            ConflictPolicy::SkipIdentical,
        ),
    )
    .await;
    assert_eq!(
        run.statuses(),
        [FileStatus::Moved, FileStatus::CopiedNotDeleted]
    );
    assert_eq!(cam.calls.deletes(), 1);
    assert!(!cam.has(A) && cam.has(B));
    assert_eq!(
        fs::read(dest.join("IMG_0002.JPG")).unwrap(),
        bytes(1_500_000, 2)
    );
    let kept = &run.outcome.failures;
    assert_eq!(kept.len(), 1);
    assert_eq!(
        (kept[0].handle, kept[0].kind),
        (files[1].handle, ErrorKind::WriteProtected)
    );
    assert_eq!(
        kept[0].message,
        "Copied, and kept on the camera because it's protected there."
    );
    assert_eq!(run.outcome.removed_handles, [files[0].handle]);
}

#[tokio::test]
async fn delete_files_stops_asking_a_camera_that_cant_delete() {
    let tmp = tempfile::tempdir().unwrap();
    let cam = camera(
        tmp.path(),
        MockOptions {
            can_delete: false,
            ..MockOptions::default()
        },
    );
    let files = all(&cam);
    let outcome = delete_files(cam.as_ref(), &media(&tmp.path().join("cache")), &files).await;
    assert!(outcome.deleted.is_empty());
    assert_eq!(outcome.failed.len(), 3);
    assert!(outcome.failed.iter().all(|f| f.message
        == "This camera doesn't allow deleting files over USB."
        && f.kind == ErrorKind::Unsupported));
    assert_eq!(cam.calls.deletes(), 1);
}

#[tokio::test]
async fn delete_files_after_a_disconnect_fails_fast() {
    let tmp = tempfile::tempdir().unwrap();
    let cam = camera(tmp.path(), MockOptions::default());
    let files = all(&cam);
    cam.mock.simulate_disconnect();
    let outcome = delete_files(cam.as_ref(), &media(&tmp.path().join("cache")), &files).await;
    assert_eq!(outcome.failed.len(), 3);
    assert!(outcome
        .failed
        .iter()
        .all(|f| f.message == "The camera was disconnected." && f.kind == ErrorKind::Disconnected));
    assert_eq!(cam.calls.deletes(), 1);
    assert_eq!(cam.calls.details.load(Ordering::SeqCst), 0);
}

/// Photos often go to exFAT or FAT memory cards and drives, which have no hard links, so
/// files are placed through an exclusive placeholder instead. Point
/// `OPENPTP_TEST_NO_HARDLINKS_DIR` at a folder on such a volume to run this, for example a
/// mounted disk image: `hdiutil create -size 40m -fs ExFAT -volname T t.dmg`, then
/// `hdiutil attach t.dmg` on macOS.
#[tokio::test]
#[ignore = "needs OPENPTP_TEST_NO_HARDLINKS_DIR on a volume without hard links"]
async fn transfers_work_on_volumes_without_hard_links() {
    let Some(volume) = std::env::var_os("OPENPTP_TEST_NO_HARDLINKS_DIR") else {
        eprintln!("skipped: OPENPTP_TEST_NO_HARDLINKS_DIR isn't set");
        return;
    };
    let volume = std::path::PathBuf::from(volume);
    let probe = volume.join("openptp-link-probe");
    fs::write(&probe, b"x").unwrap();
    let linked = fs::hard_link(&probe, volume.join("openptp-link-probe-2"));
    let _ = fs::remove_file(volume.join("openptp-link-probe-2"));
    fs::remove_file(&probe).unwrap();
    assert!(
        linked.is_err(),
        "this volume supports hard links, so it tests nothing new"
    );

    let tmp = tempfile::tempdir().unwrap();
    let cam = camera(tmp.path(), MockOptions::default());
    let files = all(&cam);
    let dest = tempfile::tempdir_in(&volume).unwrap();
    let media = media(&tmp.path().join("cache"));
    // macOS keeps extended attributes on these volumes in "._" companion files.
    let photos = |dir: &std::path::Path| -> Vec<String> {
        files_under(dir)
            .into_iter()
            .filter(|n| !n.rsplit('/').next().unwrap_or(n).starts_with("._"))
            .collect()
    };
    let copy = |conflict| {
        let files = files.clone();
        let req = request(
            &files,
            TransferMode::Copy,
            dest.path(),
            FolderLayout::ByDate,
            conflict,
        );
        transfer(cam.clone(), media.clone(), files, req)
    };

    assert_eq!(copy(ConflictPolicy::SkipIdentical).await.outcome.copied, 3);
    assert_eq!(copy(ConflictPolicy::SkipIdentical).await.outcome.skipped, 3);
    assert_eq!(copy(ConflictPolicy::Rename).await.outcome.copied, 3);
    let overwritten = copy(ConflictPolicy::Overwrite).await;
    assert_eq!(overwritten.outcome.copied, 3);
    assert_eq!(
        photos(dest.path()),
        [
            "2026-11-01/IMG_0001-1.JPG",
            "2026-11-01/IMG_0001.JPG",
            "2026-11-01/IMG_0002-1.JPG",
            "2026-11-01/IMG_0002.JPG",
            "2026-11-01/IMG_0003-1.DNG",
            "2026-11-01/IMG_0003.DNG",
        ]
    );
    for (relative, path) in [A, B, C].iter().zip(&overwritten.outcome.saved_paths) {
        assert_eq!(
            fs::read(path).unwrap(),
            fs::read(cam.mock.root().join(relative)).unwrap()
        );
    }

    let moved = transfer(
        cam.clone(),
        media.clone(),
        files.clone(),
        request(
            &files,
            TransferMode::Move,
            dest.path(),
            FolderLayout::ByDate,
            ConflictPolicy::SkipIdentical,
        ),
    )
    .await;
    assert_eq!(moved.outcome.moved, 3, "identical by bytes, so moved");
    assert!(!cam.has(A) && !cam.has(B) && !cam.has(C));
    assert_eq!(photos(dest.path()).len(), 6, "nothing new was written");
    assert_no_temp_files(dest.path());
}
