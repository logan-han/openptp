//! Conflict policies, and moves onto files that are already at the destination.

mod media_support;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use openptp_core::camera::mock::MockOptions;
use openptp_core::media::MediaService;
use openptp_core::model::{CameraFile, ConflictPolicy, FileStatus, FolderLayout, TransferMode};
use openptp_core::CancelToken;

use media_support::{
    about_the_same, assert_no_temp_files, bytes, dated_camera, files_under, local, media, mtime_of,
    path_buf, request, set_mtime, transfer, Probe, Run,
};

const A: &str = "Internal memory/DCIM/100MEDIA/IMG_0001.JPG";
const SIZE: usize = 50_000;

struct Setup {
    _tmp: tempfile::TempDir,
    cam: Arc<Probe>,
    media: Arc<MediaService>,
    dest: PathBuf,
    file: CameraFile,
    camera_bytes: Vec<u8>,
}

fn setup() -> Setup {
    let tmp = tempfile::tempdir().unwrap();
    let camera_bytes = bytes(SIZE, 1);
    let cam = dated_camera(
        &tmp.path().join("camera"),
        vec![(A.into(), camera_bytes.clone(), local(2026, 11, 1, 9, 30, 0))],
        MockOptions::default(),
    );
    let dest = tmp.path().join("Pictures");
    fs::create_dir_all(&dest).unwrap();
    Setup {
        media: media(&tmp.path().join("cache")),
        file: cam.file(A),
        cam,
        dest,
        camera_bytes,
        _tmp: tmp,
    }
}

impl Setup {
    async fn run(&self, mode: TransferMode, conflict: ConflictPolicy) -> Run {
        let files = vec![self.file.clone()];
        transfer(
            self.cam.clone(),
            self.media.clone(),
            files.clone(),
            request(&files, mode, &self.dest, FolderLayout::Flat, conflict),
        )
        .await
    }

    fn existing(&self, name: &str, data: &[u8]) -> PathBuf {
        let path = self.dest.join(name);
        fs::write(&path, data).unwrap();
        path
    }

    fn only(&self, run: &Run) -> (FileStatus, PathBuf, Option<String>) {
        let done = run.done();
        assert_eq!(done.len(), 1);
        let (_, status, path, message) = done.into_iter().next().unwrap();
        (status, path_buf(&path), message)
    }

    fn read(&self, name: &str) -> Vec<u8> {
        fs::read(self.dest.join(name)).unwrap()
    }
}

fn names(dir: &Path) -> Vec<String> {
    files_under(dir)
}

#[tokio::test]
async fn skip_identical_skips_an_earlier_import_without_downloading() {
    let s = setup();
    // Same name and size, and the capture time OpenPTP gave it when it saved it.
    let existing = s.existing("IMG_0001.JPG", &s.camera_bytes);
    set_mtime(&existing, local(2026, 11, 1, 9, 30, 0));
    let run = s
        .run(TransferMode::Copy, ConflictPolicy::SkipIdentical)
        .await;
    let (status, path, message) = s.only(&run);
    assert_eq!(status, FileStatus::Skipped);
    assert_eq!(path, existing);
    assert_eq!(message, None);
    assert_eq!(s.cam.calls.downloads(), 0);
    assert_eq!(run.outcome.skipped, 1);
    assert_eq!(run.outcome.bytes_transferred, 0);
    assert_eq!(run.outcome.saved_paths, [existing.to_string_lossy()]);
}

