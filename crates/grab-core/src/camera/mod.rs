//! Camera access. `Camera` is the seam between the app and a device: the real implementation
//! speaks PTP over USB through `mtp-rs` ([`ptp::PtpCamera`]); [`mock::MockCamera`] serves a
//! folder on disk and backs demo mode and the tests.
//!
//! Every method may be called concurrently from several tasks (thumbnail requests, a transfer
//! job, a preview). Implementations serialise device access internally; PTP allows one
//! transaction at a time.

pub mod discovery;
pub mod mock;
pub mod ptp;
pub mod release;

use std::path::PathBuf;

use async_trait::async_trait;

use crate::cancel::CancelToken;
use crate::error::CoreResult;
use crate::model::{CameraDetails, CameraFile, CameraSummary, CatalogProgress};

/// Callback for catalogue progress. Called often; keep it cheap.
pub type ProgressFn<'a> = &'a (dyn Fn(CatalogProgress) + Send + Sync);

/// Sink for downloaded bytes, called with consecutive chunks in order.
pub type ChunkSink<'a> = &'a mut (dyn FnMut(&[u8]) -> CoreResult<()> + Send);

#[async_trait]
pub trait Camera: Send + Sync {
    /// Identity from enumeration (cheap, no I/O). A `PtpCamera` may return the summary it
    /// found again after a recovery USB port reset: the id stays the same when the camera
    /// comes back on the same port, but callers should read `summary()` after connecting
    /// rather than keep the summary they asked to open.
    fn summary(&self) -> CameraSummary;

    /// Stable key for on-disk caches: "<vendor>-<product>-<serial>" when a serial is known,
    /// otherwise the summary id. Must not contain path separators.
    fn cache_key(&self) -> String;

    /// Device info, capabilities and storages. Re-reads free space and battery each call.
    /// `session` is filled in by the caller (the app), implementations may leave it 0.
    async fn details(&self) -> CoreResult<CameraDetails>;

    /// Every file (not folder) on `storage_id`, walking folders recursively from the root.
    /// Order is unspecified. `progress` is called at least once per folder.
    async fn list_files(
        &self,
        storage_id: u32,
        progress: ProgressFn<'_>,
    ) -> CoreResult<Vec<CameraFile>>;

    /// The thumbnail the camera keeps for an object (usually a ~160x120 JPEG, not rotated).
    /// `Ok(None)` when the camera has none or doesn't support thumbnails.
    async fn camera_thumbnail(&self, handle: u32) -> CoreResult<Option<Vec<u8>>>;

    /// Read `len` bytes at `offset`. Returns fewer bytes at end of file.
    /// `Err(Unsupported)` when the camera can't do partial reads.
    async fn read_range(&self, handle: u32, offset: u64, len: u32) -> CoreResult<Vec<u8>>;

    /// Stream a whole file to `sink`. `size_hint` is the catalogue size (0 if unknown).
    /// Checks `cancel` between chunks and returns `Err(Cancelled)` without leaving the device
    /// mid-transaction. Returns the number of bytes delivered.
    async fn download(
        &self,
        handle: u32,
        size_hint: u64,
        sink: ChunkSink<'_>,
        cancel: &CancelToken,
    ) -> CoreResult<u64>;

    /// Delete one file. `Err(Unsupported)` when the camera can't delete over USB,
    /// `Err(WriteProtected)` for protected files, `Err(InvalidInput)` for a folder (PTP
    /// DeleteObject on a folder can remove everything in it).
    async fn delete(&self, handle: u32) -> CoreResult<()>;

    /// Close the PTP session and release the USB interface. Idempotent.
    async fn close(&self) -> CoreResult<()>;
}

/// Options for [`discovery::open_camera`].
#[derive(Debug, Clone, Default)]
pub struct OpenOptions {
    /// When another process holds the camera (macOS `ptpcamerad`, Linux gvfs), stop it and
    /// retry instead of failing with `ExclusiveAccess`. Only set after the user agreed.
    pub release_system_hold: bool,
    /// Folder holding demo photos for the `demo` camera (created on demand).
    pub demo_dir: Option<PathBuf>,
}
