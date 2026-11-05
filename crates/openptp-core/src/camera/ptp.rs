//! Real cameras over USB: PTP via `mtp-rs` (`mtp_rs::ptp::{PtpDevice, PtpSession}`).
//!
//! Only standard PTP operations are used, plus MTP ones when DeviceInfo lists them
//! (GetPartialObject64, GetObjectPropValue). What a camera can do is read from DeviceInfo,
//! never assumed from its maker or model.
//!
//! Device notes: camera behaviour this has to cope with, and where it was seen.
//! - macOS `ptpcamerad` claims every Still Image interface (class 06/01/01) on plug-in, so the
//!   first open fails with exclusive access until it is stopped (see `release`).
//! - Root objects may report ParentObject 0xFFFFFFFF instead of 0, as the DCIM folder does on
//!   the Ricoh GR IV; the catalogue walk treats every form of the root as 0.
//! - Some cameras refuse the class Device Reset request (0x66) with a pipe error (the Ricoh
//!   GR IV does). When a previous host process died mid data phase, such a camera keeps
//!   sending the tail of that transfer: `mtp-rs` drains it on OpenSession, and a USB port
//!   reset is the last resort.
//! - Besides internal memory and card slots, a camera can have stores that hold no photos,
//!   such as the read-only "Software License" store on the Ricoh GR III.
//! - Not every camera can delete over USB (the Ricoh GR III in MTP mode lists no
//!   DeleteObject), so deletes are always gated on DeviceInfo.OperationsSupported.
//! - A data phase that is an exact multiple of 64 KiB ends with a zero-length packet that
//!   `mtp-rs`'s buffered receive doesn't expect (see `receive`), so partial reads, thumbnails
//!   and listings use its streaming receive.
//! - GetObjectInfo is slow next to everything else: about 13 ms an object on a Ricoh GR IV
//!   (firmware 1.20), 18 s for 1,354 files on internal memory. So the catalogue walk streams
//!   files newest first as it reads them (see `walk`), a camera with GetObjectPropList
//!   describes them in a few transactions instead (`prop_list`), and a reconnect reuses the
//!   listing saved last time when the camera lists exactly the same objects with the same free
//!   space.
//!
//! Turns: every transaction waits for its turn on a FIFO lock (`PtpCamera::transact`), so a
//! long download, one GetPartialObject window at a time, lets the thumbnails, previews and
//! deletes that queued meanwhile go between its windows. `mtp-rs` serialises transactions as
//! well, but its lock is not fair, and the download would take it straight back.

mod download;
mod errors;
#[cfg(test)]
mod fake;
mod info;
mod prop_list;
mod receive;
mod usb_reset;
mod walk;

use std::collections::HashMap;
use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use mtp_rs::ptp::{
    DeviceInfo, DevicePropertyCode, ObjectHandle, ObjectInfo, ObjectPropListElement, OperationCode,
    PropertyDataType, PtpDevice, PtpError, PtpSession, ReceiveStream, ResponseCode,
};
use tracing::{debug, info, warn};

use crate::cache::{Fingerprint, SavedListing};
use crate::camera::discovery::{self, run_blocking};
use crate::camera::{
    changed_on_camera, changed_since_listed, release, Camera, ChunkSink, ListRequest, OpenOptions,
};
use crate::cancel::CancelToken;
use crate::error::{CoreError, CoreResult, ErrorKind};
use crate::model::{CameraDetails, CameraFile, CameraSummary, Capabilities};

use download::{PartialOp, Plan};
use info::OpSupport;

/// Bulk transfer timeout for every PTP transaction on the camera.
const IO_TIMEOUT: Duration = Duration::from_secs(10);
/// Upper bound on OpenSession, including `mtp-rs` draining a dead process's leftover transfer.
const SESSION_OPEN_TIMEOUT: Duration = Duration::from_secs(40);
/// Release-and-claim attempts when another process holds the camera, and the time they get.
/// launchd restarts `ptpcamerad` about a second after it is stopped, so each claim follows
/// the release immediately.
const RELEASE_ATTEMPTS: u32 = 10;
const RELEASE_WINDOW: Duration = Duration::from_secs(6);
/// Time a camera gets to re-enumerate after a USB port reset, then how long to keep looking.
const REENUMERATION_WAIT: Duration = Duration::from_millis(1_500);
const REAPPEAR_TIMEOUT: Duration = Duration::from_secs(4);
const REAPPEAR_POLL: Duration = Duration::from_millis(250);
const CLASS_RESET_TIMEOUT: Duration = Duration::from_secs(5);
const CLOSE_TIMEOUT: Duration = Duration::from_secs(3);
/// DeviceBusy answers are retried this many times in total, this far apart.
const BUSY_ATTEMPTS: u32 = 3;
const BUSY_DELAY: Duration = Duration::from_millis(250);

/// A camera connected over USB with an open PTP session.
pub struct PtpCamera {
    summary: CameraSummary,
    cache_key: String,
    device_info: DeviceInfo,
    capabilities: Capabilities,
    ops: OpSupport,
    link: Mutex<Link>,
    /// Objects the catalogue walks found, so a delete knows a file from a folder without
    /// asking the camera.
    known: Mutex<HashMap<u32, Known>>,
    /// Whose turn it is to talk to the camera; tokio's mutex hands it over in the order
    /// callers asked (see the module docs).
    turn: tokio::sync::Mutex<()>,
    /// Set once GetObjectPropList failed or gave an answer the walk can't use: later walks of
    /// this session read each object instead of asking again.
    prop_list_off: AtomicBool,
}

/// One object seen by a catalogue walk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Known {
    storage_id: u32,
    folder: bool,
}

/// The connection state. Operations clone the session out and never hold the lock across an
/// await; `PtpSession` serialises transactions itself. The session owns the USB transport, so
/// dropping the last clone releases the interface.
enum Link {
    Open(Arc<PtpSession>),
    /// The camera went away; every call fails fast with `Disconnected`.
    Lost,
    /// `close` ran; every call fails with `NotConnected`.
    Closed,
}

impl PtpCamera {
    /// Open the USB device for `summary` (from `discovery::list_cameras`) and start a session.
    /// Handles exclusive access (optionally releasing the system hold), stale data phases and
    /// SessionAlreadyOpen.
    pub async fn open(summary: CameraSummary, opts: &OpenOptions) -> CoreResult<PtpCamera> {
        let started = Instant::now();
        info!(
            id = %summary.id,
            model = %summary.model,
            release = opts.release_system_hold,
            "opening camera"
        );
        let (summary, session) = connect(summary, opts).await?;
        let device_info = match session.get_device_info().await {
            Ok(device_info) => device_info,
            Err(err) => {
                let err = CoreError::from(err);
                warn!(error = %err, detail = ?err.detail, "GetDeviceInfo failed after OpenSession");
                return Err(err);
            }
        };
        let camera = PtpCamera::assemble(summary, session, device_info);
        info!(
            id = %camera.summary.id,
            model = %camera.device_info.model,
            firmware = %camera.device_info.device_version,
            can_delete = camera.capabilities.can_delete,
            can_partial_read = camera.capabilities.can_partial_read,
            elapsed_ms = started.elapsed().as_millis() as u64,
            "camera connected"
        );
        Ok(camera)
    }

    /// The camera over an open session whose DeviceInfo has been read.
    fn assemble(mut summary: CameraSummary, session: PtpSession, device_info: DeviceInfo) -> Self {
        info::enrich_summary(&mut summary, &device_info);
        let cache_key = info::cache_key(
            summary.vendor_id,
            summary.product_id,
            summary.serial.as_deref(),
            &summary.id,
        );
        PtpCamera {
            summary,
            cache_key,
            capabilities: info::capabilities(&device_info),
            ops: info::op_support(&device_info),
            device_info,
            link: Mutex::new(Link::Open(Arc::new(session))),
            known: Mutex::new(HashMap::new()),
            turn: tokio::sync::Mutex::new(()),
            prop_list_off: AtomicBool::new(false),
        }
    }

    /// The DeviceInfo read when the session opened (operations, events, properties, formats).
    /// For diagnostics such as `examples/probe.rs`.
    pub fn device_info(&self) -> &DeviceInfo {
        &self.device_info
    }

    fn link(&self) -> MutexGuard<'_, Link> {
        self.link.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn session(&self) -> CoreResult<Arc<PtpSession>> {
        match &*self.link() {
            Link::Open(session) => Ok(Arc::clone(session)),
            Link::Lost => Err(errors::disconnected()),
            Link::Closed => Err(CoreError::not_connected()),
        }
    }

    /// Run one transaction when it is this caller's turn (see the module docs). DeviceBusy
    /// answers are retried a few times, each attempt queueing again so others go first.
    async fn transact<T, F, Fut>(&self, mut op: F) -> Result<T, PtpError>
    where
        F: FnMut() -> Fut,
        Fut: Future<Output = Result<T, PtpError>>,
    {
        retry_busy(|| {
            let attempt = op();
            async move {
                let _turn = self.turn.lock().await;
                attempt.await
            }
        })
        .await
    }

    /// Map a PTP failure, remembering a lost camera so later calls fail fast.
    fn fail(&self, err: PtpError) -> CoreError {
        self.note(CoreError::from(err))
    }

    fn note(&self, err: CoreError) -> CoreError {
        let mut link = self.link();
        match &*link {
            Link::Closed => {
                let detail = err.detail.clone().unwrap_or_else(|| err.message.clone());
                CoreError::not_connected().with_detail(detail)
            }
            Link::Open(_) if err.is_disconnect() => {
                warn!(id = %self.summary.id, error = %err, detail = ?err.detail, "lost the camera");
                let old = std::mem::replace(&mut *link, Link::Lost);
                drop(link);
                drop(old);
                err
            }
            _ => err,
        }
    }

    async fn battery(&self, session: &PtpSession) -> Option<u8> {
        if !self.ops.battery {
            return None;
        }
        let reading = if self.ops.prop_desc {
            self.transact(|| session.get_device_prop_desc(DevicePropertyCode::BatteryLevel))
                .await
                .map(|desc| info::battery_from_desc(&desc))
        } else if self.ops.prop_value {
            self.transact(|| {
                session.get_device_prop_value_typed(
                    DevicePropertyCode::BatteryLevel,
                    PropertyDataType::Uint8,
                )
            })
            .await
            .map(|value| info::battery_from_value(&value))
        } else {
            return None;
        };
        match reading {
            Ok(percent) => percent,
            Err(err) => {
                let err = self.fail(err);
                debug!(error = %err, detail = ?err.detail, "couldn't read the battery level");
                None
            }
        }
    }

