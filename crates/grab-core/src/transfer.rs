//! Copy and move jobs. Safety rules, in order of importance:
//! 1. Never delete from the camera unless the local copy is complete, flushed (fsync) and its
//!    size equals the camera's size, under its final name.
//! 2. Never leave partial files under a final name: write `.<name>.grab-part` in the target
//!    folder, fsync, then rename. Remove the temp file on any failure or cancel.
//! 3. Never overwrite unless the policy says so.
//! 4. One file failing doesn't stop the job; a disconnect does (remaining files fail fast).
//!
//! Reuses `MediaService::original` cache entries when present and size-verified (no second
//! download). Sets the local mtime to the capture time (camera local time interpreted in the
//! computer's time zone). Move with an identical file already present: verify the bytes match
//! (download + compare) before deleting the camera copy.

use std::sync::Arc;

use crate::camera::Camera;
use crate::cancel::CancelToken;
use crate::media::MediaService;
use crate::model::{CameraFile, DeleteOutcome, TransferEvent, TransferOutcome, TransferRequest};

pub type EmitFn = Arc<dyn Fn(TransferEvent) + Send + Sync>;

/// Run a transfer to completion. `files` are the catalogue entries for `req.handles` (same
/// order; unknown handles were already rejected by the caller). Emits `Started`, periodic
/// `Progress` (at most ~10 per second), one `FileDone` per file and finally `Finished`
/// (whose outcome is also returned). Cancellation stops after the current chunk; files
/// already moved stay moved.
pub async fn run_transfer(
    cam: Arc<dyn Camera>,
    media: Arc<MediaService>,
    files: Vec<CameraFile>,
    req: TransferRequest,
    job_id: String,
    cancel: CancelToken,
    emit: EmitFn,
) -> TransferOutcome {
    let _ = (cam, media, files, req, job_id, cancel, emit);
    todo!("media-transfer agent")
}

/// Delete files from the camera one by one, collecting failures (protected, unsupported,
/// disconnected). Forgets cache entries of deleted files.
pub async fn delete_files(
    cam: &dyn Camera,
    media: &MediaService,
    files: &[CameraFile],
) -> DeleteOutcome {
    let _ = (cam, media, files);
    todo!("media-transfer agent")
}
