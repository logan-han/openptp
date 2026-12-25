//! The camera connection: which camera is open, its session number, the file index of the
//! last catalogue and the transfer jobs running on it. Knows nothing about Tauri or settings,
//! so it is tested with a mock camera.
//!
//! A catalogue streams: the files the camera reports join the file index as soon as their
//! items go to the UI, so a photo can be viewed, copied, moved, deleted or cropped before the
//! rest of the camera has been read. With a cache for listings, each storage's listing is
//! saved and reused on the next connection when the camera shows nothing changed. With a copy
//! history, the messages and the catalogue say which files were copied to this computer before.
//!
//! Hotplug: a camera that has just appeared on USB is reported once it has stayed for
//! [`CAMERA_SETTLE`], since some re-enumerate straight after they are plugged in.
//!
//! Locking rule: the connection lock is held only to read or swap fields, never across camera
//! I/O. A slow download therefore never holds up a disconnect, and the watched camera can drop
//! a lost connection from inside the call that noticed it.

use std::collections::{hash_map, HashMap, HashSet};
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use futures::future::BoxFuture;
use openptp_core::cache::Cache;
use openptp_core::camera::{Camera, ChunkSink, ListRequest, ListSink, ProgressFn};
use openptp_core::catalog::{self, CatalogStream};
use openptp_core::history::CopyHistory;
use openptp_core::model::{
    CameraDetails, CameraFile, CameraSummary, Catalog, CatalogOptions, CatalogProgress, PhotoItem,
    StorageSummary,
};
use openptp_core::{CancelToken, CoreError, CoreResult, ErrorKind};
use tokio::sync::RwLock;
use tokio::task::JoinHandle;
use tracing::{debug, info, warn};

use super::MediaError;
use crate::events::{AppEvent, CameraDisconnected, EventSink, REASON_UNPLUGGED};

/// Shown when a command names files that aren't in the current catalogue any more.
pub const UNKNOWN_FILES: &str = "Some photos are no longer on the camera. Refresh and try again.";

/// How long closing a connection on purpose waits for its transfers to stop at a chunk
/// boundary before ending the session anyway.
const JOB_STOP_WAIT: Duration = Duration::from_secs(5);

/// A camera that has just appeared on USB is reported to the UI once it has stayed on the bus
/// this long, with no camera coming or going meanwhile. Device note: a Ricoh GR IV dropped
/// off the bus 150 ms after it was first connected and came back 17 s later.
pub const CAMERA_SETTLE: Duration = Duration::from_millis(1_500);

/// Lists the cameras on USB, again whenever asked.
type Lister = Arc<dyn Fn() -> BoxFuture<'static, CoreResult<Vec<CameraSummary>>> + Send + Sync>;

/// The open camera and everything known about it.
struct Connection {
    camera: Arc<dyn Camera>,
    details: CameraDetails,
    session: u64,
    /// Files by handle, from the latest listing of each storage, minus those deleted or moved
    /// since.
    files: HashMap<u32, CameraFile>,
    /// Handles deleted or moved since the latest catalogue load started. The camera may have
    /// listed them before they went, so that load leaves them out of the index and catalogue.
    forgotten: HashSet<u32>,
    /// Storages listed on this connection. A saved listing only stands in for a storage's
    /// first listing: a refresh reads the camera, which may have changed a file in a way the
    /// handles and free space don't show (its protection, say).
    listed: HashSet<u32>,
    closing: CancelToken,
}

impl Connection {
    fn snapshot(&self) -> Connected {
        Connected {
            camera: Arc::clone(&self.camera),
            details: self.details.clone(),
            session: self.session,
            closing: self.closing.clone(),
        }
    }
}

/// What a command needs from the open connection: everything but the file index.
#[derive(Clone)]
pub struct Connected {
    /// The camera, watched: a disconnect noticed by any call drops the connection.
    pub camera: Arc<dyn Camera>,
    /// As of connecting or the last refresh, with `session` filled in.
    pub details: CameraDetails,
    pub session: u64,
    /// Cancelled when the connection is closed on purpose; long downloads stop on it.
    pub closing: CancelToken,
}

impl std::fmt::Debug for Connected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Connected")
            .field("camera", &self.camera.summary().id)
            .field("details", &self.details)
            .field("session", &self.session)
            .field("closing", &self.closing.is_cancelled())
            .finish()
    }
}

struct Job {
    session: u64,
    cancel: CancelToken,
    task: Option<JoinHandle<()>>,
}

