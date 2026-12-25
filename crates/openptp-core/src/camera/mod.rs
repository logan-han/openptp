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

use crate::cache::{Cache, Fingerprint, SavedListing};
use crate::cancel::CancelToken;
use crate::error::{CoreError, CoreResult, ErrorKind};
use crate::model::{CameraDetails, CameraFile, CameraSummary, CatalogProgress};

/// Callback for catalogue progress. Called often; keep it cheap.
pub type ProgressFn<'a> = &'a (dyn Fn(CatalogProgress) + Send + Sync);

/// Sink for downloaded bytes, called with consecutive chunks in order.
pub type ChunkSink<'a> = &'a mut (dyn FnMut(&[u8]) -> CoreResult<()> + Send);

/// Why a delete was refused: the camera holds something else under the catalogue entry's
/// handle now.
pub const CHANGED_ON_CAMERA: &str =
    "This file has changed on the camera since OpenPTP listed it. Refresh and try again.";
/// Why a call failed: the camera has gone (unplugged, switched off or no longer listed).
pub(crate) const DISCONNECTED: &str = "The camera was disconnected.";
/// Why a file was left alone: the camera protects it.
pub(crate) const WRITE_PROTECTED: &str = "This file is protected on the camera.";
/// Why nothing is deleted: the camera can't delete over USB.
pub(crate) const CANT_DELETE: &str = "This camera doesn't allow deleting files over USB.";
/// Why a delete was refused: PTP DeleteObject on a folder can remove everything in it.
pub(crate) const ONLY_FILES: &str = "Only files can be deleted, not folders.";

/// Where [`Camera::list_storage`] reports what it finds while it runs.
#[async_trait]
pub trait ListSink: Send + Sync {
    /// How far the listing has got (with `new_items` empty). Called often; keep it cheap.
    async fn progress(&self, progress: CatalogProgress);

    /// Files read since the last call, in the order they were read: newest first as far as
    /// the camera's handles tell. `from_cache` when they come from the listing saved on an
    /// earlier connection instead of from the camera.
    async fn files(&self, files: Vec<CameraFile>, from_cache: bool);
}

/// What [`Camera::list_storage`] reports to, and the listings it may reuse.
#[derive(Clone, Copy)]
pub struct ListRequest<'a> {
    pub sink: &'a dyn ListSink,
    /// Listings saved on earlier connections (see `Cache::saved_listing`). With `reuse`, one
    /// is used instead of reading the camera when the camera lists exactly the objects it
    /// listed then and the storage has exactly the same free space; a fresh listing is saved
    /// here either way. `None` reads the camera every time and saves nothing.
    pub saved: Option<&'a Cache>,
    /// Whether a saved listing may stand in for reading the camera. The app allows it for a
    /// storage's first listing on a connection only, so a refresh always reads the camera.
    pub reuse: bool,
    /// The storage's free space as just read, part of the saved listing's fingerprint.
    pub free_bytes: u64,
}

impl<'a> ListRequest<'a> {
    /// Report to `sink`; reuse and save nothing.
    pub fn new(sink: &'a dyn ListSink) -> ListRequest<'a> {
        ListRequest {
            sink,
            saved: None,
            reuse: false,
            free_bytes: 0,
        }
    }

    /// The saved listing to use for `storage_id` of the camera `camera_key`, whose objects
    /// now have `fingerprint`, after it has been reported to the sink: progress showing every
    /// object read, then all its files at once (`from_cache`).
    pub(crate) async fn reuse(
        &self,
        camera_key: &str,
        storage_id: u32,
        fingerprint: &Fingerprint,
    ) -> Option<SavedListing> {
        if !self.reuse {
            return None;
        }
        let saved = self
            .saved?
            .saved_listing(camera_key, storage_id, fingerprint)
            .await?;
        let total = fingerprint.objects();
        let folders = u32::try_from(saved.folders.len()).unwrap_or(u32::MAX);
        self.sink
            .progress(CatalogProgress::scanning(
                storage_id,
                total,
                folders,
                None,
                Some(total),
            ))
            .await;
        self.sink.files(saved.files.clone(), true).await;
        Some(saved)
    }

    /// Keep `listing` for the next connection, when listings are saved.
    pub(crate) async fn save(&self, camera_key: &str, storage_id: u32, listing: SavedListing) {
        if let Some(cache) = self.saved {
            cache.save_listing(camera_key, storage_id, listing).await;
        }
    }
}

/// A sink that only passes progress on.
struct ProgressOnly<'a>(ProgressFn<'a>);