#[tokio::test]
async fn skip_identical_compares_a_same_sized_file_it_didnt_save() {
    let s = setup();
    // Same name and size, other bytes, and not this photo's capture time: another photo.
    let existing = s.existing("IMG_0001.JPG", &bytes(SIZE, 9));
    let run = s
        .run(TransferMode::Copy, ConflictPolicy::SkipIdentical)
        .await;
    let (status, path, message) = s.only(&run);
    assert_eq!(status, FileStatus::Copied);
    assert_eq!(path, s.dest.join("IMG_0001-1.JPG"));
    assert!(message.unwrap().contains("IMG_0001-1.JPG"));
    assert_eq!(s.cam.calls.downloads(), 1, "downloaded to compare");
    assert_eq!(s.read("IMG_0001.JPG"), bytes(SIZE, 9), "left alone");
    assert_eq!(s.read("IMG_0001-1.JPG"), s.camera_bytes);
    assert_eq!(run.outcome.copied, 1);
    assert_eq!(run.outcome.bytes_transferred, SIZE as u64);

    // The same bytes without the capture time (copied by hand, say) are recognised by
    // content, and nothing new is written.
    fs::remove_file(s.dest.join("IMG_0001-1.JPG")).unwrap();
    fs::write(&existing, &s.camera_bytes).unwrap();
    let again = s
        .run(TransferMode::Copy, ConflictPolicy::SkipIdentical)
        .await;
    assert_eq!(s.only(&again).0, FileStatus::Skipped);
    assert_eq!(s.only(&again).1, existing);
    assert_eq!(names(&s.dest), ["IMG_0001.JPG"]);
    assert_no_temp_files(&s.dest);
}

#[tokio::test]
async fn a_second_body_with_the_same_file_name_and_size_is_kept() {
    // Two cameras of one model at one event, both saving fixed-size RAW files: body B's
    // DSCF1234.RAF has the name and size of body A's, already imported, but other bytes.
    const RAF: &str = "Internal memory/DCIM/100_FUJI/DSCF1234.RAF";
    let tmp = tempfile::tempdir().unwrap();
    let dest = tmp.path().join("Pictures");
    let media = media(&tmp.path().join("cache"));
    let a = bytes(60_000, 1);
    let b = bytes(60_000, 2);
    let body = |dir: &str, data: Vec<u8>, serial: &str, second: u32| {
        dated_camera(
            &tmp.path().join(dir),
            vec![(RAF.into(), data, local(2026, 11, 4, 14, 0, second))],
            MockOptions {
                serial: serial.into(),
                ..MockOptions::default()
            },
        )
    };
    let copy = |cam: Arc<Probe>| {
        let files = vec![cam.file(RAF)];
        let req = request(
            &files,
            TransferMode::Copy,
            &dest,
            FolderLayout::ByDate,
            ConflictPolicy::SkipIdentical,
        );
        transfer(cam, media.clone(), files, req)
    };
    let cam_a = body("a", a.clone(), "BODYA", 0);
    assert_eq!(copy(cam_a.clone()).await.statuses(), [FileStatus::Copied]);

    let cam_b = body("b", b.clone(), "BODYB", 7);
    let run = copy(cam_b.clone()).await;
    assert_eq!(run.statuses(), [FileStatus::Copied]);
    assert_eq!(cam_b.calls.downloads(), 1);
    let day = dest.join("2026-11-04");
    assert_eq!(fs::read(day.join("DSCF1234.RAF")).unwrap(), a);
    assert_eq!(fs::read(day.join("DSCF1234-1.RAF")).unwrap(), b);

    // Importing body A again finds its file without downloading it.
    let run = copy(cam_a.clone()).await;
    assert_eq!(run.statuses(), [FileStatus::Skipped]);
    assert_eq!(cam_a.calls.downloads(), 1);
}