/// Cheap to clone; clones share the connection.
#[derive(Clone)]
pub struct CameraLink {
    inner: Arc<Inner>,
}

struct Inner {
    connection: RwLock<Option<Connection>>,
    /// The last session number handed out.
    sessions: AtomicU64,
    /// The last job number handed out.
    job_numbers: AtomicU64,
    jobs: Mutex<HashMap<String, Job>>,
    /// Serialises connecting and disconnecting.
    lifecycle: tokio::sync::Mutex<()>,
    /// Serialises catalogue loads, so the file index matches the catalogues returned.
    catalogue: tokio::sync::Mutex<()>,
    /// Serialises hotplug refreshes, so camera lists reach the UI in the order they were read.
    hotplug: tokio::sync::Mutex<()>,
    /// Cameras on USB that may still be settling.
    arrivals: Mutex<Arrivals>,
    /// Where listings are saved for the next connection; `None` reads every camera in full.
    listings: Option<Arc<Cache>>,
    /// Which files were copied before; `None` takes every file for new.
    copied: Option<Arc<CopyHistory>>,
    events: EventSink,
}

impl CameraLink {
    /// A link that reads every camera in full each time it is catalogued.
    pub fn new(events: EventSink) -> CameraLink {
        CameraLink::build(events, None, None)
    }

    /// A link that saves each storage's listing in `cache` and uses it on the next connection
    /// while the camera lists exactly the same objects with the same free space.
    pub fn saving_listings(events: EventSink, cache: Arc<Cache>) -> CameraLink {
        CameraLink::build(events, Some(cache), None)
    }

    /// [`Self::saving_listings`] that also says which files `copied` has seen copied before.
    pub fn remembering(
        events: EventSink,
        cache: Arc<Cache>,
        copied: Arc<CopyHistory>,
    ) -> CameraLink {
        CameraLink::build(events, Some(cache), Some(copied))
    }

    fn build(
        events: EventSink,
        listings: Option<Arc<Cache>>,
        copied: Option<Arc<CopyHistory>>,
    ) -> CameraLink {
        CameraLink {
            inner: Arc::new(Inner {
                connection: RwLock::new(None),
                sessions: AtomicU64::new(session_seed()),
                job_numbers: AtomicU64::new(0),
                jobs: Mutex::new(HashMap::new()),
                lifecycle: tokio::sync::Mutex::new(()),
                catalogue: tokio::sync::Mutex::new(()),
                hotplug: tokio::sync::Mutex::new(()),
                arrivals: Mutex::new(Arrivals::default()),
                listings,
                copied,
                events,
            }),
        }
    }

    // -----------------------------------------------------------------------------------------
    // Connecting
    // -----------------------------------------------------------------------------------------

    /// Close the current connection (stopping its transfers), then open a camera with `open`
    /// and make it the connection under a new session number.
    pub async fn connect<F, Fut>(&self, open: F) -> CoreResult<CameraDetails>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = CoreResult<Arc<dyn Camera>>>,
    {
        let _lifecycle = self.inner.lifecycle.lock().await;
        self.close_current("another camera is being connected")
            .await;
        let camera = open().await?;
        let mut details = match camera.details().await {
            Ok(details) => details,
            Err(err) => {
                warn!(
                    error = %err,
                    detail = ?err.detail,
                    "the camera opened but couldn't describe itself"
                );
                if let Err(close_err) = camera.close().await {
                    debug!(error = %close_err, "closing the half-open camera failed");
                }
                return Err(err);
            }
        };
        let session = self.inner.sessions.fetch_add(1, Ordering::SeqCst) + 1;
        details.session = session;
        let watched: Arc<dyn Camera> = Arc::new(WatchedCamera {
            inner: camera,
            session,
            link: Arc::downgrade(&self.inner),
        });
        let connection = Connection {
            camera: watched,
            details: details.clone(),
            session,
            files: HashMap::new(),
            forgotten: HashSet::new(),
            listed: HashSet::new(),
            closing: CancelToken::new(),
        };
        *self.inner.connection.write().await = Some(connection);
        info!(
            session,
            id = %details.summary.id,
            model = %details.summary.model,
            firmware = ?details.firmware,
            storages = details.storages.len(),
            "camera ready"
        );
        Ok(details)
    }

    /// Stop the connection's transfers (waiting briefly for them to reach a chunk boundary)
    /// and close the camera. Nothing happens when no camera is connected.
    pub async fn disconnect(&self) {
        let _lifecycle = self.inner.lifecycle.lock().await;
        self.close_current("disconnected on request").await;
    }