#[async_trait]
impl ListSink for ProgressOnly<'_> {
    async fn progress(&self, progress: CatalogProgress) {
        (self.0)(progress);
    }

    async fn files(&self, _files: Vec<CameraFile>, _from_cache: bool) {}
}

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

    /// Every file (not folder) on `storage_id`, walking folders from the root. Files go to
    /// `request.sink` as they are read, newest first as far as the camera allows, with
    /// progress at least once per folder; the list returned has them all, in no particular
    /// order. The listing saved on an earlier connection is used instead of reading the
    /// camera when the request allows it and nothing about the storage changed (see
    /// [`ListRequest::saved`] and [`ListRequest::reuse`]).
    async fn list_storage(
        &self,
        storage_id: u32,
        request: &ListRequest<'_>,
    ) -> CoreResult<Vec<CameraFile>>;

    /// [`Camera::list_storage`] that reports only progress and reuses nothing: for
    /// diagnostics and tests.
    async fn list_files(
        &self,
        storage_id: u32,
        progress: ProgressFn<'_>,
    ) -> CoreResult<Vec<CameraFile>> {
        let sink = ProgressOnly(progress);
        self.list_storage(storage_id, &ListRequest::new(&sink))
            .await
    }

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

    /// Delete the file the catalogue lists as `file`. Right before the delete the camera is
    /// asked about the handle again, and nothing is deleted when its name, size or capture
    /// time no longer match `file` (`Err(InvalidInput)`, [`CHANGED_ON_CAMERA`]) or it is
    /// protected now (`Err(WriteProtected)`). Also `Err(Unsupported)` when the camera can't
    /// delete over USB, `Err(InvalidInput)` for a folder (PTP DeleteObject on a folder can
    /// remove everything in it) and `Err(NotFound)` when the file is gone.
    async fn delete(&self, file: &CameraFile) -> CoreResult<()>;

    /// Close the PTP session and release the USB interface. Idempotent.
    async fn close(&self) -> CoreResult<()>;
}

/// What differs between a catalogue entry and what the camera says about its handle now: the
/// name, the size, or the capture time. `None` when they agree.
///
/// Sizes are compared when both are exact (a camera that says 0xFFFFFFFF doesn't know). A
/// capture time is only compared when both sides have one, and only to the second (offsets
/// aside), against either of the camera's dates: a listing that had no creation date took
/// the modification date instead.
pub(crate) fn changed_since_listed(listed: &CameraFile, now: &CameraFile) -> Option<String> {
    let mut changes = Vec::new();
    if listed.filename != now.filename {
        changes.push(format!(
            "name {:?} listed, {:?} now",
            listed.filename, now.filename
        ));
    }
    if let (Some(then), Some(size)) = (listed.exact_size(), now.exact_size()) {
        if then != size {
            changes.push(format!("size {then} listed, {size} now"));
        }
    }
    if let Some(taken) = listed.captured_at.as_deref() {
        let dates: Vec<&str> = [now.captured_at.as_deref(), now.modified_at.as_deref()]
            .into_iter()
            .flatten()
            .collect();
        if !dates.is_empty()
            && !dates
                .iter()
                .any(|date| to_the_second(date) == to_the_second(taken))
        {
            changes.push(format!("taken {taken} listed, {} now", dates.join(" or ")));
        }
    }
    (!changes.is_empty()).then(|| changes.join("; "))
}

