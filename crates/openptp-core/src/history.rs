//! Which of a camera's files OpenPTP has copied to this computer before, so the grid can mark them
//! and show only the new ones.
//!
//! Each camera has a file of its own, `<folder>/<camera key>.jsonl`, with one line for each file
//! copied: its name, its exact size and when it was taken. A file on that camera counts as copied
//! when all three match a line. PTP handles only hold within a connection, so they aren't part of
//! it, and neither are the storage and the folder: a photo the camera also wrote to a second card
//! is the same photo.
//!
//! People may go on to format a card because everything on it is marked, so when in doubt a file is
//! new. One without an exact size or a time never counts as copied, and neither does a copy that
//! couldn't be checked (`TransferEvent::FileDone::on_computer`). It says that the file was copied,
//! not that the copy is still where it was put: photos get moved into libraries and onto other
//! disks afterwards.
//!
//! Lines are only ever added. One that can't be read, such as the last line after a crash, is
//! skipped, which leaves that file marked as new.

use std::collections::{HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use serde::{Deserialize, Serialize};
use tracing::{debug, warn};

use crate::cache::camera_dir;
use crate::cache::fsutil::{blocking, blocking_section};
use crate::camera::to_the_second;
use crate::model::CameraFile;

/// What tells a file apart from every other on its camera.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
struct Copied {
    name: String,
    size: u64,
    /// `YYYY-MM-DDTHH:MM:SS` by the camera's clock.
    taken: String,
}

impl Copied {
    /// `None` for a file without an exact size or a time to go by.
    fn of(file: &CameraFile) -> Option<Copied> {
        let taken = file
            .captured_at
            .as_deref()
            .or(file.modified_at.as_deref())?;
        Some(Copied {
            name: file.filename.clone(),
            size: file.exact_size()?,
            taken: to_the_second(taken).to_owned(),
        })
    }
}

/// What is known about one camera.
#[derive(Debug, Default)]
struct Known {
    /// The camera's file has been read.
    read: bool,
    files: HashSet<Copied>,
}

/// The files copied from each camera, kept in a folder.
#[derive(Debug)]
pub struct CopyHistory {
    dir: PathBuf,
    /// By camera key, for the cameras looked at since OpenPTP started.
    cameras: Mutex<HashMap<String, Known>>,
}

impl CopyHistory {
    /// A history kept in `dir`, which is created when there is something to keep.
    pub fn new(dir: PathBuf) -> CopyHistory {
        CopyHistory {
            dir,
            cameras: Mutex::new(HashMap::new()),
        }
    }

    /// Read what was copied from this camera before, unless that has been done already. Until
    /// then every file on it is new.
    pub async fn open(&self, camera_key: &str) {
        if self.lock().get(camera_key).is_some_and(|known| known.read) {
            return;
        }
        let path = self.path(camera_key);
        let files = blocking(move || read(&path)).await.unwrap_or_default();
        debug!(files = files.len(), "read which files were copied before");
        let mut cameras = self.lock();
        let known = cameras.entry(camera_key.to_owned()).or_default();
        known.read = true;
        known.files.extend(files);
    }

    /// The handles of those of `files`, all on this camera, that were copied before.
    pub fn copied<'a>(
        &self,
        camera_key: &str,
        files: impl IntoIterator<Item = &'a CameraFile>,
    ) -> Vec<u32> {
        let cameras = self.lock();
        let known = match cameras.get(camera_key) {
            Some(known) if !known.files.is_empty() => &known.files,
            _ => return Vec::new(),
        };
        files
            .into_iter()
            .filter(|file| Copied::of(file).is_some_and(|copied| known.contains(&copied)))
            .map(|file| file.handle)
            .collect()
    }

    /// Remember that `file` has been copied from this camera. A history that can't be written
    /// still holds until OpenPTP quits.
    pub fn add(&self, camera_key: &str, file: &CameraFile) {
        let Some(copied) = Copied::of(file) else {
            return;
        };
        let line = serde_json::to_string(&copied);
        // Held while the line is written, so lines never run into each other.
        let mut cameras = self.lock();
        if !cameras
            .entry(camera_key.to_owned())
            .or_default()
            .files
            .insert(copied)
        {
            return;
        }
        let path = self.path(camera_key);
        let written = line
            .map_err(io::Error::other)
            .and_then(|line| blocking_section(|| append(&path, &line)));
        if let Err(err) = written {
            warn!(file = %file.filename, %err, "couldn't remember that a file was copied");
        }
    }

    fn path(&self, camera_key: &str) -> PathBuf {
        self.dir.join(format!("{}.jsonl", camera_dir(camera_key)))
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<String, Known>> {
        self.cameras.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn read(path: &Path) -> HashSet<Copied> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return HashSet::new(),
        Err(err) => {
            warn!(%err, "couldn't read which files were copied before; they show as new");
            return HashSet::new();
        }
    };
    let mut unreadable = 0u32;
    let known = bytes
        .split(|&byte| byte == b'\n')
        .filter(|line| !line.is_empty())
        .filter_map(|line| match serde_json::from_slice(line) {
            Ok(copied) => Some(copied),
            Err(_) => {
                unreadable += 1;
                None
            }
        })
        .collect();
    if unreadable > 0 {
        warn!(
            unreadable,
            "skipped damaged lines about files copied before"
        );
    }
    known
}

/// Add `line` to the file at `path` in one write. It starts on a line of its own even when a crash
/// cut the last one short.
fn append(path: &Path, line: &str) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let mut file = OpenOptions::new()
        .create(true)
        .read(true)
        .append(true)
        .open(path)?;
    let start = if ends_mid_line(&mut file)? { "\n" } else { "" };
    file.write_all(format!("{start}{line}\n").as_bytes())
}