    async fn close_current(&self, why: &str) {
        let Some(conn) = self.inner.connection.write().await.take() else {
            return;
        };
        conn.closing.cancel();
        let jobs = self.take_jobs(conn.session);
        if !jobs.is_empty() {
            info!(
                jobs = jobs.len(),
                "stopping transfers before closing the camera"
            );
        }
        for job in &jobs {
            job.cancel.cancel();
        }
        let deadline = tokio::time::Instant::now() + JOB_STOP_WAIT;
        for task in jobs.into_iter().filter_map(|job| job.task) {
            if tokio::time::timeout_at(deadline, task).await.is_err() {
                warn!("a transfer didn't stop in time; closing the camera anyway");
                break;
            }
        }
        match conn.camera.close().await {
            Ok(()) => info!(session = conn.session, why, "closed the camera"),
            Err(err) => warn!(
                session = conn.session,
                error = %err,
                detail = ?err.detail,
                "closing the camera failed"
            ),
        }
    }

    // -----------------------------------------------------------------------------------------
    // Reading the connection
    // -----------------------------------------------------------------------------------------

    /// The open connection, or `NotConnected`.
    pub async fn current(&self) -> CoreResult<Connected> {
        self.inner
            .connection
            .read()
            .await
            .as_ref()
            .map(Connection::snapshot)
            .ok_or_else(CoreError::not_connected)
    }

    /// The current session number, if connected.
    pub async fn session(&self) -> Option<u64> {
        self.inner
            .connection
            .read()
            .await
            .as_ref()
            .map(|conn| conn.session)
    }

    /// The catalogue entries for `handles`, in the same order. Any handle not in the current
    /// catalogue fails the whole lookup with `InvalidInput` ([`UNKNOWN_FILES`]).
    pub async fn lookup(&self, handles: &[u32]) -> CoreResult<(Connected, Vec<CameraFile>)> {
        let slot = self.inner.connection.read().await;
        let conn = slot.as_ref().ok_or_else(CoreError::not_connected)?;
        let mut files = Vec::with_capacity(handles.len());
        let mut missing = Vec::new();
        for &handle in handles {
            match conn.files.get(&handle) {
                Some(file) => files.push(file.clone()),
                None => missing.push(handle),
            }
        }
        if !missing.is_empty() {
            return Err(unknown_files(&missing));
        }
        Ok((conn.snapshot(), files))
    }

    /// The catalogue entry for one handle.
    pub async fn file(&self, handle: u32) -> CoreResult<(Connected, CameraFile)> {
        let (conn, mut files) = self.lookup(&[handle]).await?;
        let file = files.pop().ok_or_else(|| unknown_files(&[handle]))?;
        Ok((conn, file))
    }

    /// What a media URL points at, checked against the session it was made for.
    pub async fn media_target(
        &self,
        session: u64,
        handle: u32,
    ) -> Result<(Arc<dyn Camera>, CameraFile), MediaError> {
        let slot = self.inner.connection.read().await;
        let conn = slot.as_ref().ok_or(MediaError::NotConnected)?;
        if conn.session != session {
            return Err(MediaError::StaleSession);
        }
        let file = conn.files.get(&handle).ok_or(MediaError::UnknownHandle)?;
        Ok((Arc::clone(&conn.camera), file.clone()))
    }

    // -----------------------------------------------------------------------------------------
    // Updating the connection
    // -----------------------------------------------------------------------------------------

    /// Remember fresher details (free space, battery) for `session`.
    pub async fn update_details(&self, session: u64, details: &CameraDetails) {
        let mut slot = self.inner.connection.write().await;
        if let Some(conn) = slot.as_mut().filter(|conn| conn.session == session) {
            conn.details = details.clone();
            conn.details.session = session;
        }
    }

    /// Drop deleted or moved files from the index of `session` (a no-op for a session that
    /// has been replaced meanwhile).
    pub async fn forget_files(&self, session: u64, handles: &[u32]) {
        if handles.is_empty() {
            return;
        }
        let mut slot = self.inner.connection.write().await;
        if let Some(conn) = slot.as_mut().filter(|conn| conn.session == session) {
            let before = conn.files.len();
            for handle in handles {
                conn.files.remove(handle);
                conn.forgotten.insert(*handle);
            }
            debug!(
                session,
                removed = before - conn.files.len(),
                left = conn.files.len(),
                "updated the file index"
            );
        }
    }

