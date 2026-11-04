//! The computer side of a transfer: destination folders, copying a cached original into a
//! part file, and putting a finished part file in its place under the conflict policy.
//! Everything here is blocking; the job runs it on the blocking thread pool.
//!
//! Every file a running job places is remembered by its identity on disk (device and inode,
//! so every name of it counts, including one that differs only in case on a case-insensitive
//! disk). `Overwrite` never replaces such a file: two camera files that land on one name in
//! the same job (numbering that restarted, "100MEDIA" on two cards, names that differ only in
//! case) both stay, the second under a numbered name, because the first may already be gone
//! from the camera. Jobs running side by side see each other's files too.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::SystemTime;

use tracing::debug;

use crate::cache::fsutil::{self, FileId};
use crate::model::ConflictPolicy;
use crate::naming::{self, ConflictResolution};

/// Placement attempts at one name when other files keep taking it.
const TAKEN_RETRIES: u32 = 16;
/// Read size when copying a cached original.
const COPY_CHUNK: usize = 1024 * 1024;

/// Files placed by running jobs, and the job that placed each. Also held while a file is put
/// in place, so a check and the rename after it can't be overtaken by another job.
static PLACED: LazyLock<Mutex<HashMap<PlacedFile, u64>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
static NEXT_JOB: AtomicU64 = AtomicU64::new(1);

/// How a placed file is recognised: its identity on disk, or its path where the platform
/// has no identities.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum PlacedFile {
    Id(FileId),
    Path(PathBuf),
}

impl PlacedFile {
    fn of(path: &Path, meta: &fs::Metadata) -> PlacedFile {
        match fsutil::file_id(meta) {
            Some(id) => PlacedFile::Id(id),
            None => PlacedFile::Path(path.to_path_buf()),
        }
    }
}

fn lock_placed() -> MutexGuard<'static, HashMap<PlacedFile, u64>> {
    PLACED.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One job's claim on the files it places; dropping it (the job ended) lets later jobs
/// overwrite them as the policy says.
#[derive(Debug)]
pub(super) struct Placements {
    job: u64,
}

impl Placements {
    pub(super) fn new() -> Placements {
        Placements {
            job: NEXT_JOB.fetch_add(1, Ordering::Relaxed),
        }
    }

    /// The token `settle` records placed files under.
    pub(super) fn job(&self) -> u64 {
        self.job
    }
}

impl Drop for Placements {
    fn drop(&mut self) {
        lock_placed().retain(|_, placer| *placer != self.job);
    }
}

/// Create `dir` and its missing parents. Returns the folders created, outermost first, so
/// their parents can be synced once a file is in place.
pub(super) fn ensure_dir(dir: &Path) -> io::Result<Vec<PathBuf>> {
    let mut missing = Vec::new();
    let mut current = Some(dir);
    while let Some(path) = current {
        if path.as_os_str().is_empty() || fs::symlink_metadata(path).is_ok() {
            break;
        }
        missing.push(path.to_path_buf());
        current = path.parent();
    }
    fs::create_dir_all(dir)?;
    missing.reverse();
    Ok(missing)
}

/// Which side of a copy failed.
#[derive(Debug)]
pub(super) enum CopyError {
    /// Reading the cached original: download from the camera instead.
    Source(io::Error),
    /// Writing or flushing the part file: the destination is the problem.
    Destination(io::Error),
}

/// Copy a cached original into the part file `out`, set its mtime and flush it. Returns
/// the length on disk.
pub(super) fn copy_into_part(
    cached: &Path,
    mut out: File,
    part: &Path,
    mtime: Option<SystemTime>,
) -> Result<u64, CopyError> {
    let mut source = File::open(cached).map_err(CopyError::Source)?;
    let mut buf = vec![0u8; COPY_CHUNK];
    loop {
        let n = match source.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(CopyError::Source(err)),
        };
        out.write_all(&buf[..n]).map_err(CopyError::Destination)?;
    }
    finish_part(&out, part, mtime).map_err(CopyError::Destination)
}

/// Set a finished part file's mtime and flush it to disk. Returns its length on disk.
pub(super) fn finish_part(out: &File, part: &Path, mtime: Option<SystemTime>) -> io::Result<u64> {
    fsutil::set_mtime(out, part, mtime);
    out.sync_all()?;
    Ok(out.metadata()?.len())
}