    /// One GetPartialObject(64) read, trimmed to `len`.
    async fn partial_read(
        &self,
        session: &Arc<PtpSession>,
        handle: u32,
        offset: u64,
        len: u32,
    ) -> CoreResult<Vec<u8>> {
        let (operation, params) =
            match download::partial_op(offset, self.ops.partial32, self.ops.partial64) {
                // Within reach of the 32-bit offset, which `partial_op` checked.
                Some(PartialOp::Read32) => (
                    OperationCode::GetPartialObject,
                    vec![handle, offset as u32, len],
                ),
                Some(PartialOp::Read64) => (
                    OperationCode::GetPartialObject64,
                    vec![handle, offset as u32, (offset >> 32) as u32, len],
                ),
                None if self.capabilities.can_partial_read => {
                    return Err(errors::partial_read_too_far(offset))
                }
                None => return Err(errors::no_partial_reads()),
            };
        let mut data = self
            .transact(|| receive::receive(session, operation, &params))
            .await
            .map_err(|err| self.fail(err))?;
        data.truncate(len as usize);
        Ok(data)
    }

    /// Remember the files and folders a listing of `storage_id` found, replacing what an
    /// earlier listing of that storage found.
    fn remember(&self, storage_id: u32, files: &[CameraFile], folders: &[u32]) {
        let mut known = self.lock_known();
        known.retain(|_, object| object.storage_id != storage_id);
        let objects = files
            .iter()
            .map(|file| (file.handle, false))
            .chain(folders.iter().map(|handle| (*handle, true)));
        for (handle, folder) in objects {
            known.insert(handle, Known { storage_id, folder });
        }
    }

    /// GetObjectInfo, with the real size of an object over 4 GiB when the camera can say
    /// (ObjectInfo's 32-bit size saturates there).
    async fn object_info(&self, session: &PtpSession, handle: u32) -> CoreResult<ObjectInfo> {
        let object = ObjectHandle(handle);
        let info = self
            .transact(|| session.get_object_info(object))
            .await
            .map_err(|err| self.fail(err))?;
        if info.size != u64::from(u32::MAX) || !self.ops.object_prop_value {
            return Ok(info);
        }
        match self.transact(|| session.get_object_info_full(object)).await {
            Ok(full) => Ok(full),
            Err(err) => {
                let err = self.fail(err);
                if walk::is_fatal(&err) {
                    return Err(err);
                }
                debug!(
                    handle = format_args!("{handle:#010x}"),
                    error = %err,
                    "couldn't read the 64-bit size"
                );
                Ok(info)
            }
        }
    }

    /// Check, right before DeleteObject, that `file`'s handle still names that file. Never a
    /// folder: DeleteObject on one can remove everything inside, and 0xFFFFFFFF asks to delete
    /// every object on the camera. A folder a listing found is refused without asking; for
    /// anything else the camera is asked again (GetObjectInfo), and the delete is refused when
    /// the object is a folder, is protected now, or no longer has the name, size and capture
    /// time the catalogue lists (it may be another file under a reused handle).
    async fn confirm_unchanged(&self, session: &PtpSession, file: &CameraFile) -> CoreResult<()> {
        let handle = file.handle;
        if handle == walk::PARENT_ANY || handle == walk::PARENT_ROOT {
            return Err(not_a_file(handle, "is not an object handle"));
        }
        let known_folder = self
            .lock_known()
            .get(&handle)
            .is_some_and(|object| object.folder);
        let info = if known_folder {
            None
        } else {
            Some(self.object_info(session, handle).await?)
        };
        let Some(info) = info.filter(|info| !info.is_folder()) else {
            warn!(
                handle = format_args!("{handle:#010x}"),
                "refusing to delete a folder"
            );
            return Err(not_a_file(handle, "is a folder (association)"));
        };
        let now = walk::camera_file(
            handle,
            file.storage_id,
            file.parent,
            file.folder.clone(),
            &info,
        );
        if let Some(changes) = changed_since_listed(file, &now) {
            warn!(
                handle = format_args!("{handle:#010x}"),
                file = %file.filename,
                %changes,
                "the camera's file no longer matches the catalogue; not deleting it"
            );
            return Err(changed_on_camera(file, &changes));
        }
        if now.protected {
            return Err(
                CoreError::new(ErrorKind::WriteProtected, errors::WRITE_PROTECTED).with_detail(
                    format!(
                        "{} is protected on the camera now (ProtectionStatus), so OpenPTP didn't ask the camera to delete it",
                        file.filename
                    ),
                ),
            );
        }
        Ok(())
    }

    fn lock_known(&self) -> MutexGuard<'_, HashMap<u32, Known>> {
        self.known.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[async_trait]
impl Camera for PtpCamera {
    fn summary(&self) -> CameraSummary {
        self.summary.clone()
    }

    fn cache_key(&self) -> String {
        self.cache_key.clone()
    }

    async fn details(&self) -> CoreResult<CameraDetails> {
        let session = self.session()?;
        let battery_percent = self.battery(&session).await;
        let ids = self
            .transact(|| session.get_storage_ids())
            .await
            .map_err(|err| self.fail(err))?;
        let mut storages = Vec::with_capacity(ids.len());
        for id in ids {
            if !info::is_present_storage(id.0) {
                debug!(
                    storage = format_args!("{:#010x}", id.0),
                    "skipping an empty storage slot"
                );
                continue;
            }
            match self.transact(|| session.get_storage_info(id)).await {
                Ok(storage) => storages.push(info::storage_summary(id.0, &storage)),
                Err(err) => {
                    let err = self.fail(err);
                    if walk::is_fatal(&err) {
                        return Err(err);
                    }
                    warn!(
                        storage = format_args!("{:#010x}", id.0),
                        error = %err,
                        detail = ?err.detail,
                        "skipping a storage the camera couldn't describe"
                    );
                }
            }
        }
        info::distinct_labels(&mut storages);
        let firmware = self.device_info.device_version.trim();
        Ok(CameraDetails {
            summary: self.summary.clone(),
            firmware: (!firmware.is_empty()).then(|| firmware.to_string()),
            battery_percent,
            capabilities: self.capabilities.clone(),
            storages,
            session: 0,
        })
    }

    async fn list_storage(
        &self,
        storage_id: u32,
        request: &ListRequest<'_>,
    ) -> CoreResult<Vec<CameraFile>> {
        let session = self.session()?;
        let started = Instant::now();
        let source = SessionObjects {
            camera: self,
            session: &session,
        };
        let root = walk::list_root(&source, storage_id).await?;
        let fingerprint = Fingerprint::new(&root.handles, request.free_bytes);
        if let Some(saved) = request
            .reuse(&self.cache_key, storage_id, &fingerprint)
            .await
        {
            self.remember(storage_id, &saved.files, &saved.folders);
            debug!(
                storage = format_args!("{storage_id:#010x}"),
                files = saved.files.len(),
                objects = fingerprint.objects(),
                listings = root.listings,
                elapsed_ms = started.elapsed().as_millis() as u64,
                "the camera lists what it did last time; using the saved listing"
            );
            return Ok(saved.files);
        }
        let walked = walk::walk_storage(&source, storage_id, root, request.sink).await?;
        self.remember(storage_id, &walked.files, &walked.folders);
        let stats = &walked.stats;
        debug!(
            storage = format_args!("{storage_id:#010x}"),
            files = stats.files,
            folders = stats.folders,
            listings = stats.listings,
            handles_listed = stats.handles_listed,
            duplicates = stats.duplicates,
            bulk = stats.bulk,
            outside_root = stats.outside_root,
            skipped = stats.skipped,
            other_storage = stats.other_storage,
            depth_limited = stats.depth_limited,
            root_parent = format_args!("{:#010x}", stats.root_parent),
            elapsed_ms = started.elapsed().as_millis() as u64,
            "catalogue walk finished"
        );
        if walked.complete() {
            let listing = SavedListing {
                fingerprint,
                files: walked.files.clone(),
                folders: walked.folders.clone(),
            };
            request.save(&self.cache_key, storage_id, listing).await;
        }
        Ok(walked.files)
    }

    async fn camera_thumbnail(&self, handle: u32) -> CoreResult<Option<Vec<u8>>> {
        let session = self.session()?;
        if !self.ops.thumbnails {
            return Ok(None);
        }
        let params = [handle];
        let thumb = self
            .transact(|| receive::receive(&session, OperationCode::GetThumb, &params))
            .await;
        match thumb {
            Ok(data) if data.is_empty() => Ok(None),
            Ok(data) => Ok(Some(data)),
            Err(PtpError::Protocol {
                code:
                    ResponseCode::NoThumbnailPresent
                    | ResponseCode::OperationNotSupported
                    | ResponseCode::InvalidObjectFormatCode,
                ..
            }) => Ok(None),
            Err(err) => Err(self.fail(err)),
        }
    }

    async fn read_range(&self, handle: u32, offset: u64, len: u32) -> CoreResult<Vec<u8>> {
        let session = self.session()?;
        if len == 0 {
            return Ok(Vec::new());
        }
        self.partial_read(&session, handle, offset, len).await
    }

    async fn download(
        &self,
        handle: u32,
        size_hint: u64,
        sink: ChunkSink<'_>,
        cancel: &CancelToken,
    ) -> CoreResult<u64> {
        let session = self.session()?;
        cancel.check()?;
        let size = download::known_size(size_hint);
        let plan = download::plan(size_hint, self.ops.partial32, self.ops.partial64);
        debug!(
            handle = format_args!("{handle:#010x}"),
            size_hint,
            ?plan,
            "downloading"
        );
        match plan {
            Plan::Windows => {
                let ranges = HandleRanges {
                    camera: self,
                    session: &session,
                    handle,
                };
                download::windowed(&ranges, size, download::WINDOW, sink, cancel).await
            }
            Plan::Stream => {
                // One data phase for the whole object: the turn is this download's until the
                // object is complete or cancelled.
                let turn = self.turn.lock().await;
                let opened = match size {
                    Some(len) => {
                        session
                            .execute_with_receive_stream_sized(
                                OperationCode::GetObject,
                                &[handle],
                                len,
                            )
                            .await
                    }
                    None => session.get_object_stream(ObjectHandle(handle)).await,
                };
                let stream = opened.map_err(|err| self.fail(err))?;
                let mut object = ObjectChunks {
                    camera: self,
                    stream,
                    _turn: turn,
                };
                download::pump(&mut object, size, sink, cancel).await
            }
        }
    }

    async fn delete(&self, file: &CameraFile) -> CoreResult<()> {
        let session = self.session()?;
        if !self.capabilities.can_delete {
            return Err(errors::cant_delete());
        }
        let handle = file.handle;
        self.confirm_unchanged(&session, file).await?;
        match self
            .transact(|| session.delete_object(ObjectHandle(handle)))
            .await
        {
            Ok(()) => {
                self.lock_known().remove(&handle);
                debug!(
                    handle = format_args!("{handle:#010x}"),
                    "deleted from the camera"
                );
                Ok(())
            }
            Err(PtpError::Protocol {
                code: ResponseCode::OperationNotSupported,
                ..
            }) => Err(CoreError::unsupported(errors::CANT_DELETE).with_detail(
                "The camera answered DeleteObject (0x100B) with OperationNotSupported",
            )),
            Err(err) => Err(self.fail(err)),
        }
    }