    /// List the storages chosen by `storage_ids` (every media storage when empty) and group
    /// the files into items. Their files replace those storages' entries in the file index;
    /// files of storages not listed this time stay, as they do in the UI, unless the storage
    /// has gone. Files deleted or moved while the camera was being read stay out, even when
    /// the camera listed them first. The catalogue's `storages` are all of the camera's, with
    /// fresh free space.
    ///
    /// While the camera is read, `progress` gets the items completed so far (see
    /// `CatalogStream`), each of whose files is in the index before its message is sent, so
    /// commands and media URLs work for it at once.
    pub async fn load_catalog(
        &self,
        storage_ids: &[u32],
        opts: CatalogOptions,
        progress: ProgressFn<'_>,
    ) -> CoreResult<Catalog> {
        let _catalogue = self.inner.catalogue.lock().await;
        let conn = self.current().await?;
        let mut listed_before = HashSet::new();
        if let Some(current) = self
            .inner
            .connection
            .write()
            .await
            .as_mut()
            .filter(|current| current.session == conn.session)
        {
            // Whatever was forgotten until now left the camera before this listing reads it.
            current.forgotten.clear();
            listed_before.clone_from(&current.listed);
        }
        let started = Instant::now();
        let mut details = conn.camera.details().await?;
        details.session = conn.session;
        let storages = select_storages(&details.storages, storage_ids)?;
        let camera_key = conn.camera.cache_key();
        if let Some(copied) = &self.inner.copied {
            copied.open(&camera_key).await;
        }
        let streamer = Streamer {
            link: self,
            session: conn.session,
            camera_key: &camera_key,
            opts,
            stream: Mutex::new(CatalogStream::new(opts, Instant::now())),
            sending: tokio::sync::Mutex::new(()),
            progress,
        };
        let mut files = Vec::new();
        for storage in &storages {
            let saved = self.inner.listings.as_deref();
            let reuse = !listed_before.contains(&storage.id);
            let listed = streamer
                .list(conn.camera.as_ref(), storage, saved, reuse)
                .await?;
            debug!(
                storage = format_args!("{:#010x}", storage.id),
                files = listed.len(),
                "listed a storage"
            );
            files.extend(listed);
        }
        {
            let mut slot = self.inner.connection.write().await;
            let current = slot
                .as_mut()
                .filter(|current| current.session == conn.session)
                .ok_or_else(|| {
                    CoreError::not_connected()
                        .with_detail("The connection changed while the catalogue was loading")
                })?;
            files.retain(|f| !current.forgotten.contains(&f.handle));
            let listed: HashSet<u32> = storages.iter().map(|s| s.id).collect();
            let present: HashSet<u32> = details.storages.iter().map(|s| s.id).collect();
            current
                .files
                .retain(|_, f| !listed.contains(&f.storage_id) && present.contains(&f.storage_id));
            current
                .files
                .extend(files.iter().map(|f| (f.handle, f.clone())));
            current.listed.extend(&listed);
            current.details = details.clone();
        }
        let items = catalog::build_items(&files, opts);
        let file_count = u32::try_from(files.len()).unwrap_or(u32::MAX);
        info!(
            session = conn.session,
            storages = storages.len(),
            files = file_count,
            items = items.len(),
            elapsed_ms = started.elapsed().as_millis() as u64,
            "catalogue loaded"
        );
        Ok(Catalog {
            session: conn.session,
            items,
            file_count,
            storages: details.storages,
            copied: self.copied_before(&camera_key, &files),
        })
    }