/// The files in `dir` that OpenPTP may have saved from this camera file in an earlier import,
/// in name order: those of "name.ext", "name-1.ext", ... that are regular files of `size`
/// bytes whose modification time is `capture`, the time OpenPTP gives every file it saves.
/// Another file that only shares the name and size (taken at another moment, or saved by
/// another app) doesn't count, and neither does any file when the camera gave no time. Two
/// bodies that shoot in the same second can still leave two different photos that pass, so a
/// match also has to start and end with the camera file's bytes ([`matching_import`]).
pub(super) fn earlier_imports(
    dir: &Path,
    name: &str,
    size: u64,
    capture: Option<SystemTime>,
) -> io::Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    if capture.is_none() || !naming::is_plain_name(name) {
        return Ok(found);
    }
    for n in 0..naming::max_candidates() {
        let candidate = dir.join(naming::numbered_filename(name, n));
        match fs::symlink_metadata(&candidate) {
            Err(err) if err.kind() == io::ErrorKind::NotFound => break,
            Err(err) => return Err(err),
            Ok(meta)
                if meta.is_file()
                    && meta.len() == size
                    && fsutil::has_capture_time(&meta, capture) =>
            {
                found.push(candidate);
            }
            Ok(_) => {}
        }
    }
    Ok(found)
}

/// The first and last bytes of a camera file, read from the camera, to tell an earlier import
/// of it from another photo with the same name, size and capture time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Ends {
    /// The camera file's size.
    pub(super) size: u64,
    /// Its first bytes.
    pub(super) head: Vec<u8>,
    /// Its last bytes, which start `tail.len()` bytes before the end. Empty when `head` is
    /// all of the file.
    pub(super) tail: Vec<u8>,
}

/// The first of `candidates` ([`earlier_imports`]) that is `ends.size` bytes long and starts
/// and ends with `ends`'s bytes. A candidate that is gone by now doesn't count.
pub(super) fn matching_import(candidates: &[PathBuf], ends: &Ends) -> io::Result<Option<PathBuf>> {
    for candidate in candidates {
        match has_ends(candidate, ends) {
            Ok(true) => return Ok(Some(candidate.clone())),
            Ok(false) => {}
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(err),
        }
    }
    Ok(None)
}

fn has_ends(path: &Path, ends: &Ends) -> io::Result<bool> {
    let tail_len = ends.tail.len() as u64;
    let mut file = File::open(path)?;
    if file.metadata()?.len() != ends.size || tail_len > ends.size {
        return Ok(false);
    }
    let mut head = vec![0u8; ends.head.len()];
    if fsutil::read_full(&mut file, &mut head)? != head.len() || head != ends.head {
        return Ok(false);
    }
    file.seek(SeekFrom::Start(ends.size - tail_len))?;
    let mut tail = vec![0u8; ends.tail.len()];
    Ok(fsutil::read_full(&mut file, &mut tail)? == tail.len() && tail == ends.tail)
}

/// Where a finished part file ended up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Settled {
    /// The part file is now this file.
    Placed {
        path: PathBuf,
        /// A same-named file of the same size but different content was passed over
        /// (`SkipIdentical`), so the new file has a numbered name.
        passed_differing: bool,
    },
    /// This existing file has the same bytes; the part file isn't needed.
    Identical(PathBuf),
}

/// Put the part file at its final name under `policy`, never replacing anything unless the
/// policy is `Overwrite`, and never a file a running job placed (see the module docs).
///
/// Names are tried in order ("name.ext", "name-1.ext", ...). With `SkipIdentical`, an
/// existing file of the same size is identical when its bytes match; a differing one is
/// passed over. A name taken while this runs is looked at again. The placed file is recorded
/// for `job`. Once placed, the folder is synced (and the parents of `created` folders), and
/// the placed file is checked to be a regular file of `size` bytes.
pub(super) fn settle(
    part: &Path,
    dir: &Path,
    name: &str,
    size: u64,
    policy: ConflictPolicy,
    created: &[PathBuf],
    job: u64,
) -> io::Result<Settled> {
    let settled = place(part, dir, name, size, policy, job)?;
    if let Settled::Placed { path, .. } = &settled {
        fsutil::sync_dir(dir);
        for folder in created.iter().rev() {
            if let Some(parent) = folder.parent() {
                fsutil::sync_dir(parent);
            }
        }
        verify(path, size)?;
    }
    Ok(settled)
}