    async fn close(&self) -> CoreResult<()> {
        let previous = std::mem::replace(&mut *self.link(), Link::Closed);
        if let Link::Open(session) = previous {
            // Waits for any transaction in flight, then ends the session; errors don't matter
            // because the USB interface is released either way.
            let close = async {
                let _turn = self.turn.lock().await;
                session.execute(OperationCode::CloseSession, &[]).await
            };
            match tokio::time::timeout(CLOSE_TIMEOUT, close).await {
                Ok(Ok(response)) => debug!(code = ?response.code, "closed the PTP session"),
                Ok(Err(err)) => {
                    debug!(error = %err, "CloseSession failed; releasing the camera anyway")
                }
                Err(_) => debug!("CloseSession timed out; releasing the camera anyway"),
            }
            info!(id = %self.summary.id, "camera closed");
        }
        Ok(())
    }
}

/// OpenPTP deletes files only.
fn not_a_file(handle: u32, what: &str) -> CoreError {
    CoreError::invalid_input("Only files can be deleted, not folders.").with_detail(format!(
        "Object {handle:#010x} {what}, so it wasn't deleted"
    ))
}

/// Retry while the camera answers DeviceBusy, a few times.
async fn retry_busy<T, F, Fut>(mut op: F) -> Result<T, PtpError>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<T, PtpError>>,
{
    let mut attempt = 1;
    loop {
        match op().await {
            Err(PtpError::Protocol {
                code: ResponseCode::DeviceBusy,
                operation,
            }) if attempt < BUSY_ATTEMPTS => {
                debug!(?operation, attempt, "the camera is busy; retrying");
                tokio::time::sleep(BUSY_DELAY).await;
                attempt += 1;
            }
            other => return other,
        }
    }
}

/// The catalogue walk's view of a live session.
struct SessionObjects<'a> {
    camera: &'a PtpCamera,
    session: &'a Arc<PtpSession>,
}

#[async_trait]
impl walk::ObjectSource for SessionObjects<'_> {
    async fn handles(&self, storage_id: u32, parent: u32) -> CoreResult<Vec<u32>> {
        // Any format (0), sent as GetObjectHandles' three parameters.
        let params = [storage_id, 0, parent];
        let data = self
            .camera
            .transact(|| receive::receive(self.session, OperationCode::GetObjectHandles, &params))
            .await
            .map_err(|err| self.camera.fail(err))?;
        receive::u32_array(&data).map_err(|err| self.camera.fail(err))
    }

    async fn info(&self, handle: u32) -> CoreResult<ObjectInfo> {
        self.camera.object_info(self.session, handle).await
    }

    /// GetObjectPropList for every object, one property at a time (see `prop_list`). Any
    /// failure but a lost camera, or an answer that can't be used, turns the bulk path off for
    /// the session, and the walk reads each object instead.
    async fn bulk(&self, storage_id: u32) -> CoreResult<Option<HashMap<u32, ObjectInfo>>> {
        let camera = self.camera;
        if !camera.ops.object_prop_list || camera.prop_list_off.load(Ordering::SeqCst) {
            return Ok(None);
        }
        let started = Instant::now();
        let give_up = |why: &str| {
            camera.prop_list_off.store(true, Ordering::SeqCst);
            warn!(
                why,
                elapsed_ms = started.elapsed().as_millis() as u64,
                "GetObjectPropList didn't work; reading each object instead"
            );
        };
        let mut elements = Vec::new();
        for property in prop_list::PROPERTIES {
            let params = prop_list::params(property);
            let answer = camera
                .transact(|| {
                    receive::receive(self.session, OperationCode::GetObjectPropList, &params)
                })
                .await;
            let data = match answer {
                Ok(data) => data,
                Err(err) => {
                    let err = camera.fail(err);
                    // Only a lost camera ends the walk: one too slow or too busy to describe
                    // everything at once may still describe each object in time.
                    if matches!(err.kind, ErrorKind::Disconnected | ErrorKind::NotConnected) {
                        return Err(err);
                    }
                    let detail = err.detail.as_deref().unwrap_or(&err.message);
                    give_up(&format!("{property:?}: {detail}"));
                    return Ok(None);
                }
            };
            match ObjectPropListElement::list_from_bytes(&data) {
                Ok(answer) => {
                    elements.extend(answer.into_iter().filter(|e| e.property == property));
                }
                Err(err) => {
                    give_up(&format!("{property:?}: {err}"));
                    return Ok(None);
                }
            }
        }
        match prop_list::objects(elements, storage_id) {
            Ok(objects) => {
                debug!(
                    storage = format_args!("{storage_id:#010x}"),
                    objects = objects.len(),
                    elapsed_ms = started.elapsed().as_millis() as u64,
                    "described the storage's objects with GetObjectPropList"
                );
                Ok(Some(objects))
            }
            Err(why) => {
                give_up(&why);
                Ok(None)
            }
        }
    }
}

/// Partial reads of one object for the windowed download.
struct HandleRanges<'a> {
    camera: &'a PtpCamera,
    session: &'a Arc<PtpSession>,
    handle: u32,
}

#[async_trait]
impl download::RangeSource for HandleRanges<'_> {
    async fn read_at(&self, offset: u64, len: u32) -> CoreResult<Vec<u8>> {
        self.camera
            .partial_read(self.session, self.handle, offset, len)
            .await
    }
}

/// A GetObject data phase for the streamed download, with the camera's turn held until it
/// is dropped.
struct ObjectChunks<'a> {
    camera: &'a PtpCamera,
    stream: ReceiveStream,
    _turn: tokio::sync::MutexGuard<'a, ()>,
}

#[async_trait]
impl download::ObjectStream for ObjectChunks<'_> {
    async fn next_chunk(&mut self) -> Option<CoreResult<Vec<u8>>> {
        let chunk = self.stream.next_chunk().await?;
        Some(
            chunk
                .map(|bytes| bytes.to_vec())
                .map_err(|err| self.camera.fail(err)),
        )
    }

    async fn cancel(&mut self) -> CoreResult<()> {
        self.stream
            .cancel(mtp_rs::DEFAULT_CANCEL_TIMEOUT)
            .await
            .map_err(|err| self.camera.fail(err))
    }
}

// ---------------------------------------------------------------------------------------------
// Opening
// ---------------------------------------------------------------------------------------------

/// Why OpenSession failed.
enum SessionFailure {
    /// The camera didn't answer sensibly (timeout, USB fault, garbled reply): worth a reset.
    Stuck(PtpError),
    /// Anything else, already mapped.
    Fatal(CoreError),
}

fn is_stuck(err: &PtpError) -> bool {
    matches!(
        err,
        PtpError::Timeout | PtpError::Io(_) | PtpError::InvalidData { .. }
    )
}

/// Claim the camera and open a session, resetting its USB port once if the session is stuck.
async fn connect(
    summary: CameraSummary,
    opts: &OpenOptions,
) -> CoreResult<(CameraSummary, PtpSession)> {
    let location = location_of(&summary)?;
    let device = claim(&summary, location, opts).await?;
    let first = match start_session(&device).await {
        Ok(session) => return Ok((summary, session)),
        Err(SessionFailure::Fatal(err)) => return Err(err),
        Err(SessionFailure::Stuck(err)) => err,
    };
    warn!(id = %summary.id, error = %first, "the camera didn't open a session; resetting it");
    // What is on the bus now, so another camera of the same model isn't taken for this one
    // when it comes back.
    let before = match run_blocking(discovery::list_cameras).await {
        Ok(Ok(cameras)) => cameras,
        Ok(Err(err)) | Err(err) => {
            debug!(error = %err, "listing cameras before the reset failed");
            Vec::new()
        }
    };
    let tried = recover_stuck(device, &summary, location).await;

    let Some(again) = reappeared(&summary, &before).await else {
        return Err(errors::not_responding().with_detail(format!(
            "OpenSession failed: {first}. Recovery: {tried}. \
             The camera didn't come back on the USB bus."
        )));
    };
    let location = location_of(&again)?;
    let device = claim(&again, location, opts).await?;
    match start_session(&device).await {
        Ok(session) => {
            info!(id = %again.id, "the camera opened a session after the reset");
            Ok((again, session))
        }
        Err(SessionFailure::Fatal(err)) => Err(err),
        Err(SessionFailure::Stuck(second)) => Err(errors::not_responding().with_detail(format!(
            "OpenSession failed: {first}. Recovery: {tried}. After the reset: {second}."
        ))),
    }
}

fn location_of(summary: &CameraSummary) -> CoreResult<u64> {
    discovery::location_from_id(&summary.id).ok_or_else(|| {
        CoreError::invalid_input("That isn't a USB camera.")
            .with_detail(format!("{:?} is not a usb-<location> id", summary.id))
    })
}

async fn start_session(device: &PtpDevice) -> Result<PtpSession, SessionFailure> {
    debug!("opening a PTP session");
    match tokio::time::timeout(SESSION_OPEN_TIMEOUT, device.open_session()).await {
        Ok(Ok(session)) => Ok(session),
        Ok(Err(err)) if is_stuck(&err) => Err(SessionFailure::Stuck(err)),
        Ok(Err(err)) => Err(SessionFailure::Fatal(CoreError::from(err))),
        Err(_) => Err(SessionFailure::Stuck(PtpError::Timeout)),
    }
}

/// Claim the USB interface, releasing the system's hold first when the user allowed it.
async fn claim(
    summary: &CameraSummary,
    location: u64,
    opts: &OpenOptions,
) -> CoreResult<PtpDevice> {
    debug!(id = %summary.id, "claiming the camera's USB interface");
    match PtpDevice::open_by_location_with_timeout(location, IO_TIMEOUT).await {
        Ok(device) => Ok(device),
        Err(err) if err.is_exclusive_access() => {
            debug!(id = %summary.id, error = %err, "another process holds the camera");
            let target = release_target(summary, location).await;
            if opts.release_system_hold {
                release_and_claim(summary, location, &target).await
            } else {
                Err(exclusive_access_error(&target, err.to_string(), &[], None).await)
            }
        }
        Err(err) => Err(claim_error(summary, err)),
    }
}

/// This camera as a release target, with its place on the bus when it can be found.
async fn release_target(summary: &CameraSummary, location: u64) -> release::ReleaseTarget {
    let target = usb_reset::ResetTarget {
        location_id: location,
        vendor_id: summary.vendor_id,
        product_id: summary.product_id,
        serial: summary.serial.clone(),
    };
    let fallback = release::ReleaseTarget::for_model(
        summary.vendor_id,
        summary.product_id,
        summary.serial.clone(),
    );
    run_blocking(move || usb_reset::release_target(&target))
        .await
        .unwrap_or(fallback)
}

/// Release this camera and claim it straight away (see `claim_releasing`).
async fn release_and_claim(
    summary: &CameraSummary,
    location: u64,
    target: &release::ReleaseTarget,
) -> CoreResult<PtpDevice> {
    let released = claim_releasing(
        || {
            let target = target.clone();
            async move {
                run_blocking(move || release::release(&target))
                    .await
                    .unwrap_or_else(|err| {
                        warn!(error = %err, "releasing the camera failed");
                        release::Release::default()
                    })
            }
        },
        || PtpDevice::open_by_location_with_timeout(location, IO_TIMEOUT),
        PtpError::is_exclusive_access,
        release::holder_restarts(),
    )
    .await;
    match released {
        Ok(device) => {
            info!(id = %summary.id, "claimed the camera after releasing its holder");
            Ok(device)
        }
        Err(Unclaimed::Failed(err)) => Err(claim_error(summary, err)),
        Err(Unclaimed::Held {
            technical,
            actions,
            other_holder,
        }) => {
            warn!(id = %summary.id, ?other_holder, "the camera is still held after releasing it");
            Err(exclusive_access_error(target, technical, &actions, other_holder).await)
        }
    }
}