#[tokio::test]
async fn a_move_that_cant_delete_compares_a_file_it_didnt_save() {
    let tmp = tempfile::tempdir().unwrap();
    let cam = dated_camera(
        &tmp.path().join("camera"),
        vec![(A.into(), bytes(30_000, 2), local(2026, 11, 4, 9, 0, 0))],
        MockOptions {
            can_delete: false,
            ..MockOptions::default()
        },
    );
    let dest = tmp.path().join("Pictures");
    let day = dest.join("2026-11-04");
    fs::create_dir_all(&day).unwrap();
    fs::write(day.join("IMG_0001.JPG"), bytes(30_000, 9)).unwrap();
    let files = vec![cam.file(A)];
    let run = transfer(
        cam.clone(),
        media(&tmp.path().join("cache")),
        files.clone(),
        request(
            &files,
            TransferMode::Move,
            &dest,
            FolderLayout::ByDate,
            ConflictPolicy::SkipIdentical,
        ),
    )
    .await;
    assert_eq!(run.statuses(), [FileStatus::CopiedNotDeleted]);
    assert_eq!(cam.calls.downloads(), 1);
    assert_eq!(cam.calls.deletes(), 0);
    assert_eq!(
        fs::read(day.join("IMG_0001-1.JPG")).unwrap(),
        bytes(30_000, 2)
    );
    assert_eq!(
        fs::read(day.join("IMG_0001.JPG")).unwrap(),
        bytes(30_000, 9)
    );
    assert!(cam.has(A));
}

/// Two camera files of one job that land on the same name, with Overwrite: both must
/// survive, since the first is already gone from the camera when the second arrives.
async fn overwrite_twice_in_one_job(second: &str, mode: TransferMode, layout: FolderLayout) {
    let tmp = tempfile::tempdir().unwrap();
    let first_bytes = bytes(40_000, 1);
    let second_bytes = bytes(41_000, 2);
    let cam = dated_camera(
        &tmp.path().join("camera"),
        vec![
            (A.into(), first_bytes.clone(), local(2026, 11, 1, 9, 0, 0)),
            (
                second.into(),
                second_bytes.clone(),
                local(2026, 11, 1, 9, 5, 0),
            ),
        ],
        MockOptions::default(),
    );
    let files = vec![cam.file(A), cam.file(second)];
    let dest = tmp.path().join("Pictures");
    let run = transfer(
        cam.clone(),
        media(&tmp.path().join("cache")),
        files.clone(),
        request(&files, mode, &dest, layout, ConflictPolicy::Overwrite),
    )
    .await;
    let on_disk: Vec<Vec<u8>> = files_under(&dest)
        .iter()
        .map(|f| fs::read(dest.join(f)).unwrap())
        .collect();
    assert_eq!(on_disk.len(), 2, "{:?}", files_under(&dest));
    assert!(on_disk.contains(&first_bytes), "the first photo survived");
    assert!(on_disk.contains(&second_bytes));
    let done = match mode {
        TransferMode::Copy => run.outcome.copied,
        TransferMode::Move => run.outcome.moved,
    };
    assert_eq!(done, 2, "the count matches the disk");
    assert_eq!(run.outcome.saved_paths.len(), 2);
    assert_ne!(run.outcome.saved_paths[0], run.outcome.saved_paths[1]);
    assert_no_temp_files(&dest);
}

#[tokio::test]
async fn overwrite_keeps_two_files_with_one_name_from_two_folders() {
    let second = "Internal memory/DCIM/101MEDIA/IMG_0001.JPG";
    overwrite_twice_in_one_job(second, TransferMode::Move, FolderLayout::Flat).await;
}

#[tokio::test]
async fn overwrite_keeps_two_files_whose_names_differ_only_in_case() {
    let second = "Internal memory/DCIM/101MEDIA/img_0001.jpg";
    overwrite_twice_in_one_job(second, TransferMode::Move, FolderLayout::Flat).await;
}

#[tokio::test]
async fn overwrite_copies_count_what_is_on_the_disk() {
    let second = "Internal memory/DCIM/101MEDIA/IMG_0001.JPG";
    overwrite_twice_in_one_job(second, TransferMode::Copy, FolderLayout::ByDate).await;
}

