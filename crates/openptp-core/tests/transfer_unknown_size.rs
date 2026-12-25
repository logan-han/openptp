//! Files the camera gave no exact size for. A 32-bit ObjectInfo says 0xFFFFFFFF for anything
//! of 4 GiB or more, and a camera without GetObjectPropValue has no 64-bit size to add, so
//! the length that arrives is all there is. Copy keeps it; Move deletes only once the end of
//! the file is confirmed.

mod media_support;

use std::fs;
use std::sync::Arc;

use openptp_core::camera::mock::MockOptions;
use openptp_core::model::{
    CameraFile, ConflictPolicy, FileStatus, FolderLayout, TransferMode, SATURATED_SIZE,
};
use openptp_core::{CancelToken, ErrorKind};

use media_support::{
    assert_no_temp_files, bytes, dated_camera, files_under, local, media, request, transfer, Probe,
};

const MOVIE: &str = "Internal memory/DCIM/100MEDIA/MVI_0001.MOV";
const LEN: usize = 90_000;

fn camera(root: &std::path::Path, opts: MockOptions) -> Arc<Probe> {
    dated_camera(
        &root.join("camera"),
        vec![(MOVIE.into(), bytes(LEN, 4), local(2026, 11, 2, 18, 0, 0))],
        opts,
    )
}

/// The catalogue entry as such a camera lists it.
fn without_size(cam: &Probe) -> CameraFile {
    let mut file = cam.file(MOVIE);
    file.size = SATURATED_SIZE;
    assert_eq!(file.exact_size(), None);
    file
}

async fn run(
    cam: &Arc<Probe>,
    dir: &std::path::Path,
    file: CameraFile,
    mode: TransferMode,
) -> media_support::Run {
    let files = vec![file];
    transfer(
        cam.clone(),
        media(&dir.join("cache")),
        files.clone(),
        request(
            &files,
            mode,
            &dir.join("Pictures"),
            FolderLayout::Flat,
            ConflictPolicy::SkipIdentical,
        ),
    )
    .await
}

#[tokio::test]
async fn copy_keeps_what_the_camera_sent() {
    let tmp = tempfile::tempdir().unwrap();
    let cam = camera(tmp.path(), MockOptions::default());
    let run = run(&cam, tmp.path(), without_size(&cam), TransferMode::Copy).await;
    assert_eq!(run.statuses(), [FileStatus::Copied], "{:?}", run.done());
    assert_eq!(run.on_computer(), [true], "its end was confirmed");
    let saved = tmp.path().join("Pictures").join("MVI_0001.MOV");
    assert_eq!(fs::read(&saved).unwrap(), bytes(LEN, 4));
    assert_eq!(run.outcome.bytes_transferred, LEN as u64);
    assert!(run.outcome.failures.is_empty());
    assert_eq!(run.done()[0].3, None, "the read past the end confirmed it");
}

#[tokio::test]
async fn a_copy_whose_end_cant_be_checked_says_so() {
    let tmp = tempfile::tempdir().unwrap();
    let cam = camera(
        tmp.path(),
        MockOptions {
            can_partial_read: false,
            ..MockOptions::default()
        },
    );
    let copied = run(&cam, tmp.path(), without_size(&cam), TransferMode::Copy).await;
    let done = copied.done();
    assert_eq!(copied.statuses(), [FileStatus::Copied], "{done:?}");
    assert_eq!(copied.on_computer(), [false], "it might be cut short");
    let note = done[0].3.as_deref().expect("a note");
    assert!(note.contains("didn't report the file's size"), "{note}");
    assert!(note.contains("couldn't check"), "{note}");
    assert!(!note.contains("MVI_0001"), "it names no file: {note}");
    let saved = tmp.path().join("Pictures").join("MVI_0001.MOV");
    assert_eq!(fs::read(&saved).unwrap(), bytes(LEN, 4), "the copy is kept");
    assert!(copied.outcome.failures.is_empty(), "a copy isn't a failure");
    assert_eq!(copied.outcome.copied, 1);

    // That note matters more than why the file has a number, which its path shows anyway.
    fs::write(&saved, bytes(LEN, 9)).unwrap();
    let again = run(&cam, tmp.path(), without_size(&cam), TransferMode::Copy).await;
    let (_, status, path, note) = again.done().remove(0);
    assert_eq!(status, FileStatus::Copied);
    assert!(path.unwrap().ends_with("MVI_0001-1.MOV"));
    assert!(note.unwrap().contains("didn't report the file's size"));
}