/// Why the camera couldn't be claimed after releasing it.
#[derive(Debug)]
enum Unclaimed<E> {
    /// Something still holds it: the last USB error, what the releases did, and the holder
    /// OpenPTP left alone, if any.
    Held {
        technical: String,
        actions: Vec<String>,
        other_holder: Option<String>,
    },
    /// Claiming failed some other way.
    Failed(E),
}

/// Release, then claim straight away, a few times within `RELEASE_WINDOW`. A claim error
/// that `held` accepts means the camera is still held.
///
/// A release that found nothing to stop isn't repeated, and neither is one that met a holder
/// OpenPTP leaves alone: the claim is tried once and fails. When the holder comes back by
/// itself (`restarts`: launchd relaunches `ptpcamerad` about a second after it is stopped),
/// each later claim follows a release of its own; otherwise one release is enough and only
/// the claim is tried again while the holder lets go.
async fn claim_releasing<D, E, R, RFut, C, CFut>(
    mut release: R,
    mut claim: C,
    held: impl Fn(&E) -> bool,
    restarts: bool,
) -> Result<D, Unclaimed<E>>
where
    E: std::fmt::Display,
    R: FnMut() -> RFut,
    RFut: Future<Output = release::Release>,
    C: FnMut() -> CFut,
    CFut: Future<Output = Result<D, E>>,
{
    let deadline = tokio::time::Instant::now() + RELEASE_WINDOW;
    let mut actions: Vec<String> = Vec::new();
    let mut technical = String::new();
    let mut other_holder = None;
    let mut released_any = false;
    let mut release_now = true;
    for attempt in 1..=RELEASE_ATTEMPTS {
        if release_now {
            let done = release().await;
            debug!(
                attempt,
                released = done.report.released,
                actions = ?done.report.actions,
                "released the camera"
            );
            for action in done.report.actions {
                if !actions.contains(&action) {
                    actions.push(action);
                }
            }
            released_any |= done.report.released;
            other_holder = done.other_holder.or(other_holder);
        }
        release_now = restarts && released_any;
        match claim().await {
            Ok(device) => {
                debug!(attempt, "claimed the camera");
                return Ok(device);
            }
            Err(err) if held(&err) => {
                debug!(attempt, error = %err, "the camera is still held");
                technical = err.to_string();
            }
            Err(err) => return Err(Unclaimed::Failed(err)),
        }
        if !released_any || other_holder.is_some() {
            break;
        }
        let pause = release_backoff(attempt);
        if tokio::time::Instant::now() + pause >= deadline {
            break;
        }
        tokio::time::sleep(pause).await;
    }
    Err(Unclaimed::Held {
        technical,
        actions,
        other_holder,
    })
}

/// 150 ms after the first attempt, growing to 300 ms.
fn release_backoff(attempt: u32) -> Duration {
    Duration::from_millis(u64::from(150 + 25 * attempt.saturating_sub(1)).min(300))
}

/// The exclusive-access error, worded after the holder: `known` when a release already met
/// it, else whatever the system says holds the camera.
async fn exclusive_access_error(
    target: &release::ReleaseTarget,
    technical: String,
    actions: &[String],
    known: Option<String>,
) -> CoreError {
    let owner = match known {
        Some(owner) => Some(owner),
        None => {
            let target = target.clone();
            run_blocking(move || release::exclusive_owner_of(&target))
                .await
                .ok()
                .flatten()
        }
    };
    errors::exclusive_access_by(owner.as_deref()).with_detail(exclusive_access_detail(
        owner.as_deref(),
        actions,
        &technical,
    ))
}

/// "Held by ptpcamerad (pid 523). Tried: Stopped ptpcamerad (pid 523). USB error: ...".
fn exclusive_access_detail(owner: Option<&str>, actions: &[String], technical: &str) -> String {
    let mut parts = Vec::new();
    if let Some(owner) = owner {
        parts.push(format!("Held by {owner}."));
    }
    if !actions.is_empty() {
        parts.push(format!("Tried: {}", actions.join(" ")));
    }
    if !technical.is_empty() {
        parts.push(technical.to_string());
    }
    parts.join(" ")
}

/// A claim failure other than exclusive access, with remediation for permission errors.
///
/// On Linux the detail of a permission error is exactly the commands that fix it, since the
/// app shows it as something to paste into a terminal; the explanation is the message and the
/// USB error goes to the log.
fn claim_error(summary: &CameraSummary, err: PtpError) -> CoreError {
    let core = CoreError::from(err);
    debug!(id = %summary.id, error = %core, detail = ?core.detail, "claiming the camera failed");
    if core.kind != ErrorKind::PermissionDenied {
        return core;
    }
    let technical = core.detail.clone().unwrap_or_default();
    if cfg!(target_os = "linux") {
        warn!(
            id = %summary.id,
            vendor = format_args!("{:04x}", summary.vendor_id),
            usb_error = %technical,
            "the system refused access to the camera; it needs a udev rule"
        );
        return CoreError::new(
            ErrorKind::PermissionDenied,
            release::linux_permission_message(summary.vendor_id),
        )
        .with_detail(release::linux_permission_help(summary.vendor_id));
    }
    errors::permission_denied().with_detail(technical)
}

/// The class reset, then a USB port reset, then a pause for re-enumeration. Returns what was
/// tried, for the error detail.
async fn recover_stuck(device: PtpDevice, summary: &CameraSummary, location: u64) -> String {
    let mut tried = Vec::new();
    match tokio::time::timeout(CLASS_RESET_TIMEOUT, device.reset_device()).await {
        Ok(Ok(())) => {
            debug!("the camera accepted the Still Image class reset");
            tried.push("class reset accepted".to_string());
        }
        Ok(Err(err)) => {
            debug!(error = %err, "the camera refused the Still Image class reset");
            tried.push(format!("class reset refused ({err})"));
        }
        Err(_) => {
            debug!("the Still Image class reset timed out");
            tried.push("class reset timed out".to_string());
        }
    }
    // Release the interface: macOS won't reset a device while one of its interfaces is claimed.
    drop(device);

    let target = usb_reset::ResetTarget {
        location_id: location,
        vendor_id: summary.vendor_id,
        product_id: summary.product_id,
        serial: summary.serial.clone(),
    };
    match run_blocking(move || usb_reset::reset_port(&target)).await {
        Ok(Ok(())) => {
            info!(id = %summary.id, "reset the camera's USB port");
            tried.push("USB port reset".to_string());
        }
        Ok(Err(reason)) => {
            warn!(id = %summary.id, reason = %reason, "USB port reset failed");
            tried.push(format!("USB port reset failed ({reason})"));
        }
        Err(err) => {
            warn!(error = %err, "USB port reset task failed");
            tried.push("USB port reset failed".to_string());
        }
    }
    tokio::time::sleep(REENUMERATION_WAIT).await;
    tried.join(", ")
}

