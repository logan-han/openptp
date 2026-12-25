//! Application state shared by commands, the `openptp://` protocol and background tasks.
//!
//! Commands are thin: the logic lives in the async methods here, which need no running Tauri
//! app, so they are tested directly (`tests/demo_flow.rs`). The camera connection itself is
//! [`CameraLink`]; this layer adds settings, the media cache and the core operations on top.

mod job;
mod link;

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::Duration;

use openptp_core::cache::Cache;
use openptp_core::camera::discovery::{self, HotplugHandle};
use openptp_core::camera::{OpenOptions, ProgressFn};
use openptp_core::history::CopyHistory;
use openptp_core::media::MediaService;
use openptp_core::model::{
    CameraDetails, CameraFile, CameraSummary, Catalog, CatalogOptions, CropRequest, CropResult,
    DeleteOutcome, Diagnostics, ItemMetadata, TransferRequest, DEMO_CAMERA_ID,
};
use openptp_core::settings::Settings;
use openptp_core::transfer::{self, EmitFn};
use openptp_core::{editing, CoreError, CoreResult};
use tracing::{debug, info, warn};

use crate::awake::KeepAwake;
use crate::events::EventSink;
use crate::{logging, system};

pub use link::{CameraLink, Connected, CAMERA_SETTLE, UNKNOWN_FILES};

/// Startup prune: cached thumbnails, previews and originals untouched for this long go.
pub const CACHE_MAX_AGE_DAYS: u64 = 30;
/// Log lines included in diagnostics.
const DIAGNOSTIC_LOG_LINES: usize = 200;
/// How long diagnostics wait for fresh camera details before using the last known ones.
const DIAGNOSTIC_CAMERA_WAIT: Duration = Duration::from_secs(5);
/// Why a self-test refuses a camera.
const DEMO_ONLY: &str = "OpenPTP is running its self-test, which only uses the demo camera.";

/// Where OpenPTP keeps its files (from Tauri's path resolver in the app).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppPaths {
    pub config_dir: PathBuf,
    pub cache_dir: PathBuf,
    pub data_dir: PathBuf,
    pub log_dir: PathBuf,
}

impl AppPaths {
    /// Every folder below one root: for tests and throwaway setups.
    pub fn under(root: &Path) -> AppPaths {
        AppPaths {
            config_dir: root.join("config"),
            cache_dir: root.join("cache"),
            data_dir: root.join("data"),
            log_dir: root.join("logs"),
        }
    }

    pub fn settings_file(&self) -> PathBuf {
        self.config_dir.join("settings.json")
    }

    /// Root of the thumbnail, preview, metadata and original cache.
    pub fn media_cache_dir(&self) -> PathBuf {
        self.cache_dir.join("media")
    }

    /// Which files were copied from each camera.
    pub fn copied_dir(&self) -> PathBuf {
        self.data_dir.join("copied")
    }

    /// Where the demo camera's generated photos live.
    pub fn demo_dir(&self) -> PathBuf {
        self.data_dir.join("demo-camera")
    }
}

/// Which picture a media URL asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MediaKind {
    Thumb,
    Preview,
    /// Every pixel of the picture, for 100% zoom.
    Full,
}

/// Why a media request produced no picture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MediaError {
    /// No camera is connected.
    NotConnected,
    /// The URL belongs to an earlier connection.
    StaleSession,
    /// The handle isn't in the current catalogue (deleted, moved, or never listed).
    UnknownHandle,
    /// The file has no picture to show (e.g. a video without a camera thumbnail).
    NoImage,
    /// The media pipeline failed.
    Failed(CoreError),
}

/// Managed by Tauri (`app.manage`).
pub struct AppState {
    paths: AppPaths,
    settings: RwLock<Settings>,
    /// Serialises writes of the settings file.
    settings_writes: tokio::sync::Mutex<()>,
    cache: Arc<Cache>,
    media: Arc<MediaService>,
    copied: Arc<CopyHistory>,
    link: CameraLink,
    hotplug: Mutex<Option<HotplugHandle>>,
    os: tokio::sync::OnceCell<String>,
    /// Set for the self-test: no real camera is listed or connected, whatever is plugged in.
    demo_only: bool,
}