#[tokio::test]
async fn skip_identical_keeps_both_when_sizes_differ() {
    let s = setup();
    s.existing("IMG_0001.JPG", b"another picture");
    let run = s
        .run(TransferMode::Copy, ConflictPolicy::SkipIdentical)
        .await;
    let (status, path, _) = s.only(&run);
    assert_eq!(status, FileStatus::Copied);
    assert_eq!(path, s.dest.join("IMG_0001-1.JPG"));
    assert_eq!(s.read("IMG_0001-1.JPG"), s.camera_bytes);
    assert_eq!(s.read("IMG_0001.JPG"), b"another picture");

    // Importing again finds the numbered copy instead of making a third.
    let again = s
        .run(TransferMode::Copy, ConflictPolicy::SkipIdentical)
        .await;
    assert_eq!(s.only(&again).0, FileStatus::Skipped);
    assert_eq!(names(&s.dest), ["IMG_0001-1.JPG", "IMG_0001.JPG"]);
}

#[tokio::test]
async fn rename_always_keeps_both() {
    let s = setup();
    s.existing("IMG_0001.JPG", &s.camera_bytes);
    let run = s.run(TransferMode::Copy, ConflictPolicy::Rename).await;
    assert_eq!(s.only(&run).1, s.dest.join("IMG_0001-1.JPG"));
    let run = s.run(TransferMode::Copy, ConflictPolicy::Rename).await;
    assert_eq!(s.only(&run).1, s.dest.join("IMG_0001-2.JPG"));
    for name in ["IMG_0001.JPG", "IMG_0001-1.JPG", "IMG_0001-2.JPG"] {
        assert_eq!(s.read(name), s.camera_bytes);
    }
    assert_eq!(run.outcome.copied, 1);
}

#[tokio::test]
async fn overwrite_replaces_the_existing_file() {
    let s = setup();
    let existing = s.existing("IMG_0001.JPG", b"old");
    let run = s.run(TransferMode::Copy, ConflictPolicy::Overwrite).await;
    let (status, path, _) = s.only(&run);
    assert_eq!((status, path), (FileStatus::Copied, existing.clone()));
    assert_eq!(s.read("IMG_0001.JPG"), s.camera_bytes);
    assert!(about_the_same(
        mtime_of(&existing),
        local(2026, 11, 1, 9, 30, 0)
    ));
    assert_eq!(names(&s.dest), ["IMG_0001.JPG"]);
    assert_no_temp_files(&s.dest);
}

#[tokio::test]
async fn overwrite_never_replaces_a_folder() {
    let s = setup();
    fs::create_dir(s.dest.join("IMG_0001.JPG")).unwrap();
    let run = s.run(TransferMode::Copy, ConflictPolicy::Overwrite).await;
    let (status, path, _) = s.only(&run);
    assert_eq!(status, FileStatus::Copied);
    assert_eq!(path, s.dest.join("IMG_0001-1.JPG"));
    assert!(s.dest.join("IMG_0001.JPG").is_dir());
}

#[tokio::test]
async fn move_onto_an_identical_file_compares_bytes_then_deletes() {
    let s = setup();
    let existing = s.existing("IMG_0001.JPG", &s.camera_bytes);
    let run = s
        .run(TransferMode::Move, ConflictPolicy::SkipIdentical)
        .await;
    let (status, path, _) = s.only(&run);
    assert_eq!(status, FileStatus::Moved);
    assert_eq!(path, existing);
    assert!(!s.cam.has(A), "verified identical, so the camera copy went");
    assert_eq!(s.cam.calls.downloads(), 1, "downloaded to compare");
    assert_eq!(names(&s.dest), ["IMG_0001.JPG"], "no second copy");
    assert_eq!(run.outcome.removed_handles, [s.file.handle]);
    assert_eq!(run.outcome.bytes_transferred, 0);
    assert_no_temp_files(&s.dest);
}

