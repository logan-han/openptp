//! A camera backed by a folder on disk. Used for demo mode, UI development and tests.
//!
//! Layout: every sub-directory of `root` is a storage, in sorted order, e.g.
//! `root/Internal memory/DCIM/100RICOH/R0000001.JPG` and `root/SD card/DCIM/101RICOH/...`.
//! A storage directory whose name contains "SD" is `Removable`, otherwise `Internal`.
//! Handles are assigned at open time (folders and files, stable for the session) and stay
//! valid until deleted. Deleting removes the real file from disk.

use std::path::{Path, PathBuf};
use std::time::Duration;

use async_trait::async_trait;

use crate::cancel::CancelToken;
use crate::camera::{Camera, ChunkSink, ProgressFn};
use crate::error::CoreResult;
use crate::model::{CameraDetails, CameraFile, CameraSummary};

#[derive(Debug, Clone)]
pub struct MockOptions {
    /// Shown as the model name.
    pub model: String,
    pub serial: String,
    /// Artificial delay per operation, to make UI states visible (0 in tests).
    pub latency: Duration,
    /// Simulate cameras that can't delete over USB (GR III behaviour).
    pub can_delete: bool,
    /// Whether `camera_thumbnail` returns embedded EXIF thumbnails like a real camera.
    pub can_thumbnail: bool,
    pub can_partial_read: bool,
    pub battery_percent: Option<u8>,
}

impl Default for MockOptions {
    fn default() -> Self {
        Self {
            model: "GRab Demo Camera".into(),
            serial: "DEMO0001".into(),
            latency: Duration::ZERO,
            can_delete: true,
            can_thumbnail: true,
            can_partial_read: true,
            battery_percent: Some(76),
        }
    }
}

pub struct MockCamera {
    root: PathBuf,
    opts: MockOptions,
}

impl MockCamera {
    /// Scan `root` and assign handles. `root` must exist.
    pub fn open(root: &Path, opts: MockOptions) -> CoreResult<MockCamera> {
        let _ = (root, opts);
        todo!("mock-catalog agent")
    }

    /// The demo camera: fills `dir` with generated photos via `crate::demo::ensure_demo_assets`
    /// when it is empty, then opens it with a small latency so the UI feels like a camera.
    pub fn open_demo(dir: &Path) -> CoreResult<MockCamera> {
        let _ = dir;
        todo!("mock-catalog agent")
    }

    pub fn root(&self) -> &Path {
        &self.root
    }
}

#[async_trait]
impl Camera for MockCamera {
    fn summary(&self) -> CameraSummary {
        let _ = &self.opts;
        todo!("mock-catalog agent")
    }

    fn cache_key(&self) -> String {
        todo!("mock-catalog agent")
    }

    async fn details(&self) -> CoreResult<CameraDetails> {
        todo!("mock-catalog agent")
    }

    async fn list_files(&self, storage_id: u32, progress: ProgressFn<'_>) -> CoreResult<Vec<CameraFile>> {
        let _ = (storage_id, progress);
        todo!("mock-catalog agent")
    }

    async fn camera_thumbnail(&self, handle: u32) -> CoreResult<Option<Vec<u8>>> {
        let _ = handle;
        todo!("mock-catalog agent")
    }

    async fn read_range(&self, handle: u32, offset: u64, len: u32) -> CoreResult<Vec<u8>> {
        let _ = (handle, offset, len);
        todo!("mock-catalog agent")
    }

    async fn download(
        &self,
        handle: u32,
        size_hint: u64,
        sink: ChunkSink<'_>,
        cancel: &CancelToken,
    ) -> CoreResult<u64> {
        let _ = (handle, size_hint, sink, cancel);
        todo!("mock-catalog agent")
    }

    async fn delete(&self, handle: u32) -> CoreResult<()> {
        let _ = handle;
        todo!("mock-catalog agent")
    }

    async fn close(&self) -> CoreResult<()> {
        todo!("mock-catalog agent")
    }
}