impl AppState {
    /// Open the media cache under `paths` and start disconnected.
    pub fn new(paths: AppPaths, settings: Settings, events: EventSink) -> CoreResult<AppState> {
        let cache = Arc::new(Cache::new(paths.media_cache_dir())?);
        let media = Arc::new(MediaService::new(Arc::clone(&cache)));
        let copied = Arc::new(CopyHistory::new(paths.copied_dir()));
        let link = CameraLink::remembering(events, Arc::clone(&cache), Arc::clone(&copied));
        Ok(AppState {
            paths,
            settings: RwLock::new(settings),
            settings_writes: tokio::sync::Mutex::new(()),
            cache,
            media,
            copied,
            link,
            hotplug: Mutex::new(None),
            os: tokio::sync::OnceCell::new(),
            demo_only: false,
        })
    }

    /// Only the demo camera from now on: no real camera is listed, and connecting to one is
    /// refused before the current connection is touched. The self-test runs like this, so its
    /// moves and deletes can never reach a camera that is plugged in meanwhile.
    pub fn only_demo_camera(mut self) -> AppState {
        self.demo_only = true;
        self
    }

    pub fn paths(&self) -> &AppPaths {
        &self.paths
    }

    /// The current settings.
    pub fn settings(&self) -> Settings {
        self.settings
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub fn cache(&self) -> &Arc<Cache> {
        &self.cache
    }

    pub fn media(&self) -> &Arc<MediaService> {
        &self.media
    }

    pub fn link(&self) -> &CameraLink {
        &self.link
    }

    /// Keep the hotplug watcher running for as long as the state lives (or until shutdown).
    pub fn set_hotplug(&self, handle: HotplugHandle) {
        *self.hotplug.lock().unwrap_or_else(PoisonError::into_inner) = Some(handle);
    }

    // -----------------------------------------------------------------------------------------
    // Cameras
    // -----------------------------------------------------------------------------------------

    /// Real cameras on USB (never the demo camera; none at all with [`Self::only_demo_camera`]).
    /// One that has only just appeared is left out until it has settled (`CAMERA_SETTLE`),
    /// and announced with a `cameras-changed` event then.
    pub async fn list_cameras(&self) -> CoreResult<Vec<CameraSummary>> {
        if self.demo_only {
            return Ok(Vec::new());
        }
        self.link.settled_cameras(list_usb_cameras).await
    }

    /// Connect to `id` (a `CameraSummary::id` or "demo"), closing any current connection.
    pub async fn connect(&self, id: &str, release_system_hold: bool) -> CoreResult<CameraDetails> {
        let id = id.trim().to_string();
        if id.is_empty() {
            return Err(CoreError::invalid_input("Choose a camera to connect to."));
        }
        if self.demo_only && id != DEMO_CAMERA_ID {
            warn!(%id, "refused a camera: the self-test only uses the demo camera");
            return Err(CoreError::invalid_input(DEMO_ONLY).with_detail(format!(
                "Refused to connect to {id} while the self-test runs"
            )));
        }
        let opts = OpenOptions {
            release_system_hold: release_system_hold || self.settings().auto_release_system_hold,
            demo_dir: Some(self.paths.demo_dir()),
        };
        info!(%id, release = opts.release_system_hold, "connecting");
        let media = Arc::clone(&self.media);
        self.link
            .connect(move || async move {
                // The previous connection is closed by now, its transfers stopped. Originals
                // cached before this point stop counting as the camera's files: one cached
                // during an earlier connection can belong to another photo with the same
                // name, size and handle (a card formatted in the camera with numbering reset,
                // or another card), so copies, moves and crops that delete the original
                // download it again. Every attempt counts, even when the open then fails.
                media.begin_connection();
                discovery::open_camera(&id, &opts).await
            })
            .await
    }

    pub async fn disconnect(&self) {
        self.link.disconnect().await;
    }

    /// Fresh details of the connected camera; `None` when not connected, including when the
    /// camera turns out to be gone (the `camera-disconnected` event says why).
    pub async fn camera_details(&self) -> CoreResult<Option<CameraDetails>> {
        let Ok(conn) = self.link.current().await else {
            return Ok(None);
        };
        match conn.camera.details().await {
            Ok(mut details) => {
                details.session = conn.session;
                self.link.update_details(conn.session, &details).await;
                Ok(Some(details))
            }
            Err(err) if err.is_disconnect() => Ok(None),
            Err(err) => Err(err),
        }
    }

    // -----------------------------------------------------------------------------------------
    // Catalogue and media
    // -----------------------------------------------------------------------------------------

    /// Catalogue `storage_ids` (every media storage when empty) with the current pairing
    /// setting and remember its files for media URLs and later commands.
    pub async fn load_catalog(
        &self,
        storage_ids: &[u32],
        progress: ProgressFn<'_>,
    ) -> CoreResult<Catalog> {
        let opts = CatalogOptions {
            pair_raw_jpeg: self.settings().pair_raw_jpeg,
        };
        self.link.load_catalog(storage_ids, opts, progress).await
    }

    pub async fn item_metadata(&self, handle: u32) -> CoreResult<ItemMetadata> {
        let (conn, file) = self.link.file(handle).await?;
        self.media.metadata(conn.camera.as_ref(), &file).await
    }

    /// The picture behind a media URL of `session`.
    pub async fn image(
        &self,
        kind: MediaKind,
        session: u64,
        handle: u32,
    ) -> Result<Vec<u8>, MediaError> {
        let (camera, file) = self.link.media_target(session, handle).await?;
        match kind {
            MediaKind::Thumb => match self.media.thumbnail(camera.as_ref(), &file).await {
                Ok(Some(bytes)) => Ok(bytes),
                Ok(None) => Err(MediaError::NoImage),
                Err(err) => Err(MediaError::Failed(err)),
            },
            MediaKind::Preview => self
                .media
                .preview(camera.as_ref(), &file)
                .await
                .map_err(MediaError::Failed),
            MediaKind::Full => self
                .media
                .full_size(camera.as_ref(), &file)
                .await
                .map_err(MediaError::Failed),
        }
    }

    /// The camera file `handle` and its original in the cache, downloading it first when
    /// needed. Disconnecting stops the download between chunks.
    pub async fn original(&self, handle: u32) -> CoreResult<(CameraFile, PathBuf)> {
        let (conn, file) = self.link.file(handle).await?;
        let path = self
            .media
            .original(conn.camera.as_ref(), &file, &conn.closing)
            .await?;
        Ok((file, path))
    }

    // -----------------------------------------------------------------------------------------
    // Transfers, deletes, edits
    // -----------------------------------------------------------------------------------------

    /// Start copying or moving files in the background and return the job id at once. Events
    /// go to `emit` and end with `Finished`; moved files leave the file index afterwards. Fails
    /// with `DiskFull` when the disk hasn't the room, unless the request says to start anyway.
    pub async fn start_transfer(
        &self,
        mut request: TransferRequest,
        emit: EmitFn,
    ) -> CoreResult<String> {
        request.handles = unique(&request.handles);
        if request.handles.is_empty() {
            return Err(CoreError::invalid_input("Select at least one photo first."));
        }
        destination(&request.destination_dir)?;
        let (conn, files) = self.link.lookup(&request.handles).await?;
        if !request.ignore_free_space {
            transfer::check_room(&files, &request).await?;
        }
        let media = Arc::clone(&self.media);
        let copied = Arc::clone(&self.copied);
        let link = self.link.clone();
        let session = conn.session;
        let camera = conn.camera;
        let job_id = self
            .link
            .spawn_job(session, move |job_id, cancel| async move {
                let _awake = KeepAwake::start("Copying photos from the camera").await;
                let emit = job::remembering(copied, camera.cache_key(), &files, emit);
                let outcome = job::run(camera, media, files, request, job_id, cancel, emit).await;
                link.forget_files(session, &outcome.removed_handles).await;
            });
        Ok(job_id)
    }

    /// Ask a transfer to stop after its current chunk. Unknown ids are ignored: the job has
    /// usually just finished.
    pub fn cancel_transfer(&self, job_id: &str) {
        if self.link.cancel_job(job_id) {
            info!(job = job_id, "cancelling the transfer");
        } else {
            debug!(
                job = job_id,
                "no such transfer running; it has probably finished"
            );
        }
    }

    /// Delete files from the camera, one by one; deleted files leave the file index.
    pub async fn delete_files(&self, handles: &[u32]) -> CoreResult<DeleteOutcome> {
        let handles = unique(handles);
        if handles.is_empty() {
            return Ok(DeleteOutcome::default());
        }
        let (conn, files) = self.link.lookup(&handles).await?;
        if !conn.details.capabilities.can_delete {
            return Err(transfer::camera_cant_delete());
        }
        let outcome = transfer::delete_files(conn.camera.as_ref(), &self.media, &files).await;
        info!(
            deleted = outcome.deleted.len(),
            failed = outcome.failed.len(),
            "deleted from the camera"
        );
        self.link.forget_files(conn.session, &outcome.deleted).await;
        Ok(outcome)
    }

    /// Crop and save a new file; originals listed in `delete_handles` are deleted afterwards
    /// and leave the file index.
    pub async fn crop_and_save(&self, mut request: CropRequest) -> CoreResult<CropResult> {
        destination(&request.destination_dir)?;
        request.delete_handles = unique(&request.delete_handles);
        let mut wanted = Vec::with_capacity(request.delete_handles.len() + 1);
        wanted.push(request.handle);
        wanted.extend_from_slice(&request.delete_handles);
        // One lookup, so the source and the files to delete come from the same session.
        let (conn, mut files) = self.link.lookup(&wanted).await?;
        let source = files.remove(0);
        let suffix = self.settings().crop_suffix;
        let result = editing::crop_and_save(
            Arc::clone(&conn.camera),
            Arc::clone(&self.media),
            source,
            files,
            request,
            &suffix,
        )
        .await?;
        info!(
            path = %result.path,
            width = result.width,
            height = result.height,
            deleted = result.deleted.len(),
            "saved a crop"
        );
        self.link.forget_files(conn.session, &result.deleted).await;
        Ok(result)
    }

    // -----------------------------------------------------------------------------------------
    // Settings and diagnostics
    // -----------------------------------------------------------------------------------------

    /// Validate and store `settings`; returns what was stored (values may be clamped).
    pub async fn save_settings(&self, settings: Settings) -> CoreResult<Settings> {
        let _writing = self.settings_writes.lock().await;
        let path = self.paths.settings_file();
        let saved = run_blocking(move || {
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir).map_err(|err| {
                    CoreError::io("Couldn't create the folder for OpenPTP's settings.", err)
                })?;
            }
            settings.save(&path)
        })
        .await??;
        *self
            .settings
            .write()
            .unwrap_or_else(PoisonError::into_inner) = saved.clone();
        info!("settings saved");
        Ok(saved)
    }

    pub async fn diagnostics(&self, app_version: String) -> CoreResult<Diagnostics> {
        let os = self.os.get_or_init(system::os_description).await.clone();
        let camera = self.diagnostic_camera().await;
        let log_dir = self.paths.log_dir.clone();
        let (log_path, recent_log) = run_blocking(move || {
            (
                logging::current_log_file(&log_dir),
                logging::recent_lines(&log_dir, DIAGNOSTIC_LOG_LINES),
            )
        })
        .await?;
        Ok(Diagnostics {
            app_version,
            os,
            arch: std::env::consts::ARCH.to_string(),
            log_path: log_path.map(|path| path.display().to_string()),
            cache_dir: Some(self.cache.root().display().to_string()),
            camera,
            recent_log,
        })
    }

    /// Fresh details when the camera answers in time, else the last known ones.
    async fn diagnostic_camera(&self) -> Option<CameraDetails> {
        let conn = self.link.current().await.ok()?;
        // The read runs as its own task: giving up on it must not cut a PTP transaction short.
        let camera = Arc::clone(&conn.camera);
        let read = tokio::spawn(async move { camera.details().await });
        match tokio::time::timeout(DIAGNOSTIC_CAMERA_WAIT, read).await {
            Ok(Ok(Ok(mut details))) => {
                details.session = conn.session;
                self.link.update_details(conn.session, &details).await;
                Some(details)
            }
            Ok(Ok(Err(err))) => {
                debug!(error = %err, "diagnostics use the last known camera details");
                Some(conn.details)
            }
            Ok(Err(err)) => {
                warn!(error = %err, "reading camera details for diagnostics failed");
                Some(conn.details)
            }
            Err(_) => {
                debug!("the camera was slow to answer; diagnostics use the last known details");
                Some(conn.details)
            }
        }
    }

    // -----------------------------------------------------------------------------------------
    // Lifecycle
    // -----------------------------------------------------------------------------------------

    /// Stop watching for cameras and close the connection cleanly (transfers are cancelled at
    /// a chunk boundary first).
    pub async fn shutdown(&self) {
        let watcher = self
            .hotplug
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        drop(watcher);
        self.link.disconnect().await;
    }
}

