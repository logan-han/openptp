//! Real cameras over USB: PTP via `mtp-rs` (`mtp_rs::ptp::{PtpDevice, PtpSession}`).
//!
//! Known Ricoh GR IV (25fb:2123) behaviour this must cope with:
//! - Interface class 06/01/01 (Still Image). macOS `ptpcamerad` claims it on plug-in, so the
//!   first open fails with exclusive access until it is stopped (see `release`).
//! - Root objects (the DCIM folder) report ParentObject = 0xFFFFFFFF instead of 0.
//! - Refuses the class Device Reset request (0x66) with a pipe error. When a previous host
//!   process died mid data phase the camera keeps sending the tail of that transfer;
//!   `mtp-rs` drains it on OpenSession, a USB port reset is the last resort.
//! - Storages: internal memory (e.g. 0x00080001), SD card (0x00010001) and a read-only
//!   "Software License" store that is not media.
//! - The GR III lacks DeleteObject; always gate deletes on DeviceInfo.OperationsSupported.

use async_trait::async_trait;

use crate::cancel::CancelToken;
use crate::camera::{Camera, ChunkSink, OpenOptions, ProgressFn};
use crate::error::CoreResult;
use crate::model::{CameraDetails, CameraFile, CameraSummary};

/// A camera connected over USB with an open PTP session.
pub struct PtpCamera {
    summary: CameraSummary,
}

impl PtpCamera {
    /// Open the USB device for `summary` (from `discovery::list_cameras`) and start a session.
    /// Handles exclusive access (optionally releasing the system hold), stale data phases and
    /// SessionAlreadyOpen.
    pub async fn open(summary: CameraSummary, opts: &OpenOptions) -> CoreResult<PtpCamera> {
        let _ = (&summary, opts);
        todo!("camera-ptp agent")
    }
}

#[async_trait]
impl Camera for PtpCamera {
    fn summary(&self) -> CameraSummary {
        self.summary.clone()
    }

    fn cache_key(&self) -> String {
        todo!("camera-ptp agent")
    }

    async fn details(&self) -> CoreResult<CameraDetails> {
        todo!("camera-ptp agent")
    }

    async fn list_files(&self, storage_id: u32, progress: ProgressFn<'_>) -> CoreResult<Vec<CameraFile>> {
        let _ = (storage_id, progress);
        todo!("camera-ptp agent")
    }

    async fn camera_thumbnail(&self, handle: u32) -> CoreResult<Option<Vec<u8>>> {
        let _ = handle;
        todo!("camera-ptp agent")
    }

    async fn read_range(&self, handle: u32, offset: u64, len: u32) -> CoreResult<Vec<u8>> {
        let _ = (handle, offset, len);
        todo!("camera-ptp agent")
    }

    async fn download(
        &self,
        handle: u32,
        size_hint: u64,
        sink: ChunkSink<'_>,
        cancel: &CancelToken,
    ) -> CoreResult<u64> {
        let _ = (handle, size_hint, sink, cancel);
        todo!("camera-ptp agent")
    }

    async fn delete(&self, handle: u32) -> CoreResult<()> {
        let _ = handle;
        todo!("camera-ptp agent")
    }

    async fn close(&self) -> CoreResult<()> {
        todo!("camera-ptp agent")
    }
}