fn ends_mid_line(file: &mut fs::File) -> io::Result<bool> {
    use std::io::{Read, Seek, SeekFrom};
    if file.metadata()?.len() == 0 {
        return Ok(false);
    }
    file.seek(SeekFrom::End(-1))?;
    let mut last = [0u8; 1];
    file.read_exact(&mut last)?;
    Ok(last[0] != b'\n')
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{FileFormat, SATURATED_SIZE};

    const CAMERA: &str = "1209-0001-0128763";

    fn file(handle: u32, name: &str) -> CameraFile {
        CameraFile {
            handle,
            storage_id: 0x0001_0001,
            parent: 2,
            folder: "DCIM/100MEDIA".into(),
            filename: name.into(),
            format: FileFormat::from_filename(name),
            size: 11_568_010,
            captured_at: Some("2026-11-04T10:15:30".into()),
            modified_at: Some("2026-11-04T10:15:31".into()),
            width: None,
            height: None,
            protected: false,
            has_thumbnail: true,
        }
    }

    #[tokio::test]
    async fn remembers_copied_files_between_runs() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("copied");
        let photo = file(7, "IMG_0001.JPG");
        {
            let history = CopyHistory::new(dir.clone());
            history.open(CAMERA).await;
            assert!(history.copied(CAMERA, [&photo]).is_empty());
            history.add(CAMERA, &photo);
            // Copying it again adds nothing.
            history.add(CAMERA, &photo);
            assert_eq!(history.copied(CAMERA, [&photo]), [7]);
        }
        let saved = fs::read_to_string(dir.join(format!("{CAMERA}.jsonl"))).unwrap();
        assert_eq!(
            saved,
            "{\"name\":\"IMG_0001.JPG\",\"size\":11568010,\"taken\":\"2026-11-04T10:15:30\"}\n"
        );

        let history = CopyHistory::new(dir);
        assert!(
            history.copied(CAMERA, [&photo]).is_empty(),
            "nothing is known before the camera's history is read"
        );
        history.open(CAMERA).await;
        // The handle, the folder and the storage can differ on another connection or card.
        let mut again = photo.clone();
        again.handle = 99;
        again.storage_id = 0x0002_0001;
        again.folder = "DCIM/101MEDIA".into();
        again.captured_at = Some("2026-11-04T10:15:30+11:00".into());
        let other = file(100, "IMG_0002.JPG");
        assert_eq!(history.copied(CAMERA, [&again, &other]), [99]);
        assert!(
            history.copied("1209-0001-0999999", [&again]).is_empty(),
            "another camera's photos are new"
        );
    }

    #[tokio::test]
    async fn anything_that_differs_is_new() {
        let tmp = tempfile::tempdir().unwrap();
        let history = CopyHistory::new(tmp.path().into());
        let photo = file(1, "IMG_0001.JPG");
        history.add(CAMERA, &photo);
        // Numbering starts over on a formatted card: the same name, another photo.
        let mut bigger = photo.clone();
        bigger.size += 1;
        let mut later = photo.clone();
        later.captured_at = Some("2026-11-04T10:15:31".into());
        let mut renamed = photo.clone();
        renamed.filename = "IMG_0001.DNG".into();
        assert!(history
            .copied(CAMERA, [&bigger, &later, &renamed])
            .is_empty());
    }

    #[tokio::test]
    async fn files_that_cant_be_told_apart_are_never_marked() {
        let tmp = tempfile::tempdir().unwrap();
        let history = CopyHistory::new(tmp.path().into());
        let mut undated = file(1, "IMG_0001.JPG");
        undated.captured_at = None;
        undated.modified_at = None;
        let mut sizeless = file(2, "MVI_0002.MOV");
        sizeless.size = SATURATED_SIZE;
        for f in [&undated, &sizeless] {
            history.add(CAMERA, f);
        }
        assert!(history.copied(CAMERA, [&undated, &sizeless]).is_empty());
        assert!(fs::read_dir(tmp.path()).unwrap().next().is_none());
        // One time is enough.
        let mut modified_only = file(3, "IMG_0003.JPG");
        modified_only.captured_at = None;
        history.add(CAMERA, &modified_only);
        assert_eq!(history.copied(CAMERA, [&modified_only]), [3]);
    }

    #[tokio::test]
    async fn a_line_cut_short_costs_only_that_file() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join(format!("{CAMERA}.jsonl"));
        let (first, second, third) = (
            file(1, "IMG_0001.JPG"),
            file(2, "IMG_0002.JPG"),
            file(3, "IMG_0003.JPG"),
        );
        {
            let history = CopyHistory::new(tmp.path().into());
            history.add(CAMERA, &first);
            history.add(CAMERA, &second);
        }
        // A crash in the middle of the second line.
        let whole = fs::read(&path).unwrap();
        fs::write(&path, &whole[..whole.len() - 20]).unwrap();
        {
            let history = CopyHistory::new(tmp.path().into());
            history.open(CAMERA).await;
            assert_eq!(history.copied(CAMERA, [&first, &second]), [1]);
            history.add(CAMERA, &third);
        }
        let history = CopyHistory::new(tmp.path().into());
        history.open(CAMERA).await;
        assert_eq!(history.copied(CAMERA, [&first, &second, &third]), [1, 3]);
    }

    #[tokio::test]
    async fn a_folder_that_cant_be_written_still_marks_until_openptp_quits() {
        let tmp = tempfile::tempdir().unwrap();
        let in_the_way = tmp.path().join("copied");
        fs::write(&in_the_way, b"a file").unwrap();
        let history = CopyHistory::new(in_the_way);
        history.open(CAMERA).await;
        let photo = file(1, "IMG_0001.JPG");
        history.add(CAMERA, &photo);
        assert_eq!(history.copied(CAMERA, [&photo]), [1]);
    }
}
