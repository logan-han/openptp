//! Keeping the cache folder in bounds: an age limit for everything and a size limit for
//! originals (the only big entries).

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use tracing::{debug, warn};

use super::{entry_kind, CacheKind, EntryKind};

/// Temp files are written continuously, so one untouched for this long belongs to no
/// download any more.
const TEMP_GRACE: Duration = Duration::from_secs(60 * 60);
const SECONDS_PER_DAY: u64 = 24 * 60 * 60;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) struct PruneStats {
    pub removed: u64,
    pub freed_bytes: u64,
    pub originals_kept_bytes: u64,
}

struct Entry {
    path: PathBuf,
    kind: EntryKind,
    len: u64,
    modified: SystemTime,
}

/// Walk `root/<camera>/<storage>/<entry>`, remove what is too old, then the least recently
/// used originals until they fit `max_original_bytes`, then folders left empty. Only the
/// root failing to list is an error; anything else is logged and skipped.
pub(super) fn prune(
    root: &Path,
    max_original_bytes: u64,
    max_age_days: u64,
    now: SystemTime,
) -> io::Result<PruneStats> {
    let max_age = Duration::from_secs(max_age_days.saturating_mul(SECONDS_PER_DAY));
    let mut stats = PruneStats::default();
    let mut originals = Vec::new();
    let mut storage_dirs = Vec::new();
    let mut camera_dirs = Vec::new();

    for camera_dir in subdirs(root)? {
        for storage_dir in subdirs(&camera_dir).unwrap_or_default() {
            for entry in entries(&storage_dir) {
                let age = now.duration_since(entry.modified).unwrap_or_default();
                // A temp file is junk once untouched for the grace period, and must not go
                // sooner whatever the age limit, since a download may still be writing it.
                let limit = match entry.kind {
                    EntryKind::Temp => TEMP_GRACE,
                    _ => max_age,
                };
                if age > limit {
                    remove(&entry, &mut stats);
                } else if entry.kind == EntryKind::Entry(CacheKind::Original) {
                    originals.push(entry);
                }
            }
            storage_dirs.push(storage_dir);
        }
        camera_dirs.push(camera_dir);
    }

    // Oldest first; the newest originals stay.
    originals.sort_by_key(|e| e.modified);
    let mut total: u64 = originals.iter().map(|e| e.len).sum();
    for entry in &originals {
        if total <= max_original_bytes {
            break;
        }
        if remove(entry, &mut stats) {
            total -= entry.len;
        }
    }
    stats.originals_kept_bytes = total;

    // `remove_dir` only removes empty folders, which is exactly the point.
    for dir in storage_dirs.iter().chain(&camera_dirs) {
        if fs::remove_dir(dir).is_ok() {
            debug!(dir = %dir.display(), "removed an empty cache folder");
        }
    }
    Ok(stats)
}

fn subdirs(dir: &Path) -> io::Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    for entry in fs::read_dir(dir)? {
        match entry {
            Ok(entry) if entry.file_type().is_ok_and(|t| t.is_dir()) => out.push(entry.path()),
            Ok(_) => {}
            Err(err) => warn!(dir = %dir.display(), %err, "couldn't list part of the cache"),
        }
    }
    Ok(out)
}

fn entries(dir: &Path) -> Vec<Entry> {
    let listing = match fs::read_dir(dir) {
        Ok(listing) => listing,
        Err(err) => {
            warn!(dir = %dir.display(), %err, "couldn't list part of the cache");
            return Vec::new();
        }
    };
    listing
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let meta = entry.metadata().ok().filter(|m| m.is_file())?;
            Some(Entry {
                kind: entry_kind(&entry.file_name().to_string_lossy()),
                path: entry.path(),
                len: meta.len(),
                modified: meta.modified().ok()?,
            })
        })
        .collect()
}

fn remove(entry: &Entry, stats: &mut PruneStats) -> bool {
    match fs::remove_file(&entry.path) {
        Ok(()) => {
            stats.removed += 1;
            stats.freed_bytes += entry.len;
            true
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => false,
        Err(err) => {
            warn!(path = %entry.path.display(), %err, "couldn't remove a cache entry");
            false
        }
    }
}