    /// The handles of those of `files` that were copied to this computer before.
    fn copied_before<'a>(
        &self,
        camera_key: &str,
        files: impl IntoIterator<Item = &'a CameraFile>,
    ) -> Vec<u32> {
        self.inner
            .copied
            .as_ref()
            .map_or_else(Vec::new, |copied| copied.copied(camera_key, files))
    }

    /// Put streamed items' files in the index of `session` and return the items to send:
    /// files deleted or moved since the load began are left out, an item left with none is
    /// dropped and one left with some is grouped again. Nothing is sent for a connection
    /// that has been replaced.
    async fn index_streamed(
        &self,
        session: u64,
        items: Vec<PhotoItem>,
        opts: CatalogOptions,
    ) -> Vec<PhotoItem> {
        let mut slot = self.inner.connection.write().await;
        let Some(conn) = slot.as_mut().filter(|conn| conn.session == session) else {
            return Vec::new();
        };
        let mut kept = Vec::with_capacity(items.len());
        let mut regroup = Vec::new();
        for item in items {
            if item
                .files
                .iter()
                .any(|f| conn.forgotten.contains(&f.handle))
            {
                regroup.extend(
                    item.files
                        .into_iter()
                        .filter(|f| !conn.forgotten.contains(&f.handle)),
                );
            } else {
                kept.push(item);
            }
        }
        if !regroup.is_empty() {
            kept.extend(catalog::build_items(&regroup, opts));
            catalog::sort_items(&mut kept);
        }
        for file in kept.iter().flat_map(|item| item.files.iter()) {
            conn.files.insert(file.handle, file.clone());
        }
        kept
    }

    // -----------------------------------------------------------------------------------------
    // Hotplug and lost cameras
    // -----------------------------------------------------------------------------------------

    /// After a USB change: list cameras with `list`, tell the UI about those that have
    /// settled, and drop the connection if its (non-demo) camera is no longer on the bus.
    ///
    /// A camera that has just appeared is held back until it has stayed for
    /// [`CAMERA_SETTLE`] with no camera coming or going meanwhile (every USB change starts the
    /// wait again); the cameras are listed again with `list` when it is up.
    pub async fn refresh_cameras<F, Fut>(&self, list: F)
    where
        F: Fn() -> Fut + Send + Sync + 'static,
        Fut: Future<Output = CoreResult<Vec<CameraSummary>>> + Send + 'static,
    {
        self.refresh(lister(list), true).await;
    }

    /// The cameras on USB the UI may show now: those that have settled (see
    /// [`Self::refresh_cameras`]). One held back is announced with a `cameras-changed` event
    /// once it has settled.
    pub async fn settled_cameras<F, Fut>(&self, list: F) -> CoreResult<Vec<CameraSummary>>
    where
        F: Fn() -> Fut + Send + Sync + 'static,
        Fut: Future<Output = CoreResult<Vec<CameraSummary>>> + Send + 'static,
    {
        let list = lister(list);
        let cameras = list().await?;
        let keep = self.connected_usb_camera().await;
        let (settled, wait) = self.lock_arrivals().settle(
            &cameras,
            tokio::time::Instant::now(),
            keep.as_deref(),
            false,
        );
        if let Some(wait) = wait {
            self.recheck_after(wait, list);
        }
        Ok(settled)
    }

    async fn refresh(&self, list: Lister, usb_changed: bool) {
        let _hotplug = self.inner.hotplug.lock().await;
        // Only a connection that existed before the listing can be judged by it: a camera
        // that was mid-reset while being connected may be missing from an older list.
        let listed_for = self.session().await;
        let cameras = match list().await {
            Ok(cameras) => cameras,
            Err(err) => {
                warn!(
                    error = %err,
                    detail = ?err.detail,
                    "couldn't list cameras after a USB change"
                );
                return;
            }
        };
        let keep = self.connected_usb_camera().await;
        let (settled, wait) = self.lock_arrivals().settle(
            &cameras,
            tokio::time::Instant::now(),
            keep.as_deref(),
            usb_changed,
        );
        debug!(
            cameras = cameras.len(),
            settled = settled.len(),
            "the camera list changed"
        );
        self.emit(AppEvent::CamerasChanged(settled));
        if let Some(session) = listed_for {
            self.drop_if_unplugged(session, &cameras).await;
        }
        if let Some(wait) = wait {
            self.recheck_after(wait, list);
        }
    }

    /// Look at the cameras again in `wait`, unless a look is already due.
    fn recheck_after(&self, wait: Duration, list: Lister) {
        if std::mem::replace(&mut self.lock_arrivals().recheck_due, true) {
            return;
        }
        debug!(
            wait_ms = wait.as_millis() as u64,
            "a camera has just appeared; reporting it once it has settled"
        );
        let link = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(wait).await;
            link.lock_arrivals().recheck_due = false;
            link.refresh_boxed(list).await;
        });
    }

    /// A re-check as a boxed future, so the task that runs it has a type of its own.
    fn refresh_boxed(self, list: Lister) -> BoxFuture<'static, ()> {
        Box::pin(async move { self.refresh(list, false).await })
    }

    /// The id of the connected camera, unless it's the demo camera.
    async fn connected_usb_camera(&self) -> Option<String> {
        self.inner
            .connection
            .read()
            .await
            .as_ref()
            .map(|conn| &conn.details.summary)
            .filter(|summary| !summary.is_demo)
            .map(|summary| summary.id.clone())
    }

    fn lock_arrivals(&self) -> MutexGuard<'_, Arrivals> {
        self.inner
            .arrivals
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    async fn drop_if_unplugged(&self, session: u64, cameras: &[CameraSummary]) {
        let unplugged = {
            let mut slot = self.inner.connection.write().await;
            let gone = slot.as_ref().is_some_and(|conn| {
                let summary = &conn.details.summary;
                conn.session == session
                    && !summary.is_demo
                    && !cameras.iter().any(|camera| camera.id == summary.id)
            });
            if gone {
                slot.take()
            } else {
                None
            }
        };
        let Some(conn) = unplugged else {
            return;
        };
        info!(session, id = %conn.details.summary.id, "the camera was unplugged");
        self.emit_disconnected(&conn.details.summary.id, REASON_UNPLUGGED);
        // Closing an unplugged camera can wait for a USB timeout; the UI has been told already.
        let camera = Arc::clone(&conn.camera);
        tokio::spawn(async move {
            if let Err(err) = camera.close().await {
                debug!(error = %err, "closing the unplugged camera failed");
            }
        });
    }

    /// A call on `session` failed because the camera is gone: drop the connection and tell
    /// the UI. Running transfers are left alone; they fail fast on their own and report it.
    async fn lost(&self, session: u64, err: &CoreError) {
        let lost = {
            let mut slot = self.inner.connection.write().await;
            if slot.as_ref().is_some_and(|conn| conn.session == session) {
                slot.take()
            } else {
                None
            }
        };
        if let Some(conn) = lost {
            warn!(
                session,
                id = %conn.details.summary.id,
                error = %err,
                detail = ?err.detail,
                "lost the camera"
            );
            self.emit_disconnected(&conn.details.summary.id, &err.message);
        }
    }

    fn emit_disconnected(&self, id: &str, reason: &str) {
        self.emit(AppEvent::CameraDisconnected(CameraDisconnected {
            id: id.to_string(),
            reason: reason.to_string(),
        }));
    }

    fn emit(&self, event: AppEvent) {
        (self.inner.events)(event);
    }

    // -----------------------------------------------------------------------------------------
    // Jobs
    // -----------------------------------------------------------------------------------------

    /// Run `work(job_id, cancel)` in the background as a job of `session` and return its id
    /// ("job-<n>") straight away. The job is forgotten when `work` finishes.
    pub fn spawn_job<F, Fut>(&self, session: u64, work: F) -> String
    where
        F: FnOnce(String, CancelToken) -> Fut,
        Fut: Future<Output = ()> + Send + 'static,
    {
        let number = self.inner.job_numbers.fetch_add(1, Ordering::SeqCst) + 1;
        let id = format!("job-{number}");
        let cancel = CancelToken::new();
        let work = work(id.clone(), cancel.clone());
        self.lock_jobs().insert(
            id.clone(),
            Job {
                session,
                cancel,
                task: None,
            },
        );
        let link = self.clone();
        let finished = id.clone();
        let task = tokio::spawn(async move {
            work.await;
            link.lock_jobs().remove(&finished);
        });
        // A job that already finished has removed its entry; its handle can simply go.
        if let Some(job) = self.lock_jobs().get_mut(&id) {
            job.task = Some(task);
        }
        id
    }

    /// Ask a job to stop after its current chunk. False when no such job is running (it has
    /// probably just finished).
    pub fn cancel_job(&self, id: &str) -> bool {
        match self.lock_jobs().get(id) {
            Some(job) => {
                job.cancel.cancel();
                true
            }
            None => false,
        }
    }

    /// Ids of the jobs still running.
    pub fn running_jobs(&self) -> Vec<String> {
        let mut ids: Vec<String> = self.lock_jobs().keys().cloned().collect();
        ids.sort();
        ids
    }

    fn take_jobs(&self, session: u64) -> Vec<Job> {
        self.lock_jobs()
            .extract_if(|_, job| job.session == session)
            .map(|(_, job)| job)
            .collect()
    }

    fn lock_jobs(&self) -> MutexGuard<'_, HashMap<String, Job>> {
        self.inner
            .jobs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

