//! Copy and move jobs end to end against a MockCamera: layouts, mtimes, events, deleting
//! only after the copy is in place, cancelling, disconnects, cache reuse and throttling.

mod media_support;

use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use openptp_core::camera::mock::MockOptions;
use openptp_core::model::{
    CameraFile, ConflictPolicy, FileStatus, FolderLayout, TransferEvent, TransferMode,
};
use openptp_core::CancelToken;

use media_support::{
    about_the_same, assert_no_temp_files, bytes, dated_camera, files_under, local, media, mtime_of,
    path_buf, request, transfer, transfer_with, Probe,
};

const A: &str = "Internal memory/DCIM/100MEDIA/IMG_0001.JPG";
const B: &str = "Internal memory/DCIM/100MEDIA/IMG_0002.DNG";
const C: &str = "SD card/DCIM/101MEDIA/IMG_0003.JPG";

fn camera(root: &Path, opts: MockOptions) -> Arc<Probe> {
    dated_camera(
        &root.join("camera"),
        vec![
            (A.into(), bytes(300_000, 1), local(2026, 11, 1, 9, 30, 0)),
            (B.into(), bytes(2_500_000, 2), local(2026, 11, 1, 9, 30, 5)),
            (C.into(), bytes(100_000, 3), local(2026, 11, 2, 23, 59, 59)),
        ],
        opts,
    )
}

fn all(cam: &Probe) -> Vec<CameraFile> {
    vec![cam.file(A), cam.file(B), cam.file(C)]
}

fn on_camera(cam: &Probe, path: &str) -> Vec<u8> {
    fs::read(cam.mock.root().join(path)).unwrap()
}

#[tokio::test]
async fn copy_files_by_date_with_capture_times() {
    let tmp = tempfile::tempdir().unwrap();
    let cam = camera(tmp.path(), MockOptions::default());
    let files = all(&cam);
    let dest = tmp.path().join("Pictures");
    let run = transfer(
        cam.clone(),
        media(&tmp.path().join("cache")),
        files.clone(),
        request(
            &files,
            TransferMode::Copy,
            &dest,
            FolderLayout::ByDate,
            ConflictPolicy::SkipIdentical,
        ),
    )
    .await;

    let total: u64 = files.iter().map(|f| f.size).sum();
    let o = &run.outcome;
    assert_eq!(
        (o.copied, o.moved, o.skipped, o.not_deleted, o.failed),
        (3, 0, 0, 0, 0)
    );
    assert_eq!(o.bytes_transferred, total);
    assert!(!o.cancelled);
    assert!(o.removed_handles.is_empty());
    assert_eq!(o.job_id, "job-1");
    assert_eq!(o.destination_dir, dest.to_string_lossy());
    let expected = [
        dest.join("2026-11-01").join("IMG_0001.JPG"),
        dest.join("2026-11-01").join("IMG_0002.DNG"),
        dest.join("2026-11-02").join("IMG_0003.JPG"),
    ];
    assert_eq!(
        o.saved_paths,
        expected
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
    );
    for (path, (relative, time)) in expected.iter().zip([
        (A, local(2026, 11, 1, 9, 30, 0)),
        (B, local(2026, 11, 1, 9, 30, 5)),
        (C, local(2026, 11, 2, 23, 59, 59)),
    ]) {
        assert_eq!(fs::read(path).unwrap(), on_camera(&cam, relative));
        assert!(
            about_the_same(mtime_of(path), time),
            "{} has the capture time",
            path.display()
        );
        assert!(cam.has(relative), "copying leaves the camera alone");
    }
    assert_eq!(cam.calls.deletes(), 0);
    assert_no_temp_files(&dest);

    // Events: Started, progress, one FileDone per file in order, Finished.
    match run.events.first() {
        Some(TransferEvent::Started {
            job_id,
            file_count,
            bytes_total,
        }) => {
            assert_eq!(
                (job_id.as_str(), *file_count, *bytes_total),
                ("job-1", 3, total)
            );
        }
        other => panic!("first event {other:?}"),
    }
    match run.events.last() {
        Some(TransferEvent::Finished { outcome, .. }) => assert_eq!(outcome, o),
        other => panic!("last event {other:?}"),
    }
    let done = run.done();
    assert_eq!(
        done.iter().map(|d| d.0).collect::<Vec<_>>(),
        files.iter().map(|f| f.handle).collect::<Vec<_>>()
    );
    assert!(done
        .iter()
        .all(|d| d.1 == FileStatus::Copied && d.3.is_none()));
    assert_eq!(
        done.iter().map(|d| path_buf(&d.2)).collect::<Vec<_>>(),
        expected
    );
    let mut last = 0;
    for event in &run.events {
        if let TransferEvent::Progress {
            bytes_done,
            bytes_total,
            file_index,
            file_count,
            file_bytes_done,
            file_bytes_total,
            ..
        } = event
        {
            assert!(*bytes_done >= last, "progress never goes back");
            assert!(*bytes_done <= *bytes_total && *bytes_total == total);
            assert!(*file_index < *file_count);
            assert!(file_bytes_done <= file_bytes_total);
            last = *bytes_done;
        }
    }
    assert!(run.progress_count() >= 1);
}

