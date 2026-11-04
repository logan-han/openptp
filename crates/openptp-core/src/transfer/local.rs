//! The computer side of a transfer: destination folders, copying a cached original into a
//! part file, and putting a finished part file in its place under the conflict policy.
//! Everything here is blocking; the job runs it on the blocking thread pool.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::cache::fsutil;
use crate::model::ConflictPolicy;
use crate::naming::{self, ConflictResolution};

/// Placement attempts at one name when other files keep taking it.
const TAKEN_RETRIES: u32 = 16;
/// Read size when copying a cached original.
const COPY_CHUNK: usize = 1024 * 1024;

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

/// Where a finished part file ended up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Settled {
    /// The part file is now this file.
    Placed {
        path: PathBuf,
        /// A same-named file of the same size but different content was passed over
        /// (`SkipIdentical` with byte comparison), so the new file has a numbered name.
        passed_differing: bool,
    },
    /// This existing file is the same (by size, or by bytes when comparing); the part file
    /// isn't needed.
    Identical(PathBuf),
}

/// Put the part file at its final name under `policy`, never replacing anything unless the
/// policy is `Overwrite`.
///
/// Names are tried in order ("name.ext", "name-1.ext", ...). With `SkipIdentical`, an
/// existing file of the same size is identical, or with `compare_bytes` only when its bytes
/// match too; a differing one is passed over. A name taken while this runs is looked at
/// again. Once placed, the folder is synced (and the parents of `created` folders), and the
/// placed file is checked to be a regular file of `size` bytes.
pub(super) fn settle(
    part: &Path,
    dir: &Path,
    name: &str,
    size: u64,
    policy: ConflictPolicy,
    compare_bytes: bool,
    created: &[PathBuf],
) -> io::Result<Settled> {
    let settled = place(part, dir, name, size, policy, compare_bytes)?;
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
    compare_bytes: bool,
) -> io::Result<Settled> {
    if policy == ConflictPolicy::Overwrite {
        let (ConflictResolution::Write(target) | ConflictResolution::Identical(target)) =
            naming::resolve_conflict(dir, name, size, policy)?;
        // A rename replaces the old file in one step: readers see the old or the new file.
        fs::rename(part, &target)?;
        return Ok(Settled::Placed {
            path: target,
            passed_differing: false,
        });
    }
    let mut passed_differing = false;
    let mut retries = 0;
    let mut n = 0;
    while n < naming::max_candidates() {
        let candidate = dir.join(naming::numbered_filename(name, n));
        match fs::symlink_metadata(&candidate) {
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                match fsutil::place_new(part, &candidate) {
                    Ok(()) => {
                        return Ok(Settled::Placed {
                            path: candidate,
                            passed_differing,
                        })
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
                if !compare_bytes || fsutil::files_equal(part, &candidate)? {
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
    fn identical_by_bytes_or_size() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        fs::write(dir.join("A.JPG"), b"abcd").unwrap();
        let p = part(dir, b"abce");
        // Size only: same size counts as identical.
        assert_eq!(
            place(&p, dir, "A.JPG", 4, ConflictPolicy::SkipIdentical, false).unwrap(),
            Settled::Identical(dir.join("A.JPG"))
        );
        // Bytes: the different file is passed over and kept.
        assert_eq!(
            place(&p, dir, "A.JPG", 4, ConflictPolicy::SkipIdentical, true).unwrap(),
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
            place(&p, dir, "A.JPG", 4, ConflictPolicy::SkipIdentical, true).unwrap(),
            Settled::Identical(dir.join("A-1.JPG"))
        );
    }

    #[test]
    fn overwrite_replaces_in_place() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        fs::write(dir.join("A.JPG"), b"old").unwrap();
        let p = part(dir, b"new!");
        assert_eq!(
            settle(&p, dir, "A.JPG", 4, ConflictPolicy::Overwrite, false, &[]).unwrap(),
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
        let err = settle(&p, dir, "A.JPG", 6, ConflictPolicy::Rename, false, &[]).unwrap_err();
        assert!(err.to_string().contains("expected 6"), "{err}");
    }
}