#[tokio::test]
async fn move_deletes_once_a_read_past_the_end_comes_back_empty() {
    let tmp = tempfile::tempdir().unwrap();
    let cam = camera(tmp.path(), MockOptions::default());
    let run = run(&cam, tmp.path(), without_size(&cam), TransferMode::Move).await;
    assert_eq!(run.statuses(), [FileStatus::Moved], "{:?}", run.done());
    assert!(!cam.has(MOVIE));
    assert_eq!(
        fs::read(tmp.path().join("Pictures").join("MVI_0001.MOV")).unwrap(),
        bytes(LEN, 4)
    );
}

#[tokio::test]
async fn move_keeps_the_camera_copy_when_the_end_cant_be_checked() {
    let tmp = tempfile::tempdir().unwrap();
    let cam = camera(
        tmp.path(),
        MockOptions {
            can_partial_read: false,
            ..MockOptions::default()
        },
    );
    let run = run(&cam, tmp.path(), without_size(&cam), TransferMode::Move).await;
    assert_eq!(run.statuses(), [FileStatus::CopiedNotDeleted]);
    assert_eq!(run.on_computer(), [false]);
    assert!(
        cam.has(MOVIE),
        "nothing confirmed the copy, so the camera keeps it"
    );
    assert_eq!(cam.calls.deletes(), 0);
    assert_eq!(
        fs::read(tmp.path().join("Pictures").join("MVI_0001.MOV")).unwrap(),
        bytes(LEN, 4),
        "the copy is on the computer"
    );
    let kept = &run.outcome.failures;
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].kind, ErrorKind::Protocol);
    assert!(kept[0].message.contains("didn't report this file's size"));
    assert!(kept[0].detail.as_deref().unwrap().contains("90000"));
}

#[tokio::test]
async fn a_copy_that_stopped_early_is_discarded() {
    let tmp = tempfile::tempdir().unwrap();
    let cam = camera(tmp.path(), MockOptions::default());
    cam.cut_downloads_at(60_000);
    for mode in [TransferMode::Copy, TransferMode::Move] {
        let run = run(&cam, tmp.path(), without_size(&cam), mode).await;
        assert_eq!(run.statuses(), [FileStatus::Failed], "{mode:?}");
        let failure = &run.outcome.failures[0];
        assert_eq!(failure.kind, ErrorKind::Protocol);
        assert_eq!(
            failure.message,
            "The camera stopped sending the file before the end."
        );
        assert!(cam.has(MOVIE));
        assert!(files_under(&tmp.path().join("Pictures")).is_empty());
        assert_no_temp_files(&tmp.path().join("Pictures"));
    }
    assert_eq!(cam.calls.deletes(), 0);
}

#[tokio::test]
async fn the_cache_keeps_an_original_without_a_size() {
    let tmp = tempfile::tempdir().unwrap();
    let cam = camera(tmp.path(), MockOptions::default());
    let media = media(&tmp.path().join("cache"));
    let file = without_size(&cam);
    let path = media
        .original(cam.as_ref(), &file, &CancelToken::new())
        .await
        .unwrap();
    assert_eq!(fs::read(&path).unwrap(), bytes(LEN, 4));
    let again = media
        .original(cam.as_ref(), &file, &CancelToken::new())
        .await
        .unwrap();
    assert_eq!(again, path);
    assert_eq!(
        cam.calls.downloads(),
        1,
        "the cached copy counts as complete"
    );
}