fn place(
    part: &Path,
    dir: &Path,
    name: &str,
    size: u64,
    policy: ConflictPolicy,
    job: u64,
) -> io::Result<Settled> {
    // The registry is held from the check (or the free name) until the file is in place and
    // recorded, so another job can neither replace it nor be replaced by it in between.
    let record = |path: &Path, placed: &mut HashMap<PlacedFile, u64>| {
        if let Ok(meta) = fs::symlink_metadata(path) {
            placed.insert(PlacedFile::of(path, &meta), job);
        }
    };
    if policy == ConflictPolicy::Overwrite {
        let (ConflictResolution::Write(target) | ConflictResolution::Identical(target)) =
            naming::resolve_conflict(dir, name, size, policy)?;
        let mut placed = lock_placed();
        let brought_in = fs::symlink_metadata(&target).is_ok_and(|meta| {
            meta.is_file() && placed.contains_key(&PlacedFile::of(&target, &meta))
        });
        if !brought_in {
            // A rename replaces the old file in one step: readers see the old or the new file.
            fs::rename(part, &target)?;
            record(&target, &mut placed);
            return Ok(Settled::Placed {
                path: target,
                passed_differing: false,
            });
        }
        drop(placed);
        debug!(
            path = %target.display(),
            "not replacing a file a running transfer saved; using a numbered name"
        );
    }
    let mut passed_differing = false;
    let mut retries = 0;
    let mut n = 0;
    while n < naming::max_candidates() {
        let candidate = dir.join(naming::numbered_filename(name, n));
        match fs::symlink_metadata(&candidate) {
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                let mut placed = lock_placed();
                match fsutil::place_new(part, &candidate) {
                    Ok(()) => {
                        record(&candidate, &mut placed);
                        return Ok(Settled::Placed {
                            path: candidate,
                            passed_differing,
                        });
                    }
                    Err(err)
                        if err.kind() == io::ErrorKind::AlreadyExists
                            && retries < TAKEN_RETRIES =>
                    {
                        retries += 1;
                        continue;
                    }
                    Err(err) => return Err(err),
                }
            }
            Err(err) => return Err(err),
            Ok(meta)
                if policy == ConflictPolicy::SkipIdentical
                    && meta.is_file()
                    && meta.len() == size =>
            {
                if fsutil::files_equal(part, &candidate)? {
                    return Ok(Settled::Identical(candidate));
                }
                passed_differing = true;
            }
            Ok(_) => {}
        }
        n += 1;
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        format!("no free name like {name:?} in {}", dir.display()),
    ))
}