/// Find the camera again after a reset (see `discovery::find_same_camera`), looking until
/// `REAPPEAR_TIMEOUT` rather than settling for another camera.
async fn reappeared(original: &CameraSummary, before: &[CameraSummary]) -> Option<CameraSummary> {
    let deadline = Instant::now() + REAPPEAR_TIMEOUT;
    loop {
        match run_blocking(discovery::list_cameras).await {
            Ok(Ok(cameras)) => {
                if let Some(found) = discovery::find_same_camera(&cameras, original, before) {
                    debug!(id = %found.id, "found the camera again after the reset");
                    return Some(found);
                }
            }
            Ok(Err(err)) | Err(err) => {
                debug!(error = %err, "listing cameras after the reset failed")
            }
        }
        if Instant::now() >= deadline {
            return None;
        }
        tokio::time::sleep(REAPPEAR_POLL).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_backoff_grows_from_150_to_300_ms() {
        let pauses: Vec<u64> = (1..=RELEASE_ATTEMPTS)
            .map(|a| release_backoff(a).as_millis() as u64)
            .collect();
        assert_eq!(
            pauses,
            vec![150, 175, 200, 225, 250, 275, 300, 300, 300, 300]
        );
        // Ten attempts with these pauses fit the release window with room for the claims.
        let total: u64 = pauses.iter().take(RELEASE_ATTEMPTS as usize - 1).sum();
        assert!(Duration::from_millis(total) < RELEASE_WINDOW);
    }

    /// What the scripted claims below answer.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Claim {
        Held,
        Broken,
    }

    impl std::fmt::Display for Claim {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(f, "{self:?}")
        }
    }

    fn stopped(action: &str) -> release::Release {
        release::Release {
            report: crate::model::ReleaseReport {
                actions: vec![action.to_string()],
                released: true,
            },
            other_holder: None,
        }
    }

    fn found_nothing() -> release::Release {
        release::Release {
            report: crate::model::ReleaseReport {
                actions: vec!["ptpcamerad wasn't running.".into()],
                released: false,
            },
            other_holder: None,
        }
    }

    /// Run `claim_releasing` with scripted releases and claims; returns the result and how
    /// many of each ran.
    async fn scripted_claim(
        releases: Vec<release::Release>,
        claims: Vec<Result<u8, Claim>>,
        restarts: bool,
    ) -> (Result<u8, Unclaimed<Claim>>, usize, usize) {
        let releases = Mutex::new(std::collections::VecDeque::from(releases));
        let claims = Mutex::new(std::collections::VecDeque::from(claims));
        let (released, claimed) = (Mutex::new(0usize), Mutex::new(0usize));
        let result = claim_releasing(
            || {
                *released.lock().unwrap() += 1;
                let next = releases
                    .lock()
                    .unwrap()
                    .pop_front()
                    .unwrap_or_else(found_nothing);
                async move { next }
            },
            || {
                *claimed.lock().unwrap() += 1;
                let next = claims
                    .lock()
                    .unwrap()
                    .pop_front()
                    .unwrap_or(Err(Claim::Held));
                async move { next }
            },
            |err: &Claim| *err == Claim::Held,
            restarts,
        )
        .await;
        let counts = (*released.lock().unwrap(), *claimed.lock().unwrap());
        (result, counts.0, counts.1)
    }

    #[tokio::test(start_paused = true)]
    async fn a_release_that_found_nothing_is_not_repeated() {
        let (result, releases, claims) = scripted_claim(vec![found_nothing()], vec![], true).await;
        assert_eq!((releases, claims), (1, 1));
        match result {
            Err(Unclaimed::Held {
                technical, actions, ..
            }) => {
                assert_eq!(technical, "Held");
                assert_eq!(actions, ["ptpcamerad wasn't running."]);
            }
            other => panic!("{other:?}"),
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_holder_that_restarts_is_released_before_each_claim() {
        // launchd relaunches the service before the first two claims; the gap after the
        // second stop finds nothing running, and the next claim still gets its release.
        let (result, releases, claims) = scripted_claim(
            vec![stopped("Stopped ptpcamerad (pid 523)."), found_nothing()],
            vec![Err(Claim::Held), Err(Claim::Held), Ok(7)],
            true,
        )
        .await;
        assert_eq!(result.unwrap(), 7);
        assert_eq!((releases, claims), (3, 3));
    }

    #[tokio::test(start_paused = true)]
    async fn a_holder_that_stays_stopped_is_released_once() {
        let (result, releases, claims) = scripted_claim(
            vec![stopped(
                "Unmounted Test Camera (gphoto2://%5Busb%3A001%2C007%5D/).",
            )],
            vec![Err(Claim::Held), Err(Claim::Held), Ok(7)],
            false,
        )
        .await;
        assert_eq!(result.unwrap(), 7);
        assert_eq!((releases, claims), (1, 3));
    }

    #[tokio::test(start_paused = true)]
    async fn another_app_holding_the_camera_ends_the_attempts() {
        let editor = release::Release {
            report: crate::model::ReleaseReport {
                actions: vec!["Held by Photo Editor (pid 812), which OpenPTP doesn't stop.".into()],
                released: false,
            },
            other_holder: Some("Photo Editor (pid 812)".into()),
        };
        let (result, releases, claims) = scripted_claim(
            vec![stopped("Stopped ptpcamerad (pid 523)."), editor],
            vec![],
            true,
        )
        .await;
        assert_eq!((releases, claims), (2, 2));
        match result {
            Err(Unclaimed::Held { other_holder, .. }) => {
                assert_eq!(other_holder.as_deref(), Some("Photo Editor (pid 812)"));
            }
            other => panic!("{other:?}"),
        }
    }

    #[tokio::test(start_paused = true)]
    async fn other_claim_failures_end_at_once() {
        let (result, _, claims) = scripted_claim(
            vec![stopped("Stopped ptpcamerad (pid 523).")],
            vec![Err(Claim::Broken)],
            true,
        )
        .await;
        assert!(matches!(result, Err(Unclaimed::Failed(Claim::Broken))));
        assert_eq!(claims, 1);
    }

    #[tokio::test(start_paused = true)]
    async fn attempts_stop_within_the_release_window() {
        let releases = (0..20).map(|_| stopped("Stopped ptpcamerad.")).collect();
        let (result, releases, claims) = scripted_claim(releases, vec![], true).await;
        assert!(matches!(result, Err(Unclaimed::Held { .. })));
        assert!(claims <= RELEASE_ATTEMPTS as usize && releases == claims);
    }

    #[test]
    fn stuck_sessions_are_timeouts_io_faults_and_garbled_replies() {
        assert!(is_stuck(&PtpError::Timeout));
        assert!(is_stuck(&PtpError::Io(std::io::Error::other("stall"))));
        assert!(is_stuck(&PtpError::invalid_data(
            "expected Response container type (3), got 2"
        )));
        assert!(!is_stuck(&PtpError::Disconnected));
        assert!(!is_stuck(&PtpError::Protocol {
            code: ResponseCode::SessionAlreadyOpen,
            operation: OperationCode::OpenSession,
        }));
    }

    #[test]
    fn exclusive_access_details() {
        let detail = exclusive_access_detail(
            Some("ptpcamerad (pid 523)"),
            &[
                "Stopped ptpcamerad (pid 523).".to_string(),
                "Stopped ptpcamerad (pid 530).".to_string(),
            ],
            "USB error: could not be opened for exclusive access",
        );
        assert_eq!(
            detail,
            "Held by ptpcamerad (pid 523). Tried: Stopped ptpcamerad (pid 523). \
             Stopped ptpcamerad (pid 530). USB error: could not be opened for exclusive access"
        );
        assert_eq!(exclusive_access_detail(None, &[], ""), "");
    }

    #[test]
    fn non_usb_ids_are_rejected_before_any_io() {
        let mut summary = discovery::demo_summary();
        assert_eq!(
            location_of(&summary).unwrap_err().kind,
            ErrorKind::InvalidInput
        );
        summary.id = "usb-1f".into();
        assert_eq!(location_of(&summary).unwrap(), 0x1f);
    }

    #[tokio::test]
    async fn opening_a_non_usb_camera_fails_cleanly() {
        let err = PtpCamera::open(discovery::demo_summary(), &OpenOptions::default())
            .await
            .err()
            .unwrap();
        assert_eq!(err.kind, ErrorKind::InvalidInput);
    }

    #[tokio::test(start_paused = true)]
    async fn busy_answers_are_retried_a_few_times() {
        let mut calls = 0;
        let result: Result<(), PtpError> = retry_busy(|| {
            calls += 1;
            async {
                Err(PtpError::Protocol {
                    code: ResponseCode::DeviceBusy,
                    operation: OperationCode::DeleteObject,
                })
            }
        })
        .await;
        assert!(matches!(
            result,
            Err(PtpError::Protocol {
                code: ResponseCode::DeviceBusy,
                ..
            })
        ));
        assert_eq!(calls, BUSY_ATTEMPTS);

        let mut calls = 0;
        let result = retry_busy(|| {
            calls += 1;
            let busy = calls == 1;
            async move {
                if busy {
                    Err(PtpError::Protocol {
                        code: ResponseCode::DeviceBusy,
                        operation: OperationCode::GetThumb,
                    })
                } else {
                    Ok(7)
                }
            }
        })
        .await;
        assert_eq!(result.unwrap(), 7);
        assert_eq!(calls, 2);

        let mut calls = 0;
        let result: Result<(), PtpError> = retry_busy(|| {
            calls += 1;
            async { Err(PtpError::Timeout) }
        })
        .await;
        assert!(matches!(result, Err(PtpError::Timeout)));
        assert_eq!(calls, 1);
    }

    /// `PtpCamera` against the scripted camera in `fake.rs`, quirks included, through a real
    /// `PtpSession`.
    mod end_to_end {
        use std::sync::{Arc, Mutex};

        use mtp_rs::transport::Transport;

        use super::super::fake::{self, FakeTransport, State};
        use super::*;
        use crate::camera::ListSink;
        use crate::model::{CatalogProgress, FileFormat, StorageKind};

        const GET_OBJECT_HANDLES: u16 = 0x1007;
        const GET_OBJECT_INFO: u16 = 0x1008;
        const GET_OBJECT: u16 = 0x1009;
        const DELETE_OBJECT: u16 = 0x100B;
        const GET_PARTIAL_OBJECT: u16 = 0x101B;
        const GET_OBJECT_PROP_LIST: u16 = 0x9805;

        async fn connect(state: State) -> (PtpCamera, Arc<Mutex<State>>) {
            let shared = Arc::new(Mutex::new(state));
            (reconnect(&shared).await, shared)
        }

        /// A new session with the scripted camera, as after unplugging it and plugging it in.
        async fn reconnect(shared: &Arc<Mutex<State>>) -> PtpCamera {
            let transport: Arc<dyn Transport> = Arc::new(FakeTransport(Arc::clone(shared)));
            let session = PtpSession::open(transport, 1).await.unwrap();
            let device_info = session.get_device_info().await.unwrap();
            let summary = CameraSummary {
                id: "usb-1a2b".into(),
                manufacturer: None,
                model: "Test Camera".into(),
                serial: None,
                vendor_id: 0x1234,
                product_id: 0x5678,
                usb_speed: Some("USB 2.0 (480 Mbit/s)".into()),
                slow_link: false,
                is_demo: false,
            };
            PtpCamera::assemble(summary, session, device_info)
        }

        fn log(state: &Arc<Mutex<State>>) -> Vec<u16> {
            state.lock().unwrap().log.clone()
        }

        fn sent(state: &Arc<Mutex<State>>, operation: u16) -> usize {
            log(state).iter().filter(|op| **op == operation).count()
        }

        /// A catalogue entry for an object in DCIM/100MEDIA, as a walk of the scripted camera
        /// makes it.
        fn entry(handle: u32, name: &str, size: u64) -> CameraFile {
            CameraFile {
                handle,
                storage_id: fake::INTERNAL,
                parent: fake::MEDIA_100,
                folder: "DCIM/100MEDIA".into(),
                filename: name.into(),
                format: FileFormat::from_filename(name),
                size,
                captured_at: Some("2026-11-04T10:15:30".into()),
                modified_at: Some("2026-11-04T10:15:31".into()),
                width: Some(7_008),
                height: Some(4_672),
                protected: false,
                has_thumbnail: false,
            }
        }

        /// The catalogue entry of `handle` on internal memory, from a walk.
        async fn listed(camera: &PtpCamera, handle: u32) -> CameraFile {
            camera
                .list_files(fake::INTERNAL, &no_progress)
                .await
                .unwrap()
                .into_iter()
                .find(|f| f.handle == handle)
                .unwrap()
        }

        /// What a listing told its sink.
        #[derive(Default)]
        struct Heard {
            progress: Mutex<Vec<CatalogProgress>>,
            files: Mutex<Vec<(Vec<CameraFile>, bool)>>,
        }

        impl Heard {
            fn files(&self) -> Vec<CameraFile> {
                self.files
                    .lock()
                    .unwrap()
                    .iter()
                    .flat_map(|(files, _)| files.clone())
                    .collect()
            }

            fn cached(&self) -> Vec<bool> {
                self.files.lock().unwrap().iter().map(|(_, c)| *c).collect()
            }
        }

        #[async_trait]
        impl ListSink for Heard {
            async fn progress(&self, progress: CatalogProgress) {
                self.progress.lock().unwrap().push(progress);
            }

            async fn files(&self, files: Vec<CameraFile>, from_cache: bool) {
                self.files.lock().unwrap().push((files, from_cache));
            }
        }

        /// List internal memory with the listings saved in `cache`.
        async fn list_saving(
            camera: &PtpCamera,
            cache: &crate::cache::Cache,
            free_bytes: u64,
        ) -> (Vec<CameraFile>, Heard) {
            let heard = Heard::default();
            let request = ListRequest {
                sink: &heard,
                saved: Some(cache),
                reuse: true,
                free_bytes,
            };
            let files = camera.list_storage(fake::INTERNAL, &request).await.unwrap();
            (files, heard)
        }

        fn data(state: &Arc<Mutex<State>>, handle: u32) -> Vec<u8> {
            state.lock().unwrap().objects[&handle].data.clone()
        }

        async fn fetch(
            camera: &PtpCamera,
            handle: u32,
            size_hint: u64,
            cancel: &CancelToken,
        ) -> (CoreResult<u64>, Vec<u8>) {
            let mut received = Vec::new();
            let mut sink = |chunk: &[u8]| -> CoreResult<()> {
                received.extend_from_slice(chunk);
                Ok(())
            };
            let result = camera.download(handle, size_hint, &mut sink, cancel).await;
            (result, received)
        }

        fn no_progress(_: CatalogProgress) {}

        #[tokio::test]
        async fn identity_details_and_storages() {
            let (camera, _) = connect(State::camera()).await;
            let summary = camera.summary();
            assert_eq!(summary.id, "usb-1a2b");
            assert_eq!(summary.serial.as_deref(), Some("00123456"));
            assert_eq!(summary.manufacturer.as_deref(), Some("Camera Maker Ltd."));
            assert_eq!(camera.cache_key(), "1234-5678-00123456");

            let details = camera.details().await.unwrap();
            assert_eq!(details.firmware.as_deref(), Some("1.11"));
            assert_eq!(details.battery_percent, Some(76));
            assert_eq!(details.session, 0);
            let caps = &details.capabilities;
            assert!(caps.can_delete && caps.can_partial_read && caps.can_thumbnail);
            assert!(!caps.can_upload);
            assert_eq!(
                caps.vendor_extension.as_deref(),
                Some("microsoft.com: 1.0;")
            );
            assert!(caps.supported_operations.contains(&"0x101B".to_string()));

            let storages: Vec<(u32, &str, StorageKind, bool, bool)> = details
                .storages
                .iter()
                .map(|s| (s.id, s.label.as_str(), s.kind, s.is_media, s.read_only))
                .collect();
            assert_eq!(
                storages,
                vec![
                    (
                        fake::SD_CARD,
                        "SD card",
                        StorageKind::Removable,
                        true,
                        false
                    ),
                    (
                        fake::INTERNAL,
                        "Internal memory",
                        StorageKind::Internal,
                        true,
                        false
                    ),
                    (
                        fake::LICENCE,
                        "Software License",
                        StorageKind::Internal,
                        false,
                        true
                    ),
                ]
            );
            assert_eq!(details.storages[0].free_bytes, 48_000_000_000);
        }

        #[tokio::test]
        async fn lists_dcim_with_one_flat_listing() {
            let (camera, state) = connect(State::camera()).await;
            let files = camera
                .list_files(fake::INTERNAL, &no_progress)
                .await
                .unwrap();
            // Newest (highest handle) first.
            let names: Vec<(&str, &str)> = files
                .iter()
                .map(|f| (f.folder.as_str(), f.filename.as_str()))
                .collect();
            assert_eq!(
                names,
                vec![
                    ("DCIM/100MEDIA", "IMG_0002.JPG"),
                    ("DCIM/100MEDIA", "IMG_0001.DNG"),
                    ("DCIM/100MEDIA", "IMG_0001.JPG"),
                ]
            );
            let jpg = &files[2];
            assert_eq!(
                (jpg.handle, jpg.parent, jpg.storage_id),
                (fake::JPG, fake::MEDIA_100, fake::INTERNAL)
            );
            assert_eq!(jpg.size, 150_000);
            assert_eq!(jpg.format, FileFormat::Jpeg);
            assert_eq!(jpg.captured_at.as_deref(), Some("2026-11-04T10:15:30"));
            assert_eq!(jpg.modified_at.as_deref(), Some("2026-11-04T10:15:31"));
            assert_eq!((jpg.width, jpg.height), (Some(7_008), Some(4_672)));
            assert!(jpg.has_thumbnail && !jpg.protected);
            assert_eq!(files[1].format, FileFormat::Dng);
            assert!(!files[1].has_thumbnail);
            assert!(files[0].protected);

            // One listing covers everything; each object is read once, the folders as soon
            // as the first file needs its path.
            let listings = log(&state)
                .iter()
                .filter(|op| **op == GET_OBJECT_HANDLES)
                .count();
            assert_eq!(listings, 1, "the flat listing only");
            assert_eq!(
                state.lock().unwrap().info_reads,
                [
                    fake::PROTECTED,
                    fake::MEDIA_100,
                    fake::DCIM,
                    fake::DNG,
                    fake::JPG
                ]
            );

            assert!(camera
                .list_files(fake::SD_CARD, &no_progress)
                .await
                .unwrap()
                .is_empty());
            let licence = camera
                .list_files(fake::LICENCE, &no_progress)
                .await
                .unwrap();
            assert_eq!(licence.len(), 1);
            assert_eq!(licence[0].folder, "");
        }

        #[tokio::test]
        async fn files_stream_to_the_sink_as_they_are_read() {
            let (camera, _) = connect(State::camera()).await;
            let heard = Heard::default();
            let files = camera
                .list_storage(fake::INTERNAL, &ListRequest::new(&heard))
                .await
                .unwrap();
            assert_eq!(heard.files(), files);
            assert!(heard.cached().iter().all(|cached| !cached));
            let progress = heard.progress.lock().unwrap();
            assert_eq!(progress.first().unwrap().total, Some(5), "known up front");
            let last = progress.last().unwrap();
            assert_eq!((last.scanned, last.total), (5, Some(5)));
        }

        /// The listing of each storage is saved, and a reconnect that finds the camera listing
        /// exactly the same objects with the same free space uses it instead of reading every
        /// ObjectInfo again. Anything else reads the camera afresh.
        #[tokio::test]
        async fn a_reconnect_reuses_the_saved_listing_while_nothing_changed() {
            const FREE: u64 = 48_000_000_000;
            let tmp = tempfile::tempdir().unwrap();
            let cache = crate::cache::Cache::new(tmp.path().join("cache")).unwrap();
            let (camera, state) = connect(State::camera()).await;
            let (walked, _) = list_saving(&camera, &cache, FREE).await;
            assert_eq!(walked.len(), 3);
            assert_eq!(state.lock().unwrap().info_reads.len(), 5);

            // Plugged in again: one listing, no ObjectInfo, every file at once.
            let camera = reconnect(&state).await;
            state.lock().unwrap().log.clear();
            state.lock().unwrap().info_reads.clear();
            let (files, heard) = list_saving(&camera, &cache, FREE).await;
            assert_eq!(files, walked);
            assert_eq!(heard.files(), walked);
            assert_eq!(heard.cached(), [true]);
            assert!(state.lock().unwrap().info_reads.is_empty());
            assert_eq!(sent(&state, GET_OBJECT_HANDLES), 1);
            let last = heard.progress.lock().unwrap().last().cloned().unwrap();
            assert_eq!((last.scanned, last.total), (5, Some(5)));
            // The saved folders are known: refusing one costs no USB traffic.
            let asked = log(&state).len();
            let err = camera
                .delete(&entry(fake::MEDIA_100, "100MEDIA", 0))
                .await
                .unwrap_err();
            assert_eq!(err.kind, ErrorKind::InvalidInput);
            assert_eq!(log(&state).len(), asked);

            // Other free space: read afresh.
            let camera = reconnect(&state).await;
            state.lock().unwrap().info_reads.clear();
            let (files, heard) = list_saving(&camera, &cache, FREE - 4_096).await;
            assert_eq!(files, walked);
            assert!(!heard.cached().contains(&true));
            assert_eq!(state.lock().unwrap().info_reads.len(), 5);

            // A new photo with the space the last listing saw: read afresh, and saved.
            state.lock().unwrap().objects.insert(
                0x0200_0004,
                fake::FakeObject::file("IMG_0003.JPG", fake::pattern(2_000, 4)),
            );
            let camera = reconnect(&state).await;
            let (files, heard) = list_saving(&camera, &cache, FREE - 4_096).await;
            assert_eq!(files.len(), 4);
            assert_eq!(files[0].filename, "IMG_0003.JPG", "newest first");
            assert!(heard.cached().iter().all(|cached| !cached));
            let camera = reconnect(&state).await;
            state.lock().unwrap().info_reads.clear();
            let (again, heard) = list_saving(&camera, &cache, FREE - 4_096).await;
            assert_eq!(again, files);
            assert_eq!(heard.cached(), [true]);
            assert!(state.lock().unwrap().info_reads.is_empty());

            // A deleted photo changes the handles.
            state.lock().unwrap().objects.remove(&fake::DNG);
            let camera = reconnect(&state).await;
            let (files, heard) = list_saving(&camera, &cache, FREE - 4_096).await;
            assert_eq!(files.len(), 3);
            assert!(!heard.cached().contains(&true));
        }

        #[tokio::test]
        async fn listings_with_holes_are_not_saved() {
            const FREE: u64 = 48_000_000_000;
            let tmp = tempfile::tempdir().unwrap();
            let cache = crate::cache::Cache::new(tmp.path().join("cache")).unwrap();
            let mut scripted = State::camera();
            scripted.undescribable.push(fake::DNG);
            let (camera, state) = connect(scripted).await;
            assert_eq!(list_saving(&camera, &cache, FREE).await.0.len(), 2);
            // The next connection tries the object it couldn't read again.
            state.lock().unwrap().undescribable.clear();
            let camera = reconnect(&state).await;
            let (files, heard) = list_saving(&camera, &cache, FREE).await;
            assert_eq!(files.len(), 3);
            assert!(!heard.cached().contains(&true));
        }

        /// A camera with GetObjectPropList describes every object in one request per property.
        #[tokio::test]
        async fn getobjectproplist_describes_every_object_at_once() {
            let (camera, state) =
                connect(State::camera().with_operation(GET_OBJECT_PROP_LIST)).await;
            let files = camera
                .list_files(fake::INTERNAL, &no_progress)
                .await
                .unwrap();
            assert!(
                state.lock().unwrap().info_reads.is_empty(),
                "no GetObjectInfo at all"
            );
            assert_eq!(sent(&state, GET_OBJECT_PROP_LIST), 8);
            assert_eq!(sent(&state, GET_OBJECT_HANDLES), 1);

            // The same files as one GetObjectInfo each gives, but for what a property list
            // doesn't carry.
            let (plain, _) = connect(State::camera()).await;
            let expected: Vec<CameraFile> = plain
                .list_files(fake::INTERNAL, &no_progress)
                .await
                .unwrap()
                .into_iter()
                .map(|f| CameraFile {
                    width: None,
                    height: None,
                    has_thumbnail: false,
                    ..f
                })
                .collect();
            assert_eq!(files, expected);
            assert!(files.iter().any(|f| f.protected));
        }

        #[tokio::test]
        async fn without_a_usable_property_list_each_object_is_read() {
            // The camera won't give protection status: every object is read on its own, and
            // the property list isn't asked for again this session.
            let mut scripted = State::camera().with_operation(GET_OBJECT_PROP_LIST);
            scripted.prop_list_refused.push(0xDC03);
            let (camera, state) = connect(scripted).await;
            let files = camera
                .list_files(fake::INTERNAL, &no_progress)
                .await
                .unwrap();
            assert_eq!(files.len(), 3);
            assert!(files.iter().any(|f| f.protected));
            assert_eq!(state.lock().unwrap().info_reads.len(), 5);
            let asked = sent(&state, GET_OBJECT_PROP_LIST);
            assert_eq!(asked, 6, "it stopped at the refused property");
            camera
                .list_files(fake::INTERNAL, &no_progress)
                .await
                .unwrap();
            assert_eq!(sent(&state, GET_OBJECT_PROP_LIST), asked);

            // An object the answers leave a property out for is read on its own.
            let mut scripted = State::camera().with_operation(GET_OBJECT_PROP_LIST);
            scripted.prop_list_left_out.push((fake::JPG, 0xDC07));
            let (camera, state) = connect(scripted).await;
            let files = camera
                .list_files(fake::INTERNAL, &no_progress)
                .await
                .unwrap();
            assert_eq!(files.len(), 3);
            assert_eq!(state.lock().unwrap().info_reads, [fake::JPG]);
        }

        #[tokio::test]
        async fn objects_the_camera_cant_describe_are_left_out() {
            let mut scripted = State::camera();
            scripted.undescribable.push(fake::DNG);
            let (camera, _) = connect(scripted).await;
            let files = camera
                .list_files(fake::INTERNAL, &no_progress)
                .await
                .unwrap();
            assert_eq!(files.len(), 2);
            assert!(files.iter().all(|f| f.handle != fake::DNG));
        }

        #[tokio::test]
        async fn thumbnails_and_ranges() {
            let (camera, state) = connect(State::camera()).await;
            let thumb = camera.camera_thumbnail(fake::JPG).await.unwrap().unwrap();
            assert_eq!(&thumb[..2], &[0xFF, 0xD8]);
            assert_eq!(camera.camera_thumbnail(fake::DNG).await.unwrap(), None);

            let original = data(&state, fake::JPG);
            let range = camera.read_range(fake::JPG, 100, 50).await.unwrap();
            assert_eq!(range, original[100..150]);
            let tail = camera.read_range(fake::JPG, 149_990, 100).await.unwrap();
            assert_eq!(tail, original[149_990..]);

            let before = log(&state).len();
            assert!(camera.read_range(fake::JPG, 0, 0).await.unwrap().is_empty());
            assert_eq!(
                log(&state).len(),
                before,
                "an empty read never reaches the camera"
            );

            let missing = camera.read_range(0x0999_9999, 0, 10).await.unwrap_err();
            assert_eq!(missing.kind, ErrorKind::NotFound);
        }

        #[tokio::test]
        async fn windowed_downloads_match_the_file() {
            let (camera, state) = connect(State::camera()).await;
            let cancel = CancelToken::new();
            let (result, bytes) = fetch(&camera, fake::JPG, 150_000, &cancel).await;
            assert_eq!(result.unwrap(), 150_000);
            assert_eq!(bytes, data(&state, fake::JPG));
            assert!(log(&state).contains(&GET_PARTIAL_OBJECT));
            assert!(!log(&state).contains(&GET_OBJECT));

            // Unknown size: read until a short window.
            let (result, bytes) = fetch(&camera, fake::DNG, 0, &cancel).await;
            assert_eq!(result.unwrap(), 90_000);
            assert_eq!(bytes, data(&state, fake::DNG));

            // A catalogue size the camera can't deliver fails the size check.
            let (result, _) = fetch(&camera, fake::JPG, 200_000, &cancel).await;
            let err = result.unwrap_err();
            assert_eq!(err.kind, ErrorKind::Protocol);
            assert_eq!(
                err.detail.as_deref(),
                Some("received 150000 of 200000 bytes")
            );

            cancel.cancel();
            let (result, bytes) = fetch(&camera, fake::JPG, 150_000, &cancel).await;
            assert!(result.unwrap_err().is_cancelled());
            assert!(bytes.is_empty());
        }

        #[tokio::test]
        async fn whole_object_stream_without_partial_reads() {
            let (camera, state) = connect(State::camera().without_operation(0x101B)).await;
            assert!(
                !camera
                    .details()
                    .await
                    .unwrap()
                    .capabilities
                    .can_partial_read
            );
            let (result, bytes) = fetch(&camera, fake::JPG, 150_000, &CancelToken::new()).await;
            assert_eq!(result.unwrap(), 150_000);
            assert_eq!(bytes, data(&state, fake::JPG));
            assert!(log(&state).contains(&GET_OBJECT));
            assert!(!log(&state).contains(&GET_PARTIAL_OBJECT));

            let err = camera.read_range(fake::JPG, 0, 10).await.unwrap_err();
            assert_eq!(err.kind, ErrorKind::Unsupported);
        }

        #[tokio::test]
        async fn cancelling_a_stream_cancels_on_the_camera_and_keeps_the_session() {
            let (camera, state) = connect(State::camera().without_operation(0x101B)).await;
            let cancel = CancelToken::new();
            let mut chunks = 0;
            let mut sink = |_: &[u8]| -> CoreResult<()> {
                chunks += 1;
                cancel.cancel();
                Ok(())
            };
            let err = camera
                .download(fake::JPG, 150_000, &mut sink, &cancel)
                .await
                .unwrap_err();
            assert!(err.is_cancelled());
            assert_eq!(chunks, 1);
            assert_eq!(state.lock().unwrap().cancels, 1);
            // The session carries on.
            assert_eq!(camera.details().await.unwrap().storages.len(), 3);
        }

        #[tokio::test]
        async fn deletes() {
            let (camera, _) = connect(State::camera()).await;
            let jpg = listed(&camera, fake::JPG).await;
            let protected = listed(&camera, fake::PROTECTED).await;
            camera.delete(&jpg).await.unwrap();
            let files = camera
                .list_files(fake::INTERNAL, &no_progress)
                .await
                .unwrap();
            assert!(files.iter().all(|f| f.handle != fake::JPG));

            let again = camera.delete(&jpg).await.unwrap_err();
            assert_eq!(again.kind, ErrorKind::NotFound);
            assert_eq!(again.message, "The file is no longer on the camera.");

            let protected = camera.delete(&protected).await.unwrap_err();
            assert_eq!(protected.kind, ErrorKind::WriteProtected);
            assert_eq!(protected.message, "This file is protected on the camera.");
        }

        #[tokio::test]
        async fn folders_are_never_deleted() {
            let deletes = |state: &Arc<Mutex<State>>| {
                log(state).iter().filter(|op| **op == DELETE_OBJECT).count()
            };
            let refused = |err: CoreError| {
                assert_eq!(err.kind, ErrorKind::InvalidInput);
                assert_eq!(err.message, "Only files can be deleted, not folders.");
                err.detail.unwrap()
            };

            // Without a catalogue walk, the camera is asked what the handle is.
            let (camera, state) = connect(State::camera()).await;
            let detail = refused(
                camera
                    .delete(&entry(fake::MEDIA_100, "100MEDIA", 0))
                    .await
                    .unwrap_err(),
            );
            assert!(detail.contains("0x01000002"), "{detail}");
            assert_eq!(log(&state).last(), Some(&GET_OBJECT_INFO));
            assert_eq!(deletes(&state), 0);
            assert!(state.lock().unwrap().objects.contains_key(&fake::MEDIA_100));
            // A file it hasn't walked is checked the same way, then deleted.
            camera
                .delete(&entry(fake::DNG, "IMG_0001.DNG", 90_000))
                .await
                .unwrap();
            assert_eq!(deletes(&state), 1);
            // The "every object" and "root" sentinels never reach the camera.
            for sentinel in [0, 0xFFFF_FFFF] {
                refused(
                    camera
                        .delete(&entry(sentinel, "IMG_0001.JPG", 1))
                        .await
                        .unwrap_err(),
                );
            }
            assert_eq!(deletes(&state), 1);

            // After a walk, the folders it found are refused without asking again.
            let (camera, state) = connect(State::camera()).await;
            let jpg = listed(&camera, fake::JPG).await;
            let asked = log(&state).len();
            for (folder, name) in [(fake::DCIM, "DCIM"), (fake::MEDIA_100, "100MEDIA")] {
                refused(camera.delete(&entry(folder, name, 0)).await.unwrap_err());
            }
            assert_eq!(log(&state).len(), asked, "no USB traffic for known folders");
            camera.delete(&jpg).await.unwrap();
            assert_eq!(
                log(&state)[asked..],
                [GET_OBJECT_INFO, DELETE_OBJECT],
                "a walked file is asked about once more, then deleted"
            );
            let state = state.lock().unwrap();
            assert!(state.objects.contains_key(&fake::DCIM));
            assert!(state.objects.contains_key(&fake::MEDIA_100));
        }

        /// Right before DeleteObject the camera is asked about the file again, and a file that
        /// isn't the one the catalogue lists any more stays where it is.
        #[tokio::test]
        async fn a_file_that_changed_since_it_was_listed_is_not_deleted() {
            let deletes = |state: &Arc<Mutex<State>>| {
                log(state).iter().filter(|op| **op == DELETE_OBJECT).count()
            };
            let (camera, state) = connect(State::camera()).await;
            let jpg = listed(&camera, fake::JPG).await;
            let dng = listed(&camera, fake::DNG).await;

            // Another size under the same handle.
            state
                .lock()
                .unwrap()
                .objects
                .get_mut(&fake::JPG)
                .unwrap()
                .data = fake::pattern(150_001, 1);
            let err = camera.delete(&jpg).await.unwrap_err();
            assert_eq!(err.kind, ErrorKind::InvalidInput);
            assert_eq!(err.message, crate::camera::CHANGED_ON_CAMERA);
            let detail = err.detail.unwrap();
            assert!(
                detail.contains("size 150000 listed, 150001 now"),
                "{detail}"
            );

            // Another name.
            state
                .lock()
                .unwrap()
                .objects
                .get_mut(&fake::DNG)
                .unwrap()
                .name = "IMG_0009.DNG".into();
            let err = camera.delete(&dng).await.unwrap_err();
            assert_eq!(err.message, crate::camera::CHANGED_ON_CAMERA);
            assert!(err.detail.unwrap().contains("name"));

            // Protected on the camera since it was listed.
            let (camera, state) = connect(State::camera()).await;
            let jpg = listed(&camera, fake::JPG).await;
            assert!(!jpg.protected);
            state
                .lock()
                .unwrap()
                .objects
                .get_mut(&fake::JPG)
                .unwrap()
                .protected = true;
            let err = camera.delete(&jpg).await.unwrap_err();
            assert_eq!(err.kind, ErrorKind::WriteProtected);
            assert_eq!(err.message, "This file is protected on the camera.");

            assert_eq!(deletes(&state), 0, "DeleteObject was never sent");
            assert!(state.lock().unwrap().objects.contains_key(&fake::JPG));
        }

        #[tokio::test]
        async fn cameras_without_delete_are_never_asked_to() {
            let (camera, state) = connect(State::camera().without_operation(DELETE_OBJECT)).await;
            let err = camera
                .delete(&entry(fake::JPG, "IMG_0001.JPG", 150_000))
                .await
                .unwrap_err();
            assert_eq!(err.kind, ErrorKind::Unsupported);
            assert_eq!(
                err.message,
                "This camera doesn't allow deleting files over USB."
            );
            assert!(!log(&state).contains(&DELETE_OBJECT));
            assert!(!camera.details().await.unwrap().capabilities.can_delete);
        }

        #[tokio::test]
        async fn close_is_idempotent() {
            let (camera, state) = connect(State::camera()).await;
            camera.close().await.unwrap();
            camera.close().await.unwrap();
            let closes = log(&state).iter().filter(|op| **op == 0x1003).count();
            assert_eq!(closes, 1);
            assert_eq!(
                camera.details().await.unwrap_err().kind,
                ErrorKind::NotConnected
            );
            let err = camera.read_range(fake::JPG, 0, 10).await.unwrap_err();
            assert_eq!(err.kind, ErrorKind::NotConnected);
        }

        /// Files whose data phases end on a 64 KiB boundary (65,524 bytes plus the 12-byte
        /// header), next to ones that don't, on a camera that ends such a phase with a
        /// zero-length packet.
        #[tokio::test]
        async fn data_phases_that_end_on_a_64_kib_boundary() {
            const HEAD: u32 = 0x0200_0010;
            const NEAR: u32 = 0x0200_0011;
            const LONG: u32 = 0x0200_0012;
            let mut scripted = State::camera().with_usb_packets(512);
            scripted.objects.insert(
                HEAD,
                fake::FakeObject::file("IMG_0010.JPG", fake::pattern(65_524, 4)),
            );
            scripted.objects.insert(
                NEAR,
                fake::FakeObject::file("IMG_0011.JPG", fake::pattern(65_523, 5)),
            );
            // Its last 8 MiB window is 2,162,676 bytes: 33 x 64 KiB with the header.
            scripted.objects.insert(
                LONG,
                fake::FakeObject::file("MVI_0012.MOV", fake::pattern(10_551_284, 6)),
            );
            scripted.objects.get_mut(&fake::JPG).unwrap().thumb = Some(fake::pattern(65_524, 7));
            let (camera, state) = connect(scripted).await;

            for handle in [HEAD, NEAR] {
                let head = camera.read_range(handle, 0, 128 * 1024).await.unwrap();
                assert_eq!(head, data(&state, handle), "{handle:#x}");
            }
            let cancel = CancelToken::new();
            let (result, bytes) = fetch(&camera, LONG, 10_551_284, &cancel).await;
            assert_eq!(result.unwrap(), 10_551_284);
            assert!(bytes == data(&state, LONG));
            let thumb = camera.camera_thumbnail(fake::JPG).await.unwrap().unwrap();
            assert_eq!(thumb, fake::pattern(65_524, 7));
            // Nothing was left in the pipe.
            assert_eq!(camera.details().await.unwrap().storages.len(), 3);
        }

        #[tokio::test]
        async fn cameras_that_send_the_header_on_its_own() {
            // Every full 8 MiB window is then a payload of exactly 128 x 64 KiB.
            let mut scripted = State::camera().with_usb_packets(512);
            scripted.split_header = true;
            let len = 2 * download::WINDOW as usize + 100;
            scripted.objects.insert(
                0x0200_0020,
                fake::FakeObject::file("MVI_0020.MOV", fake::pattern(len, 8)),
            );
            let (camera, state) = connect(scripted).await;
            let (result, bytes) =
                fetch(&camera, 0x0200_0020, len as u64, &CancelToken::new()).await;
            assert_eq!(result.unwrap(), len as u64);
            assert!(bytes == data(&state, 0x0200_0020));
            assert!(camera.read_range(fake::JPG, 0, 65_536).await.is_ok());
        }

        #[tokio::test]
        async fn a_listing_of_16380_handles() {
            // 4 + 16,380 x 4 bytes of handles: a 65,536-byte data phase.
            let mut scripted = State::camera().with_usb_packets(512);
            let listed = scripted
                .objects
                .values()
                .filter(|o| o.storage == fake::INTERNAL)
                .count() as u32;
            for n in 0..(16_380 - listed) {
                scripted.objects.insert(
                    0x0400_0000 + n,
                    fake::FakeObject::file(&format!("F{n:05}.JPG"), Vec::new()),
                );
            }
            let (camera, _) = connect(scripted).await;
            let session = camera.session().unwrap();
            let source = SessionObjects {
                camera: &camera,
                session: &session,
            };
            let handles = walk::ObjectSource::handles(&source, fake::INTERNAL, 0)
                .await
                .unwrap();
            assert_eq!(handles.len(), 16_380);
            assert!(handles.contains(&fake::JPG));
        }

        /// A thumbnail asked for during a long windowed download is answered after the
        /// window in flight, not after the whole file.
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_thumbnail_gets_its_turn_during_a_long_download() {
            use std::sync::atomic::{AtomicUsize, Ordering};

            const BIG: u32 = 0x0200_0030;
            let len = 2 * download::WINDOW as usize + 1_000;
            let mut scripted = State::camera();
            scripted.read_delay = Some(Duration::from_millis(1));
            scripted.objects.insert(
                BIG,
                fake::FakeObject::file("MVI_0030.MOV", fake::pattern(len, 9)),
            );
            let (camera, _) = connect(scripted).await;
            let camera = Arc::new(camera);
            let windows = Arc::new(AtomicUsize::new(0));
            let download = {
                let (camera, windows) = (Arc::clone(&camera), Arc::clone(&windows));
                tokio::spawn(async move {
                    let mut sink = |_: &[u8]| -> CoreResult<()> {
                        windows.fetch_add(1, Ordering::SeqCst);
                        Ok(())
                    };
                    camera
                        .download(BIG, len as u64, &mut sink, &CancelToken::new())
                        .await
                })
            };
            // Well inside the first window, which takes 128 reads. The request runs on a task
            // of its own, as the app's media requests do.
            tokio::time::sleep(Duration::from_millis(20)).await;
            let asked_after = windows.load(Ordering::SeqCst);
            // Asked before the last window starts, or the test would show nothing; a slow
            // machine may be into the second one already.
            assert!(asked_after < 2, "asked only after {asked_after} windows");
            let thumbnail = {
                let (camera, windows) = (Arc::clone(&camera), Arc::clone(&windows));
                tokio::spawn(async move {
                    let thumb = camera.camera_thumbnail(fake::JPG).await;
                    (thumb, windows.load(Ordering::SeqCst))
                })
            };
            let (thumb, windows_before) = thumbnail.await.unwrap();
            assert!(thumb.unwrap().is_some());
            assert_eq!(download.await.unwrap().unwrap(), len as u64);
            assert_eq!(windows.load(Ordering::SeqCst), 3);
            // Answered once the window in flight was done, not after the whole file.
            assert!(
                windows_before <= asked_after + 1,
                "asked after {asked_after} windows, the thumbnail waited for {windows_before} of 3"
            );
        }

        /// A file of 4 GiB or more on a camera without GetObjectPropValue: ObjectInfo's
        /// 32-bit size says 0xFFFFFFFF, and the download runs to the end of GetObject.
        #[tokio::test]
        async fn objects_without_an_exact_size() {
            const HUGE: u32 = 0x0200_0040;
            let mut scripted = State::camera();
            let mut huge = fake::FakeObject::file("MVI_0040.MOV", fake::pattern(90_000, 10));
            huge.reported_size = Some(u32::MAX);
            scripted.objects.insert(HUGE, huge);
            let (camera, state) = connect(scripted).await;
            let files = camera
                .list_files(fake::INTERNAL, &no_progress)
                .await
                .unwrap();
            let file = files.iter().find(|f| f.handle == HUGE).unwrap().clone();
            assert_eq!(file.exact_size(), None);
            let (result, bytes) = fetch(&camera, HUGE, file.size, &CancelToken::new()).await;
            assert_eq!(result.unwrap(), 90_000);
            assert_eq!(bytes, data(&state, HUGE));
            assert!(
                log(&state).contains(&GET_OBJECT),
                "one GetObject to the end"
            );

            // A Copy keeps what arrived; a read just past it comes back empty, so a Move
            // deletes the camera copy.
            let tmp = tempfile::tempdir().unwrap();
            let media = Arc::new(crate::media::MediaService::new(Arc::new(
                crate::cache::Cache::new(tmp.path().join("cache")).unwrap(),
            )));
            let camera: Arc<dyn Camera> = Arc::new(camera);
            for mode in [
                crate::model::TransferMode::Copy,
                crate::model::TransferMode::Move,
            ] {
                let outcome = crate::transfer::run_transfer(
                    Arc::clone(&camera),
                    Arc::clone(&media),
                    vec![file.clone()],
                    crate::model::TransferRequest {
                        handles: vec![HUGE],
                        mode,
                        destination_dir: tmp.path().join("out").to_string_lossy().into_owned(),
                        layout: crate::model::FolderLayout::Flat,
                        conflict: crate::model::ConflictPolicy::Rename,
                    },
                    "job".into(),
                    CancelToken::new(),
                    Arc::new(|_| {}),
                )
                .await;
                assert!(
                    outcome.failures.is_empty(),
                    "{mode:?}: {:?}",
                    outcome.failures
                );
                assert_eq!(outcome.copied + outcome.moved, 1);
            }
            assert!(!state.lock().unwrap().objects.contains_key(&HUGE));
        }

        #[tokio::test]
        async fn a_cancel_from_the_camera_fails_one_file_and_the_job_goes_on() {
            let mut scripted = State::camera();
            scripted.cancelled_by_camera.push(fake::DNG);
            let (camera, state) = connect(scripted).await;
            let files = camera
                .list_files(fake::INTERNAL, &no_progress)
                .await
                .unwrap();
            let files: Vec<CameraFile> = [fake::DNG, fake::JPG]
                .iter()
                .map(|h| files.iter().find(|f| f.handle == *h).unwrap().clone())
                .collect();
            let tmp = tempfile::tempdir().unwrap();
            let media = Arc::new(crate::media::MediaService::new(Arc::new(
                crate::cache::Cache::new(tmp.path().join("cache")).unwrap(),
            )));
            let outcome = crate::transfer::run_transfer(
                Arc::new(camera),
                media,
                files,
                crate::model::TransferRequest {
                    handles: vec![fake::DNG, fake::JPG],
                    mode: crate::model::TransferMode::Copy,
                    destination_dir: tmp.path().join("out").to_string_lossy().into_owned(),
                    layout: crate::model::FolderLayout::Flat,
                    conflict: crate::model::ConflictPolicy::SkipIdentical,
                },
                "job".into(),
                CancelToken::new(),
                Arc::new(|_| {}),
            )
            .await;
            assert!(!outcome.cancelled, "the user didn't cancel anything");
            assert_eq!((outcome.failed, outcome.copied), (1, 1));
            assert_eq!(outcome.failures[0].handle, fake::DNG);
            assert_eq!(
                outcome.failures[0].message,
                "The camera cancelled the transfer."
            );
            assert_eq!(
                std::fs::read(tmp.path().join("out").join("IMG_0001.JPG")).unwrap(),
                data(&state, fake::JPG)
            );
        }

        #[tokio::test]
        async fn an_unplugged_camera_fails_fast() {
            let (camera, state) = connect(State::camera()).await;
            state.lock().unwrap().unplugged = true;
            let err = camera
                .list_files(fake::INTERNAL, &no_progress)
                .await
                .unwrap_err();
            assert!(err.is_disconnect());
            assert_eq!(err.message, "The camera was disconnected.");

            state.lock().unwrap().unplugged = false;
            let sent = log(&state).len();
            let err = camera.read_range(fake::JPG, 0, 10).await.unwrap_err();
            assert!(err.is_disconnect());
            assert_eq!(
                log(&state).len(),
                sent,
                "no USB traffic after the disconnect"
            );
            camera.close().await.unwrap();
            assert_eq!(
                camera.details().await.unwrap_err().kind,
                ErrorKind::NotConnected
            );
        }
    }
}