/// Which storages a catalogue covers: the requested ones (in camera order), or with none
/// requested every media storage. The UI asks for a hidden storage by its id when the user
/// opens it.
pub(crate) fn select_storages(
    available: &[StorageSummary],
    requested: &[u32],
) -> CoreResult<Vec<StorageSummary>> {
    if requested.is_empty() {
        return Ok(available
            .iter()
            .filter(|storage| storage.is_media)
            .cloned()
            .collect());
    }
    if let Some(missing) = requested
        .iter()
        .find(|id| !available.iter().any(|storage| storage.id == **id))
    {
        return Err(CoreError::new(
            ErrorKind::NotFound,
            "That storage isn't on the camera any more. Refresh and try again.",
        )
        .with_detail(format!(
            "Storage {missing:#010x} isn't among the camera's storages"
        )));
    }
    Ok(available
        .iter()
        .filter(|storage| requested.contains(&storage.id))
        .cloned()
        .collect())
}

fn unknown_files(missing: &[u32]) -> CoreError {
    const SHOWN: usize = 8;
    let mut listed: Vec<String> = missing
        .iter()
        .take(SHOWN)
        .map(|handle| format!("{handle:#010x}"))
        .collect();
    if missing.len() > SHOWN {
        listed.push(format!("and {} more", missing.len() - SHOWN));
    }
    CoreError::invalid_input(UNKNOWN_FILES).with_detail(format!(
        "Not in the current catalogue: {}",
        listed.join(", ")
    ))
}

