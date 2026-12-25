//! Whether the disk has room for a transfer, worked out before anything is asked of the camera.

use std::fs;
use std::path::Path;

use crate::cache::fsutil::{self, blocking};
use crate::error::{CoreError, CoreResult, ErrorKind};
use crate::model::{CameraFile, ConflictPolicy, TransferMode, TransferRequest};
use crate::naming;

use super::local;

/// Fail with `DiskFull` when the disk of the destination folder hasn't the room for the files
/// `req` would save there. Files the folder already has from an earlier import need none, and a
/// file that `Overwrite` replaces gives its room back.
///
/// It is an estimate: other programs use the disk too, and some systems free up room as it runs
/// out. So the caller may let the user start anyway (`TransferRequest::ignore_free_space`). When
/// the system doesn't say how much room there is, everything passes.
pub async fn check_room(files: &[CameraFile], req: &TransferRequest) -> CoreResult<()> {
    let (files, req) = (files.to_vec(), req.clone());
    blocking(move || {
        let base = Path::new(&req.destination_dir);
        match fsutil::free_space(base) {
            Some(free) => check_room_in(&files, &req, free),
            None => Ok(()),
        }
    })
    .await?
}

/// [`check_room`] for a disk with `free` bytes left.
fn check_room_in(files: &[CameraFile], req: &TransferRequest, free: u64) -> CoreResult<()> {
    let total = files.iter().fold(0u64, |sum, f| sum.saturating_add(f.size));
    if total <= free {
        // Usual, and answered without looking at the folder.
        return Ok(());
    }
    let base = Path::new(&req.destination_dir);
    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
    // `used` follows what the job adds to the disk; `most` is the highest it gets, counting the
    // part file that exists beside a file it replaces or turns out to match.
    let (mut used, mut most) = (0u64, 0u64);
    for file in files {
        let dir = naming::destination_dir(base, req.layout, file, &today);
        let name = naming::sanitise_filename(&file.filename);
        let known =
            req.conflict == ConflictPolicy::SkipIdentical && imported_before(&dir, &name, file);
        if known && req.mode == TransferMode::Copy {
            // Skipped without downloading.
            continue;
        }
        most = most.max(used.saturating_add(file.size));
        if known {
            // Downloaded to compare, then thrown away.
            continue;
        }
        let replaced = match req.conflict {
            ConflictPolicy::Overwrite => file_size(&dir.join(&name)),
            ConflictPolicy::SkipIdentical | ConflictPolicy::Rename => 0,
        };
        used = used.saturating_add(file.size).saturating_sub(replaced);
    }
    if most <= free {
        return Ok(());
    }
    Err(CoreError::new(
        ErrorKind::DiskFull,
        format!(
            "There isn't enough room on the disk: this needs {}, and {} is free. Free some up, or choose another folder.",
            readable(most),
            readable(free)
        ),
    )
    .with_detail(format!("{}: {most} bytes needed, {free} free", base.display())))
}

/// Whether `dir` looks to have `file` already, going by its name, size and time as the job does
/// before it compares the bytes.
fn imported_before(dir: &Path, name: &str, file: &CameraFile) -> bool {
    file.exact_size().is_some_and(|size| {
        local::earlier_imports(dir, name, size, fsutil::capture_time(file))
            .is_ok_and(|found| !found.is_empty())
    })
}

/// The size of the file at `path`; 0 when there is none.
fn file_size(path: &Path) -> u64 {
    fs::symlink_metadata(path)
        .ok()
        .filter(fs::Metadata::is_file)
        .map_or(0, |meta| meta.len())
}

/// The error for a file that no longer fits on the disk at `dir`.
pub(super) fn disk_full(dir: &Path, size: u64, free: u64) -> CoreError {
    CoreError::new(ErrorKind::DiskFull, "The destination disk is full.").with_detail(format!(
        "{}: the file is {size} bytes and {free} are free, so it wasn't downloaded",
        dir.display()
    ))
}