#[tokio::test]
async fn move_onto_a_same_sized_different_file_keeps_both_and_the_camera_copy() {
    let s = setup();
    s.existing("IMG_0001.JPG", &bytes(SIZE, 9));
    let run = s
        .run(TransferMode::Move, ConflictPolicy::SkipIdentical)
        .await;
    let (status, path, message) = s.only(&run);
    assert_eq!(status, FileStatus::CopiedNotDeleted);
    assert_eq!(path, s.dest.join("IMG_0001-1.JPG"));
    let message = message.expect("an explanation");
    assert!(message.contains("IMG_0001-1.JPG"), "{message}");
    assert!(message.contains("kept on the camera"), "{message}");
    assert_eq!(s.read("IMG_0001-1.JPG"), s.camera_bytes);
    assert_eq!(
        s.read("IMG_0001.JPG"),
        bytes(SIZE, 9),
        "the other file is untouched"
    );
    assert!(s.cam.has(A));
    assert_eq!(s.cam.calls.deletes(), 0);
    assert!(run.outcome.removed_handles.is_empty());
    assert_eq!(run.outcome.not_deleted, 1);
    assert_eq!(run.outcome.bytes_transferred, SIZE as u64);
    let kept = &run.outcome.failures;
    assert_eq!(kept.len(), 1, "listed with why it stayed on the camera");
    assert_eq!(kept[0].message, message);
    assert_eq!(kept[0].kind, openptp_core::ErrorKind::Io);
    assert!(kept[0]
        .detail
        .as_deref()
        .is_some_and(|detail| detail.contains("different bytes")));

    // Moving again finds the copy saved last time and finishes the move.
    let again = s
        .run(TransferMode::Move, ConflictPolicy::SkipIdentical)
        .await;
    let (status, path, _) = s.only(&again);
    assert_eq!(status, FileStatus::Moved);
    assert_eq!(path, s.dest.join("IMG_0001-1.JPG"));
    assert!(!s.cam.has(A));
    assert_eq!(names(&s.dest), ["IMG_0001-1.JPG", "IMG_0001.JPG"]);
    assert_no_temp_files(&s.dest);
}

#[tokio::test]
async fn move_onto_an_identical_file_compares_with_the_cached_original() {
    let s = setup();
    s.media
        .original(s.cam.as_ref(), &s.file, &CancelToken::new())
        .await
        .unwrap();
    s.existing("IMG_0001.JPG", &s.camera_bytes);
    let run = s
        .run(TransferMode::Move, ConflictPolicy::SkipIdentical)
        .await;
    assert_eq!(s.only(&run).0, FileStatus::Moved);
    assert_eq!(
        s.cam.calls.downloads(),
        1,
        "only the earlier cache download"
    );
    assert!(!s.cam.has(A));
}

#[tokio::test]
async fn move_with_overwrite_replaces_then_deletes() {
    let s = setup();
    s.existing("IMG_0001.JPG", b"old");
    let run = s.run(TransferMode::Move, ConflictPolicy::Overwrite).await;
    assert_eq!(s.only(&run).0, FileStatus::Moved);
    assert_eq!(s.read("IMG_0001.JPG"), s.camera_bytes);
    assert!(!s.cam.has(A));
}

#[tokio::test]
async fn move_with_rename_keeps_both_then_deletes() {
    let s = setup();
    s.existing("IMG_0001.JPG", &s.camera_bytes);
    let run = s.run(TransferMode::Move, ConflictPolicy::Rename).await;
    let (status, path, _) = s.only(&run);
    assert_eq!(status, FileStatus::Moved);
    assert_eq!(path, s.dest.join("IMG_0001-1.JPG"));
    assert!(!s.cam.has(A));
    assert_eq!(names(&s.dest), ["IMG_0001-1.JPG", "IMG_0001.JPG"]);
}

#[tokio::test]
async fn camera_names_cant_escape_the_destination() {
    let s = setup();
    let mut hostile = s.file.clone();
    hostile.filename = "../../escape.JPG".into();
    let files = vec![hostile];
    let run = transfer(
        s.cam.clone(),
        s.media.clone(),
        files.clone(),
        request(
            &files,
            TransferMode::Copy,
            &s.dest,
            FolderLayout::Flat,
            ConflictPolicy::SkipIdentical,
        ),
    )
    .await;
    let (status, path, _) = s.only(&run);
    assert_eq!(status, FileStatus::Copied);
    assert_eq!(path, s.dest.join("_.._escape.JPG"));
    assert_eq!(names(&s.dest), ["_.._escape.JPG"]);
}