/// Session numbers start at the wall clock in milliseconds, so they never repeat across
/// launches either: media URLs carry them and are served as immutable. (Milliseconds stay far
/// below 2^53, so JavaScript numbers hold them exactly.)
fn session_seed() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|elapsed| u64::try_from(elapsed.as_millis()).ok())
        .unwrap_or(0)
}

fn lister<F, Fut>(list: F) -> Lister
where
    F: Fn() -> Fut + Send + Sync + 'static,
    Fut: Future<Output = CoreResult<Vec<CameraSummary>>> + Send + 'static,
{
    Arc::new(move || Box::pin(list()))
}

/// Which cameras on USB have settled.
#[derive(Debug, Default)]
struct Arrivals {
    /// Every camera in the latest listing, by id: when it appeared, or `None` once it has
    /// settled (or was there before OpenPTP first looked).
    seen: HashMap<String, Option<tokio::time::Instant>>,
    /// A listing has been made: cameras that turn up from now on are new arrivals.
    primed: bool,
    /// A re-check is scheduled.
    recheck_due: bool,
}

impl Arrivals {
    /// The cameras of `listed` to report at `now`, and how long until the next one held back
    /// settles. The connected camera (`keep`) is never held back. With `usb_changed` every
    /// camera still waiting starts its wait again, since the bus has just changed.
    fn settle(
        &mut self,
        listed: &[CameraSummary],
        now: tokio::time::Instant,
        keep: Option<&str>,
        usb_changed: bool,
    ) -> (Vec<CameraSummary>, Option<Duration>) {
        let primed = std::mem::replace(&mut self.primed, true);
        // A camera that left starts from scratch when it comes back.
        self.seen
            .retain(|id, _| listed.iter().any(|camera| camera.id == *id));
        let mut settled = Vec::with_capacity(listed.len());
        let mut wait: Option<Duration> = None;
        for camera in listed {
            let since = match self.seen.entry(camera.id.clone()) {
                hash_map::Entry::Vacant(entry) => entry.insert(primed.then_some(now)),
                hash_map::Entry::Occupied(entry) => {
                    let since = entry.into_mut();
                    if usb_changed && since.is_some() {
                        *since = Some(now);
                    }
                    since
                }
            };
            if keep == Some(camera.id.as_str()) {
                *since = None;
            }
            if let Some(arrived) = *since {
                let waited = now.saturating_duration_since(arrived);
                if waited < CAMERA_SETTLE {
                    let left = CAMERA_SETTLE - waited;
                    wait = Some(wait.map_or(left, |sooner| sooner.min(left)));
                    continue;
                }
                *since = None;
            }
            settled.push(camera.clone());
        }
        (settled, wait)
    }
}

/// Passes what a storage listing reports on to the UI as it comes: progress, and the items
/// completed since the last message, whose files join the file index first.
struct Streamer<'a> {
    link: &'a CameraLink,
    session: u64,
    camera_key: &'a str,
    opts: CatalogOptions,
    stream: Mutex<CatalogStream>,
    /// Held while messages are made and sent, so they reach the UI in order.
    sending: tokio::sync::Mutex<()>,
    progress: ProgressFn<'a>,
}

/// How often the items released while a walk is busy elsewhere are looked at.
const STREAM_TICK: Duration = Duration::from_millis(100);

