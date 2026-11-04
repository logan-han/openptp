//! On-disk cache for thumbnails, previews, metadata and whole downloaded files, so the
//! camera is read once per file per kind. Keys include camera, storage, handle, size and
//! filename so a reused handle never serves the wrong picture.

use std::future::Future;
use std::path::{Path, PathBuf};

use crate::error::CoreResult;
use crate::model::CameraFile;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CacheKind {
    /// Oriented grid thumbnail (JPEG).
    Thumb,
    /// Oriented viewer preview (JPEG).
    Preview,
    /// `ItemMetadata` as JSON.
    Meta,
    /// The original file, byte for byte.
    Original,
}

pub struct Cache {
    root: PathBuf,
}

impl Cache {
    /// Create (if needed) and use `root`, e.g. `<app cache dir>/media`.
    pub fn new(root: PathBuf) -> CoreResult<Cache> {
        let _ = &root;
        todo!("media-transfer agent")
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Deterministic path for an entry; safe characters only.
    pub fn path_for(&self, kind: CacheKind, camera_key: &str, file: &CameraFile) -> PathBuf {
        let _ = (kind, camera_key, file);
        todo!("media-transfer agent")
    }

    /// Read an entry if present.
    pub async fn get(
        &self,
        kind: CacheKind,
        camera_key: &str,
        file: &CameraFile,
    ) -> Option<Vec<u8>> {
        let _ = (kind, camera_key, file);
        todo!("media-transfer agent")
    }

    /// Write atomically (temp file + rename).
    pub async fn put(
        &self,
        kind: CacheKind,
        camera_key: &str,
        file: &CameraFile,
        bytes: &[u8],
    ) -> CoreResult<PathBuf> {
        let _ = (kind, camera_key, file, bytes);
        todo!("media-transfer agent")
    }

    /// Return the cached bytes or run `make` exactly once even if many callers ask for the
    /// same entry concurrently (in-flight de-duplication); the result is stored on success.
    pub async fn get_or_make<F, Fut>(
        &self,
        kind: CacheKind,
        camera_key: &str,
        file: &CameraFile,
        make: F,
    ) -> CoreResult<Vec<u8>>
    where
        F: FnOnce() -> Fut + Send,
        Fut: Future<Output = CoreResult<Vec<u8>>> + Send,
    {
        let _ = (kind, camera_key, file, make);
        todo!("media-transfer agent")
    }

    /// Delete everything cached for one file (after it is deleted from the camera).
    pub async fn forget(&self, camera_key: &str, file: &CameraFile) {
        let _ = (camera_key, file);
        todo!("media-transfer agent")
    }

    /// Evict least-recently-modified `Original` entries until those total at most
    /// `max_original_bytes`, and drop anything older than `max_age_days`.
    pub async fn prune(&self, max_original_bytes: u64, max_age_days: u64) -> CoreResult<()> {
        let _ = (max_original_bytes, max_age_days);
        todo!("media-transfer agent")
    }
}
