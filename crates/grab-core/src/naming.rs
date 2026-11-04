//! Where files go on the computer. Pure functions, no I/O except `resolve_conflict`.

use std::path::{Path, PathBuf};

use crate::model::{CameraFile, ConflictPolicy, FolderLayout};

/// Destination directory for `file` under `base` according to `layout`.
/// Dates come from `captured_at`, then `modified_at`, then `today` ("YYYY-MM-DD").
/// Camera folder names are sanitised (no separators, no "..").
pub fn destination_dir(
    base: &Path,
    layout: FolderLayout,
    file: &CameraFile,
    today: &str,
) -> PathBuf {
    let _ = (base, layout, file, today);
    todo!("media-transfer agent")
}

/// Make a camera-supplied filename safe for macOS/Linux filesystems (strip separators,
/// control characters, leading dots; never empty).
pub fn sanitise_filename(name: &str) -> String {
    let _ = name;
    todo!("media-transfer agent")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConflictResolution {
    /// Write to this path (it does not exist, or policy is Overwrite).
    Write(PathBuf),
    /// A file with the same name and size already exists here.
    Identical(PathBuf),
}

/// Decide the final path for `dir/filename` given what's on disk.
/// `Rename` and the different-size case of `SkipIdentical` pick "name-1.ext", "name-2.ext", ...
pub fn resolve_conflict(
    dir: &Path,
    filename: &str,
    incoming_size: u64,
    policy: ConflictPolicy,
) -> std::io::Result<ConflictResolution> {
    let _ = (dir, filename, incoming_size, policy);
    todo!("media-transfer agent")
}