/// "YYYY-MM-DDTHH:MM:SS" of a catalogue date, without any offset after it.
pub(crate) fn to_the_second(date: &str) -> &str {
    date.get(..19).unwrap_or(date)
}

/// A delete refused because the camera's file no longer matches the catalogue entry.
pub(crate) fn changed_on_camera(listed: &CameraFile, changes: &str) -> CoreError {
    CoreError::new(ErrorKind::InvalidInput, CHANGED_ON_CAMERA).with_detail(format!(
        "{} (handle {:#010x}) wasn't deleted: {changes}",
        listed.filename, listed.handle
    ))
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::FileFormat;

    fn listed() -> CameraFile {
        CameraFile {
            handle: 0x0819_0777,
            storage_id: 0x0008_0001,
            parent: 2,
            folder: "DCIM/100RICOH".into(),
            filename: "R0001911.JPG".into(),
            format: FileFormat::Jpeg,
            size: 11_568_010,
            captured_at: Some("2026-08-16T10:15:30".into()),
            modified_at: Some("2026-08-16T10:15:31".into()),
            width: None,
            height: None,
            protected: false,
            has_thumbnail: true,
        }
    }

    #[test]
    fn the_same_file_is_unchanged() {
        let file = listed();
        assert_eq!(changed_since_listed(&file, &file), None);
        // Offsets, protection and what else ObjectInfo says don't count.
        let mut now = file.clone();
        now.captured_at = Some("2026-08-16T10:15:30+10:00".into());
        now.protected = true;
        now.width = Some(7_008);
        assert_eq!(changed_since_listed(&file, &now), None);
        // A listing that took the modification date for the capture date.
        let mut from_modified = file.clone();
        from_modified.captured_at = file.modified_at.clone();
        assert_eq!(changed_since_listed(&from_modified, &file), None);
        // Nothing to compare a missing date with.
        let mut undated = file.clone();
        undated.captured_at = None;
        undated.modified_at = None;
        assert_eq!(changed_since_listed(&file, &undated), None);
        assert_eq!(changed_since_listed(&undated, &file), None);
        // Nor a size the camera didn't know (0xFFFFFFFF).
        let mut sizeless = file.clone();
        sizeless.size = crate::model::SATURATED_SIZE;
        assert_eq!(changed_since_listed(&sizeless, &file), None);
        assert_eq!(changed_since_listed(&file, &sizeless), None);
    }

    #[test]
    fn name_size_and_capture_time_changes_are_reported() {
        let file = listed();
        let changed = |change: &dyn Fn(&mut CameraFile)| {
            let mut now = file.clone();
            change(&mut now);
            changed_since_listed(&file, &now).expect("a change")
        };
        assert_eq!(
            changed(&|f| f.size += 1),
            "size 11568010 listed, 11568011 now"
        );
        assert!(changed(&|f| f.filename = "R0000001.JPG".into()).starts_with("name "));
        let taken = changed(&|f| {
            f.captured_at = Some("2026-11-05T09:00:00".into());
            f.modified_at = None;
        });
        assert_eq!(
            taken,
            "taken 2026-08-16T10:15:30 listed, 2026-11-05T09:00:00 now"
        );
        let all = changed(&|f| {
            f.size = 1;
            f.filename = "R0000001.JPG".into();
        });
        assert!(all.contains("name") && all.contains("size"), "{all}");

        let err = changed_on_camera(&file, "size 1 listed, 2 now");
        assert_eq!(err.kind, ErrorKind::InvalidInput);
        assert_eq!(err.message, CHANGED_ON_CAMERA);
        assert_eq!(
            err.detail.as_deref(),
            Some("R0001911.JPG (handle 0x08190777) wasn't deleted: size 1 listed, 2 now")
        );
    }
}