impl Streamer<'_> {
    /// List `storage` on `camera`, sending the items whose batch is due every [`STREAM_TICK`]
    /// even while the camera is busy with something else, then everything still held back.
    async fn list(
        &self,
        camera: &dyn Camera,
        storage: &StorageSummary,
        saved: Option<&Cache>,
        reuse: bool,
    ) -> CoreResult<Vec<CameraFile>> {
        let request = ListRequest {
            sink: self,
            saved,
            reuse,
            free_bytes: storage.free_bytes,
        };
        let listed = tokio::sync::Notify::new();
        let listing = async {
            let result = camera.list_storage(storage.id, &request).await;
            listed.notify_one();
            result
        };
        let ticker = async {
            loop {
                tokio::select! {
                    () = tokio::time::sleep(STREAM_TICK) => self.tick().await,
                    () = listed.notified() => break,
                }
            }
        };
        let (result, ()) = tokio::join!(listing, ticker);
        let files = result?;
        self.relay(|stream, now| stream.finish(now)).await;
        Ok(files)
    }

    async fn tick(&self) {
        self.relay(|stream, now| stream.tick(now)).await;
    }

    /// Make messages with `make` and send them, in order with any others.
    async fn relay(&self, make: impl FnOnce(&mut CatalogStream, Instant) -> Vec<CatalogProgress>) {
        let _sending = self.sending.lock().await;
        let messages = make(&mut self.lock(), Instant::now());
        for mut message in messages {
            if !message.new_items.is_empty() {
                let items = std::mem::take(&mut message.new_items);
                message.new_items = self
                    .link
                    .index_streamed(self.session, items, self.opts)
                    .await;
                message.copied = self.link.copied_before(
                    self.camera_key,
                    message.new_items.iter().flat_map(|item| &item.files),
                );
            }
            (self.progress)(message);
        }
    }

    fn lock(&self) -> MutexGuard<'_, CatalogStream> {
        self.stream.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[async_trait]
impl ListSink for Streamer<'_> {
    async fn progress(&self, progress: CatalogProgress) {
        self.relay(|stream, now| stream.progress(progress, now))
            .await;
    }

    async fn files(&self, files: Vec<CameraFile>, from_cache: bool) {
        self.relay(|stream, now| stream.files(files, from_cache, now))
            .await;
    }
}

/// The connected camera as the rest of the app sees it: every call is passed through, and a
/// `Disconnected` failure drops the connection it belongs to before the error goes back to
/// the caller. This covers media, transfers and edits alike, including failures they only
/// report as messages.
struct WatchedCamera {
    inner: Arc<dyn Camera>,
    session: u64,
    link: Weak<Inner>,
}

impl WatchedCamera {
    async fn watch<T>(&self, result: CoreResult<T>) -> CoreResult<T> {
        if let Err(err) = &result {
            if err.is_disconnect() {
                if let Some(inner) = self.link.upgrade() {
                    CameraLink { inner }.lost(self.session, err).await;
                }
            }
        }
        result
    }
}

#[async_trait]
impl Camera for WatchedCamera {
    fn summary(&self) -> CameraSummary {
        self.inner.summary()
    }

    fn cache_key(&self) -> String {
        self.inner.cache_key()
    }

    async fn details(&self) -> CoreResult<CameraDetails> {
        self.watch(self.inner.details().await).await
    }

    async fn list_storage(
        &self,
        storage_id: u32,
        request: &ListRequest<'_>,
    ) -> CoreResult<Vec<CameraFile>> {
        self.watch(self.inner.list_storage(storage_id, request).await)
            .await
    }

    async fn camera_thumbnail(&self, handle: u32) -> CoreResult<Option<Vec<u8>>> {
        self.watch(self.inner.camera_thumbnail(handle).await).await
    }

    async fn read_range(&self, handle: u32, offset: u64, len: u32) -> CoreResult<Vec<u8>> {
        self.watch(self.inner.read_range(handle, offset, len).await)
            .await
    }

    async fn download(
        &self,
        handle: u32,
        size_hint: u64,
        sink: ChunkSink<'_>,
        cancel: &CancelToken,
    ) -> CoreResult<u64> {
        self.watch(self.inner.download(handle, size_hint, sink, cancel).await)
            .await
    }

    async fn delete(&self, file: &CameraFile) -> CoreResult<()> {
        self.watch(self.inner.delete(file).await).await
    }

    async fn close(&self) -> CoreResult<()> {
        self.inner.close().await
    }
}

#[cfg(test)]
mod tests;