/// Real cameras on USB. Enumeration blocks, so it runs on the blocking pool.
pub async fn list_usb_cameras() -> CoreResult<Vec<CameraSummary>> {
    run_blocking(discovery::list_cameras).await?
}

/// Evict cached originals beyond `limit_mb` and anything older than [`CACHE_MAX_AGE_DAYS`].
pub async fn prune_cache(cache: Arc<Cache>, limit_mb: u64) {
    let limit_bytes = limit_mb.saturating_mul(1024 * 1024);
    match cache.prune(limit_bytes, CACHE_MAX_AGE_DAYS).await {
        Ok(()) => debug!(limit_mb, "pruned the media cache"),
        Err(err) => warn!(error = %err, detail = ?err.detail, "couldn't prune the media cache"),
    }
}

/// Run blocking work (file I/O, USB enumeration, external tools) off the async workers.
pub(crate) async fn run_blocking<T, F>(work: F) -> CoreResult<T>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    tokio::task::spawn_blocking(work).await.map_err(|err| {
        CoreError::internal("A background task failed.").with_detail(err.to_string())
    })
}

/// The handles without repeats, first occurrence first.
fn unique(handles: &[u32]) -> Vec<u32> {
    let mut seen = HashSet::with_capacity(handles.len());
    handles
        .iter()
        .copied()
        .filter(|handle| seen.insert(*handle))
        .collect()
}