#[tokio::test]
async fn every_layout_puts_files_where_expected() {
    let tmp = tempfile::tempdir().unwrap();
    let cam = camera(tmp.path(), MockOptions::default());
    let files = all(&cam);
    let media = media(&tmp.path().join("cache"));
    let cases = [
        (
            FolderLayout::Flat,
            vec!["IMG_0001.JPG", "IMG_0002.DNG", "IMG_0003.JPG"],
        ),
        (
            FolderLayout::ByYearThenDate,
            vec![
                "2026/2026-11-01/IMG_0001.JPG",
                "2026/2026-11-01/IMG_0002.DNG",
                "2026/2026-11-02/IMG_0003.JPG",
            ],
        ),
        (
            FolderLayout::CameraFolders,
            vec![
                "100MEDIA/IMG_0001.JPG",
                "100MEDIA/IMG_0002.DNG",
                "101MEDIA/IMG_0003.JPG",
            ],
        ),
    ];
    for (layout, expected) in cases {
        let dest = tmp.path().join(format!("{layout:?}"));
        let run = transfer(
            cam.clone(),
            media.clone(),
            files.clone(),
            request(
                &files,
                TransferMode::Copy,
                &dest,
                layout,
                ConflictPolicy::SkipIdentical,
            ),
        )
        .await;
        assert_eq!(run.outcome.copied, 3, "{layout:?}");
        assert_eq!(files_under(&dest), expected, "{layout:?}");
    }
}