fn verify(path: &Path, size: u64) -> io::Result<()> {
    let meta = fs::symlink_metadata(path)?;
    if meta.is_file() && meta.len() == size {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "{} is {} bytes after saving, expected {size}",
            path.display(),
            meta.len()
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part(dir: &Path, bytes: &[u8]) -> PathBuf {
        let path = dir.join(".A.JPG.openptp-part");
        fs::write(&path, bytes).unwrap();
        path
    }

    #[test]
    fn ensure_dir_reports_what_it_created() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("2026").join("2026-11-04");
        let created = ensure_dir(&dir).unwrap();
        assert_eq!(created, [tmp.path().join("2026"), dir.clone()]);
        assert!(dir.is_dir());
        assert!(ensure_dir(&dir).unwrap().is_empty());
    }

    #[test]
    fn ensure_dir_fails_when_a_file_is_in_the_way() {
        let tmp = tempfile::tempdir().unwrap();
        fs::write(tmp.path().join("2026-11-04"), b"x").unwrap();
        assert!(ensure_dir(&tmp.path().join("2026-11-04")).is_err());
    }

    #[test]
    fn identical_means_the_same_bytes() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let job = Placements::new();
        fs::write(dir.join("A.JPG"), b"abcd").unwrap();
        // The same size isn't enough: the different file is passed over and kept.
        let p = part(dir, b"abce");
        assert_eq!(
            place(
                &p,
                dir,
                "A.JPG",
                4,
                ConflictPolicy::SkipIdentical,
                job.job()
            )
            .unwrap(),
            Settled::Placed {
                path: dir.join("A-1.JPG"),
                passed_differing: true
            }
        );
        assert_eq!(fs::read(dir.join("A.JPG")).unwrap(), b"abcd");
        assert_eq!(fs::read(dir.join("A-1.JPG")).unwrap(), b"abce");
        // Next time the copy under the numbered name is found.
        let p = part(dir, b"abce");
        assert_eq!(
            place(
                &p,
                dir,
                "A.JPG",
                4,
                ConflictPolicy::SkipIdentical,
                job.job()
            )
            .unwrap(),
            Settled::Identical(dir.join("A-1.JPG"))
        );
    }

    #[test]
    fn imported_files_carry_the_capture_time() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let capture = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_793_000_000);
        let set = |name: &str, bytes: &[u8], time: SystemTime| {
            fs::write(dir.join(name), bytes).unwrap();
            filetime::set_file_mtime(dir.join(name), filetime::FileTime::from_system_time(time))
                .unwrap();
        };
        let none: Vec<PathBuf> = Vec::new();
        // Same name and size, but another time: someone else's file.
        set(
            "A.JPG",
            b"abcd",
            capture + std::time::Duration::from_secs(60),
        );
        assert_eq!(
            earlier_imports(dir, "A.JPG", 4, Some(capture)).unwrap(),
            none
        );
        // A numbered copy with the capture time may be the earlier import. FAT rounds to 2 s.
        set(
            "A-1.JPG",
            b"wxyz",
            capture + std::time::Duration::from_secs(1),
        );
        assert_eq!(
            earlier_imports(dir, "A.JPG", 4, Some(capture)).unwrap(),
            [dir.join("A-1.JPG")]
        );
        // So may every other one: another body's photo from the same second, say.
        set("A-2.JPG", b"efgh", capture);
        assert_eq!(
            earlier_imports(dir, "A.JPG", 4, Some(capture)).unwrap(),
            [dir.join("A-1.JPG"), dir.join("A-2.JPG")]
        );
        assert_eq!(
            earlier_imports(dir, "A.JPG", 5, Some(capture)).unwrap(),
            none
        );
        // Without a capture time nothing can be told apart.
        assert_eq!(earlier_imports(dir, "A.JPG", 4, None).unwrap(), none);
        assert_eq!(
            earlier_imports(dir, "B.JPG", 4, Some(capture)).unwrap(),
            none
        );
    }

    #[test]
    fn an_import_matches_only_with_the_same_start_and_end() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let photo: Vec<u8> = (0..1000u32).map(|i| (i % 251) as u8).collect();
        let ends = Ends {
            size: 1000,
            head: photo[..100].to_vec(),
            tail: photo[900..].to_vec(),
        };
        // Another photo that differs only at the end, then the photo itself.
        let mut other = photo.clone();
        other[999] ^= 0xFF;
        fs::write(dir.join("A.JPG"), &other).unwrap();
        fs::write(dir.join("A-1.JPG"), &photo).unwrap();
        let candidates = [dir.join("gone.JPG"), dir.join("A.JPG"), dir.join("A-1.JPG")];
        assert_eq!(
            matching_import(&candidates, &ends).unwrap(),
            Some(dir.join("A-1.JPG"))
        );
        // Different at the start.
        other.copy_from_slice(&photo);
        other[0] ^= 0xFF;
        fs::write(dir.join("A-1.JPG"), &other).unwrap();
        assert_eq!(matching_import(&candidates, &ends).unwrap(), None);
        // A file that changed size since it was found doesn't match either.
        fs::write(dir.join("A-1.JPG"), &photo[..999]).unwrap();
        assert_eq!(matching_import(&candidates, &ends).unwrap(), None);

        // A small file is compared whole: its head is all of it.
        fs::write(dir.join("S.JPG"), b"small").unwrap();
        let small = |head: &[u8]| Ends {
            size: 5,
            head: head.to_vec(),
            tail: Vec::new(),
        };
        assert!(matching_import(&[dir.join("S.JPG")], &small(b"small"))
            .unwrap()
            .is_some());
        assert!(matching_import(&[dir.join("S.JPG")], &small(b"smell"))
            .unwrap()
            .is_none());
    }

    #[test]
    fn overwrite_never_replaces_what_a_running_job_saved() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let job = Placements::new();
        let p = part(dir, b"first");
        let first = settle(
            &p,
            dir,
            "A.JPG",
            5,
            ConflictPolicy::Overwrite,
            &[],
            job.job(),
        )
        .unwrap();
        assert_eq!(
            first,
            Settled::Placed {
                path: dir.join("A.JPG"),
                passed_differing: false
            }
        );
        // Another camera file with the same name in the same job gets the next free name.
        let p = part(dir, b"second");
        let second = settle(
            &p,
            dir,
            "A.JPG",
            6,
            ConflictPolicy::Overwrite,
            &[],
            job.job(),
        )
        .unwrap();
        assert_eq!(
            second,
            Settled::Placed {
                path: dir.join("A-1.JPG"),
                passed_differing: false
            }
        );
        // So does one from a job running beside it.
        let other = Placements::new();
        let p = part(dir, b"third!!");
        let third = settle(
            &p,
            dir,
            "A.JPG",
            7,
            ConflictPolicy::Overwrite,
            &[],
            other.job(),
        )
        .unwrap();
        assert_eq!(
            third,
            Settled::Placed {
                path: dir.join("A-2.JPG"),
                passed_differing: false
            }
        );
        assert_eq!(fs::read(dir.join("A.JPG")).unwrap(), b"first");
        assert_eq!(fs::read(dir.join("A-1.JPG")).unwrap(), b"second");
        // Once those jobs are over, a later job replaces the file as asked.
        drop((job, other));
        let later = Placements::new();
        let p = part(dir, b"later");
        settle(
            &p,
            dir,
            "A.JPG",
            5,
            ConflictPolicy::Overwrite,
            &[],
            later.job(),
        )
        .unwrap();
        assert_eq!(fs::read(dir.join("A.JPG")).unwrap(), b"later");
    }

    #[cfg(unix)]
    #[test]
    fn overwrite_knows_a_saved_file_by_any_name() {
        // A case-insensitive disk shows one file under both names; a hard link does the same
        // on any disk.
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let job = Placements::new();
        let p = part(dir, b"first");
        settle(
            &p,
            dir,
            "A.JPG",
            5,
            ConflictPolicy::Overwrite,
            &[],
            job.job(),
        )
        .unwrap();
        if !dir.join("a.jpg").exists() {
            fs::hard_link(dir.join("A.JPG"), dir.join("a.jpg")).unwrap();
        }
        let p = part(dir, b"second");
        let second = settle(
            &p,
            dir,
            "a.jpg",
            6,
            ConflictPolicy::Overwrite,
            &[],
            job.job(),
        )
        .unwrap();
        assert_eq!(
            second,
            Settled::Placed {
                path: dir.join("a-1.jpg"),
                passed_differing: false
            }
        );
        assert_eq!(fs::read(dir.join("A.JPG")).unwrap(), b"first");
    }

    #[test]
    fn overwrite_replaces_in_place() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        fs::write(dir.join("A.JPG"), b"old").unwrap();
        let p = part(dir, b"new!");
        let job = Placements::new();
        assert_eq!(
            settle(
                &p,
                dir,
                "A.JPG",
                4,
                ConflictPolicy::Overwrite,
                &[],
                job.job()
            )
            .unwrap(),
            Settled::Placed {
                path: dir.join("A.JPG"),
                passed_differing: false
            }
        );
        assert_eq!(fs::read(dir.join("A.JPG")).unwrap(), b"new!");
        assert!(!p.exists());
    }

    #[test]
    fn copy_failures_say_which_side_failed() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let out = File::create(dir.join(".A.JPG.openptp-part")).unwrap();
        let missing = copy_into_part(&dir.join("gone"), out, &dir.join("p"), None);
        assert!(matches!(missing, Err(CopyError::Source(_))));

        fs::write(dir.join("cached"), b"cached bytes").unwrap();
        let part = dir.join(".B.JPG.openptp-part");
        fs::write(&part, b"").unwrap();
        let read_only = File::open(&part).unwrap();
        let unwritable = copy_into_part(&dir.join("cached"), read_only, &part, None);
        assert!(matches!(unwritable, Err(CopyError::Destination(_))));

        let out = File::create(&part).unwrap();
        let len = copy_into_part(&dir.join("cached"), out, &part, None).unwrap();
        assert_eq!(len, 12);
        assert_eq!(fs::read(&part).unwrap(), b"cached bytes");
    }

    #[test]
    fn settled_files_are_verified() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let p = part(dir, b"12345");
        // The caller expected 6 bytes: placing works, the check after it fails.
        let job = Placements::new();
        let err = settle(&p, dir, "A.JPG", 6, ConflictPolicy::Rename, &[], job.job()).unwrap_err();
        assert!(err.to_string().contains("expected 6"), "{err}");
    }
}