/// A destination folder must be given as a full path.
fn destination(dir: &str) -> CoreResult<PathBuf> {
    const CHOOSE: &str = "Choose a folder to save to.";
    if dir.trim().is_empty() {
        return Err(CoreError::invalid_input(CHOOSE).with_detail("The destination folder is empty"));
    }
    let path = PathBuf::from(dir);
    if !path.is_absolute() {
        return Err(
            CoreError::invalid_input(CHOOSE).with_detail(format!("{dir:?} isn't a full path"))
        );
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use openptp_core::ErrorKind;

    use super::*;

    #[test]
    fn paths_below_a_root() {
        let paths = AppPaths::under(Path::new("/tmp/openptp"));
        assert_eq!(
            paths.settings_file(),
            Path::new("/tmp/openptp/config/settings.json")
        );
        assert_eq!(
            paths.media_cache_dir(),
            Path::new("/tmp/openptp/cache/media")
        );
        assert_eq!(paths.demo_dir(), Path::new("/tmp/openptp/data/demo-camera"));
        assert_eq!(paths.log_dir, Path::new("/tmp/openptp/logs"));
    }

    #[test]
    fn unique_keeps_the_first_of_each() {
        assert_eq!(unique(&[5, 3, 5, 1, 3]), [5, 3, 1]);
        assert!(unique(&[]).is_empty());
    }

    #[test]
    fn destinations_must_be_full_paths() {
        assert_eq!(
            destination("/Users/me/Pictures/OpenPTP").unwrap(),
            Path::new("/Users/me/Pictures/OpenPTP")
        );
        for bad in ["", "   ", "Pictures/OpenPTP", "./out"] {
            let err = destination(bad).unwrap_err();
            assert_eq!(err.kind, ErrorKind::InvalidInput, "{bad:?}");
            assert_eq!(err.message, "Choose a folder to save to.");
            assert!(err.detail.is_some());
        }
    }

    #[tokio::test]
    async fn blocking_work_runs_and_reports_panics() {
        assert_eq!(run_blocking(|| 2 + 2).await.unwrap(), 4);
        let err = run_blocking(|| -> u32 { panic!("blocking bug") })
            .await
            .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Internal);
    }
}