#[tokio::test]
async fn move_copies_then_deletes_from_the_camera() {
    let tmp = tempfile::tempdir().unwrap();
    let cam = camera(tmp.path(), MockOptions::default());
    let files = all(&cam);
    let originals: Vec<Vec<u8>> = [A, B, C].iter().map(|p| on_camera(&cam, p)).collect();
    let dest = tmp.path().join("Pictures");

    // At every delete, the computer's copy must already be complete under its final name.
    let seen_at_delete = Arc::new(Mutex::new(Vec::new()));
    {
        let (seen, dest, files) = (seen_at_delete.clone(), dest.clone(), files.clone());
        cam.before_delete(move |handle| {
            let file = files.iter().find(|f| f.handle == handle).unwrap();
            let local = dest.join(&file.filename);
            let complete = fs::metadata(&local).is_ok_and(|m| m.len() == file.size);
            let parts = files_under(&dest)
                .iter()
                .filter(|n| n.ends_with(".openptp-part"))
                .count();
            seen.lock().unwrap().push((handle, complete, parts));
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
    let o = &run.outcome;
    assert_eq!((o.moved, o.failed, o.not_deleted), (3, 0, 0));
    assert_eq!(
        o.removed_handles,
        files.iter().map(|f| f.handle).collect::<Vec<_>>()
    );
    assert_eq!(run.statuses(), [FileStatus::Moved; 3]);
    for ((relative, file), bytes) in [A, B, C].iter().zip(&files).zip(&originals) {
        assert!(!cam.has(relative), "{relative} left the camera");
        assert_eq!(&fs::read(dest.join(&file.filename)).unwrap(), bytes);
    }
    let seen = seen_at_delete.lock().unwrap().clone();
    assert_eq!(seen.len(), 3);
    for (handle, complete, parts) in seen {
        assert!(
            complete,
            "handle {handle}: deleted before the copy was in place"
        );
        assert_eq!(
            parts, 0,
            "handle {handle}: deleted while a part file existed"
        );
    }
    assert_no_temp_files(&dest);
}

#[tokio::test]
async fn cancelling_mid_file_stops_cleanly() {
    let tmp = tempfile::tempdir().unwrap();
    let cam = dated_camera(
        &tmp.path().join("camera"),
        vec![
            (
                A.into(),
                bytes(3 * 1024 * 1024, 1),
                local(2026, 11, 1, 9, 0, 0),
            ),
            (
                B.into(),
                bytes(3 * 1024 * 1024, 2),
                local(2026, 11, 1, 9, 0, 1),
            ),
            (
                C.into(),
                bytes(3 * 1024 * 1024, 3),
                local(2026, 11, 1, 9, 0, 2),
            ),
        ],
        MockOptions {
            latency: Duration::from_millis(2),
            ..MockOptions::default()
        },
    );
    let files = all(&cam);
    let dest = tmp.path().join("Pictures");
    let cancel = CancelToken::new();
    {
        // Cancel while the second file is coming in, after its second chunk.
        let (trigger, second) = (cancel.clone(), cam.handle(B));
        cam.on_chunk(move |handle, chunk| {
            if handle == second && chunk == 1 {
                trigger.cancel();
            }
            Ok(())
        });
    }
    let run = transfer_with(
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
        cancel,
        |_| {},
    )
    .await;
    let o = &run.outcome;
    assert!(o.cancelled);
    assert_eq!((o.moved, o.failed), (1, 0), "the first file stays moved");
    assert_eq!(o.removed_handles, [files[0].handle]);
    assert_eq!(run.done().len(), 1, "no FileDone for the cancelled file");
    assert!(!cam.has(A));
    assert!(cam.has(B) && cam.has(C), "nothing else touched the camera");
    assert_eq!(files_under(&dest), ["IMG_0001.JPG"]);
    assert_no_temp_files(&dest);
    assert_eq!(cam.calls.downloads(), 2, "the third file never started");
    assert!(matches!(
        run.events.last(),
        Some(TransferEvent::Finished { outcome, .. }) if outcome.cancelled
    ));
}

#[tokio::test]
async fn cancelling_before_the_start_does_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let cam = camera(tmp.path(), MockOptions::default());
    let files = all(&cam);
    let cancel = CancelToken::new();
    cancel.cancel();
    let dest = tmp.path().join("Pictures");
    let run = transfer_with(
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
        cancel,
        |_| {},
    )
    .await;
    assert!(run.outcome.cancelled);
    assert_eq!(run.done().len(), 0);
    assert_eq!(cam.calls.downloads() + cam.calls.deletes(), 0);
    assert!(files_under(&dest).is_empty());
}

#[tokio::test]
async fn a_disconnect_fails_the_remaining_files_fast() {
    let tmp = tempfile::tempdir().unwrap();
    let cam = camera(tmp.path(), MockOptions::default());
    let files = all(&cam);
    let dest = tmp.path().join("Pictures");
    let first = files[0].handle;
    let unplug = cam.clone();
    let run = transfer_with(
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
        CancelToken::new(),
        move |event| {
            if matches!(event, TransferEvent::FileDone { handle, .. } if *handle == first) {
                unplug.mock.simulate_disconnect();
            }
        },
    )
    .await;
    let done = run.done();
    assert_eq!(
        done.iter().map(|d| d.1).collect::<Vec<_>>(),
        [FileStatus::Moved, FileStatus::Failed, FileStatus::Failed]
    );
    for failed in &done[1..] {
        assert_eq!(failed.3.as_deref(), Some("The camera was disconnected."));
        assert_eq!(failed.2, None);
    }
    assert_eq!(
        cam.calls.downloads(),
        2,
        "the last file never asked the camera"
    );
    let o = &run.outcome;
    assert_eq!((o.moved, o.failed), (1, 2));
    assert_eq!(
        o.failures.iter().map(|f| f.handle).collect::<Vec<_>>(),
        [files[1].handle, files[2].handle]
    );
    assert_eq!(files_under(&dest), ["IMG_0001.JPG"]);
    assert_no_temp_files(&dest);
}

#[tokio::test]
async fn cached_originals_are_copied_instead_of_downloaded() {
    let tmp = tempfile::tempdir().unwrap();
    let cam = camera(tmp.path(), MockOptions::default());
    let media = media(&tmp.path().join("cache"));
    let files = all(&cam);
    media
        .original(cam.as_ref(), &files[1], &CancelToken::new())
        .await
        .unwrap();
    assert_eq!(cam.calls.downloads(), 1);
    let dest = tmp.path().join("Pictures");
    let run = transfer(
        cam.clone(),
        media,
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
    assert_eq!(run.outcome.copied, 3);
    assert_eq!(
        cam.calls.downloads(),
        3,
        "only the two uncached files were downloaded"
    );
    let copied = dest.join("IMG_0002.DNG");
    assert_eq!(fs::read(&copied).unwrap(), on_camera(&cam, B));
    assert!(about_the_same(
        mtime_of(&copied),
        local(2026, 11, 1, 9, 30, 5)
    ));
}

#[tokio::test]
async fn progress_is_throttled() {
    let tmp = tempfile::tempdir().unwrap();
    let files: Vec<(String, Vec<u8>, std::time::SystemTime)> = (0..40)
        .map(|i| {
            (
                format!("Internal memory/DCIM/100MEDIA/IMG_{:04}.JPG", i + 1),
                bytes(20_000, i as u8),
                local(2026, 11, 1, 10, 0, 0),
            )
        })
        .collect();
    let cam = dated_camera(&tmp.path().join("camera"), files, MockOptions::default());
    let listed = cam.mock.files();
    assert_eq!(listed.len(), 40);
    let started = Instant::now();
    let run = transfer(
        cam.clone(),
        media(&tmp.path().join("cache")),
        listed.clone(),
        request(
            &listed,
            TransferMode::Copy,
            &tmp.path().join("Pictures"),
            FolderLayout::Flat,
            ConflictPolicy::SkipIdentical,
        ),
    )
    .await;
    let elapsed = started.elapsed();
    assert_eq!(run.outcome.copied, 40);
    assert_eq!(run.done().len(), 40, "every file is reported");
    let allowed = 1 + (elapsed.as_millis() / 100) as usize + 1;
    assert!(
        run.progress_count() <= allowed,
        "{} progress events in {elapsed:?}",
        run.progress_count()
    );
}

#[tokio::test]
async fn files_listed_twice_are_transferred_once() {
    let tmp = tempfile::tempdir().unwrap();
    let cam = camera(tmp.path(), MockOptions::default());
    let file = cam.file(A);
    let files = vec![file.clone(), file.clone()];
    let run = transfer(
        cam.clone(),
        media(&tmp.path().join("cache")),
        files.clone(),
        request(
            &files,
            TransferMode::Move,
            &tmp.path().join("Pictures"),
            FolderLayout::Flat,
            ConflictPolicy::SkipIdentical,
        ),
    )
    .await;
    assert_eq!(run.outcome.moved, 1);
    assert_eq!(run.outcome.failed, 0);
    assert_eq!(run.done().len(), 1);
    assert!(matches!(
        run.events.first(),
        Some(TransferEvent::Started { file_count: 1, .. })
    ));
}

#[tokio::test]
async fn unusable_destinations_fail_every_file_without_touching_the_camera() {
    let tmp = tempfile::tempdir().unwrap();
    let cam = camera(tmp.path(), MockOptions::default());
    let files = all(&cam);
    for (destination, message) in [
        ("", "Choose a destination folder first."),
        (
            "Pictures/OpenPTP",
            "The destination folder needs to be a full path, such as ",
        ),
    ] {
        let mut req = request(
            &files,
            TransferMode::Move,
            Path::new(destination),
            FolderLayout::ByDate,
            ConflictPolicy::SkipIdentical,
        );
        req.destination_dir = destination.into();
        let run = transfer(
            cam.clone(),
            media(&tmp.path().join("cache")),
            files.clone(),
            req,
        )
        .await;
        assert_eq!(run.outcome.failed, 3, "{destination:?}");
        assert!(run
            .done()
            .iter()
            .all(|d| d.1 == FileStatus::Failed
                && d.3.as_deref().is_some_and(|m| m.starts_with(message))));
    }
    assert_eq!(
        cam.calls.downloads()
            + cam.calls.deletes()
            + cam.calls.details.load(std::sync::atomic::Ordering::SeqCst),
        0
    );
    assert!(cam.has(A) && cam.has(B) && cam.has(C));
}