/// "12.3 GB", in decimal units as the UI, Finder and the Linux file managers show sizes.
fn readable(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if bytes < 1000 {
        return format!("{bytes} bytes");
    }
    let mut value = bytes as f64;
    let mut unit = "";
    for next in UNITS {
        value /= 1000.0;
        unit = next;
        // 999.96 would print as 1000.
        if value < 999.5 {
            break;
        }
    }
    let text = if value < 99.95 {
        format!("{value:.1}")
    } else {
        format!("{value:.0}")
    };
    format!("{} {unit}", text.trim_end_matches(".0"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{FileFormat, FolderLayout};

    const TAKEN: &str = "2026-11-04T10:15:00";

    fn file(handle: u32, size: u64) -> CameraFile {
        CameraFile {
            handle,
            storage_id: 0x0001_0001,
            parent: 0,
            folder: "DCIM/100MEDIA".into(),
            filename: format!("IMG_{handle:04}.JPG"),
            format: FileFormat::Jpeg,
            size,
            captured_at: Some(TAKEN.into()),
            modified_at: None,
            width: None,
            height: None,
            protected: false,
            has_thumbnail: false,
        }
    }

    fn request(dir: &Path, mode: TransferMode, conflict: ConflictPolicy) -> TransferRequest {
        TransferRequest {
            handles: Vec::new(),
            mode,
            destination_dir: dir.to_string_lossy().into_owned(),
            layout: FolderLayout::Flat,
            conflict,
            ignore_free_space: false,
        }
    }

    /// A file in `dir` as an earlier import left it: the capture time is its mtime.
    fn import(dir: &Path, file: &CameraFile) {
        let path = dir.join(&file.filename);
        fs::write(&path, vec![0u8; usize::try_from(file.size).unwrap()]).unwrap();
        let taken = fsutil::parse_camera_time(TAKEN).unwrap();
        filetime::set_file_mtime(&path, filetime::FileTime::from_system_time(taken)).unwrap();
    }

    #[test]
    fn says_how_much_is_missing() {
        let tmp = tempfile::tempdir().unwrap();
        let files = [file(1, 9_000_000_000), file(2, 3_300_000_000)];
        let req = request(tmp.path(), TransferMode::Copy, ConflictPolicy::Rename);
        assert!(check_room_in(&files, &req, 12_300_000_000).is_ok());
        let err = check_room_in(&files, &req, 8_100_000_000).unwrap_err();
        assert_eq!(err.kind, ErrorKind::DiskFull);
        assert_eq!(
            err.message,
            "There isn't enough room on the disk: this needs 12.3 GB, and 8.1 GB is free. Free some up, or choose another folder."
        );
        assert!(err.detail.unwrap().contains("12300000000 bytes needed"));
    }

    #[test]
    fn files_already_there_need_no_room() {
        let tmp = tempfile::tempdir().unwrap();
        let (old, new) = (file(1, 500), file(2, 300));
        import(tmp.path(), &old);
        let files = [old, new];
        let skip = ConflictPolicy::SkipIdentical;
        let copy = request(tmp.path(), TransferMode::Copy, skip);
        assert!(check_room_in(&files, &copy, 300).is_ok());
        assert!(check_room_in(&files, &copy, 299).is_err());
        // A Move downloads the old one again to compare it, one file at a time.
        let moving = request(tmp.path(), TransferMode::Move, skip);
        assert!(check_room_in(&files, &moving, 500).is_ok());
        assert!(check_room_in(&files, &moving, 499).is_err());
        // Keeping both needs room for both.
        let both = request(tmp.path(), TransferMode::Copy, ConflictPolicy::Rename);
        assert!(check_room_in(&files, &both, 799).is_err());
    }

    #[test]
    fn a_replaced_file_gives_its_room_back() {
        let tmp = tempfile::tempdir().unwrap();
        let files = [file(1, 400), file(2, 400)];
        for f in &files {
            import(tmp.path(), f);
        }
        let req = request(tmp.path(), TransferMode::Copy, ConflictPolicy::Overwrite);
        // Each new file needs room beside the old one, which then goes.
        assert!(check_room_in(&files, &req, 400).is_ok());
        assert!(check_room_in(&files, &req, 399).is_err());
    }

    #[tokio::test]
    async fn asks_the_disk_of_a_folder_that_isnt_there_yet() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("Pictures").join("OpenPTP");
        let req = request(&dir, TransferMode::Copy, ConflictPolicy::SkipIdentical);
        assert_eq!(check_room(&[file(1, 1)], &req).await, Ok(()));
        let err = check_room(&[file(1, u64::MAX / 2)], &req)
            .await
            .unwrap_err();
        assert_eq!(err.kind, ErrorKind::DiskFull);
    }

    #[test]
    fn sizes_read_like_the_file_managers() {
        for (bytes, text) in [
            (0, "0 bytes"),
            (999, "999 bytes"),
            (1_500, "1.5 KB"),
            (999_960, "1 MB"),
            (12_340_000, "12.3 MB"),
            (342_000_000, "342 MB"),
            (53_000_000_000, "53 GB"),
            (2_500_000_000_000, "2.5 TB"),
        ] {
            assert_eq!(readable(bytes), text);
        }
    }
}
