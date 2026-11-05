//! A camera backed by a folder on disk. Used for demo mode, UI development and tests.
//!
//! Layout: every sub-directory of `root` is a storage, in sorted order, e.g.
//! `root/Internal memory/DCIM/100MEDIA/IMG_0001.JPG` and `root/SD card/DCIM/101MEDIA/...`.
//! A storage directory whose name contains "SD" is `Removable`, otherwise `Internal`.
//! Handles are assigned at open time (folders and files, stable for the session) and stay
//! valid until deleted. Deleting removes the real file from disk.
//!
//! Details that tests can rely on:
//! - Storage ids are PTP-like: 0x00010001 for the first storage, 0x00020001 for the second, ...
//! - Handles start at 1 and follow a depth-first, name-sorted walk, so the same tree always
//!   gets the same handles. Dot files and dot folders are ignored, and so are plain files
//!   directly in `root` (they belong to no storage).
//! - File size, dates and protection are read from disk on every call: a read-only file is
//!   `protected`, and the modification time is both `captured_at` and `modified_at`
//!   (`YYYY-MM-DDTHH:MM:SS`, local time).
//! - Like a real camera the mock answers one request at a time. Each request costs
//!   `MockOptions::latency`, and moving data costs another `latency` per 4 MiB. Downloads
//!   run as 1 MiB transactions, so other requests (thumbnails, previews) get in between
//!   chunks, and cancellation is checked before each chunk.
//! - A listing reports files newest (highest handle) first, each as it is read, and uses the
//!   listing saved on an earlier connection when the handles and free space are the same,
//!   as `PtpCamera` does.
//! - A delete looks at the file on disk first and leaves it alone when its name, size or
//!   modification time no longer match the catalogue entry.

mod index;

use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime};

use async_trait::async_trait;
use tokio::io::{AsyncReadExt, AsyncSeekExt};

use crate::cache::{Fingerprint, SavedListing};
use crate::camera::{changed_on_camera, changed_since_listed, Camera, ChunkSink, ListRequest};
use crate::cancel::CancelToken;
use crate::error::{CoreError, CoreResult, ErrorKind};
use crate::model::{
    CameraDetails, CameraFile, CameraSummary, Capabilities, CatalogProgress, FileFormat,
    StorageKind, StorageSummary, DEMO_CAMERA_ID,
};

use self::index::{Index, Object, Storage};

/// Bytes per download transaction.
const CHUNK_SIZE: usize = 1024 * 1024;
/// Moving this many bytes costs one more `MockOptions::latency`.
const LATENCY_BYTES: u64 = 4 * 1024 * 1024;
/// How much of a file `camera_thumbnail` reads to find the embedded thumbnail.
const THUMBNAIL_HEAD: u64 = 128 * 1024;
/// Per-request delay of the demo camera: enough to see loading states, not enough to annoy.
const DEMO_LATENCY: Duration = Duration::from_millis(20);
/// Reported size of storages that look like built-in memory.
const INTERNAL_CAPACITY: u64 = 53_000_000_000;
/// Reported size of storages that look like a memory card.
const REMOVABLE_CAPACITY: u64 = 64_000_000_000;
/// Reported as DeviceInfo.DeviceVersion.
const FIRMWARE_VERSION: &str = "1.00";

/// PTP operation codes the mock advertises in `Capabilities::supported_operations`.
mod op {
    pub const GET_DEVICE_INFO: u16 = 0x1001;
    pub const OPEN_SESSION: u16 = 0x1002;
    pub const CLOSE_SESSION: u16 = 0x1003;
    pub const GET_STORAGE_IDS: u16 = 0x1004;
    pub const GET_STORAGE_INFO: u16 = 0x1005;
    pub const GET_NUM_OBJECTS: u16 = 0x1006;
    pub const GET_OBJECT_HANDLES: u16 = 0x1007;
    pub const GET_OBJECT_INFO: u16 = 0x1008;
    pub const GET_OBJECT: u16 = 0x1009;
    pub const GET_THUMB: u16 = 0x100A;
    pub const DELETE_OBJECT: u16 = 0x100B;
    pub const GET_DEVICE_PROP_DESC: u16 = 0x1014;
    pub const GET_DEVICE_PROP_VALUE: u16 = 0x1015;
    pub const GET_PARTIAL_OBJECT: u16 = 0x101B;
}

/// Connection states, kept in an atomic so every call can check it without locking.
const OPEN: u8 = 0;
const DISCONNECTED: u8 = 1;
const CLOSED: u8 = 2;

#[derive(Debug, Clone)]
pub struct MockOptions {
    /// Shown as the model name.
    pub model: String,
    pub serial: String,
    /// Artificial delay per operation, to make UI states visible (0 in tests).
    pub latency: Duration,
    /// False simulates a camera that can't delete over USB because DeviceInfo doesn't list
    /// DeleteObject (as on the Ricoh GR III in MTP mode).
    pub can_delete: bool,
    /// Whether `camera_thumbnail` returns embedded EXIF thumbnails like a real camera.
    pub can_thumbnail: bool,
    pub can_partial_read: bool,
    pub battery_percent: Option<u8>,
}

impl Default for MockOptions {
    fn default() -> Self {
        Self {
            model: "OpenPTP Demo Camera".into(),
            serial: "DEMO0001".into(),
            latency: Duration::ZERO,
            can_delete: true,
            can_thumbnail: true,
            can_partial_read: true,
            battery_percent: Some(76),
        }
    }
}

impl MockOptions {
    /// The options of the built-in demo camera: defaults plus a small latency per request.
    pub fn demo() -> MockOptions {
        MockOptions {
            latency: DEMO_LATENCY,
            ..MockOptions::default()
        }
    }

    /// The summary a camera with these options reports. `discovery::demo_summary` returns
    /// `MockOptions::demo().summary()`, so the listed demo camera matches the connected one.
    pub fn summary(&self) -> CameraSummary {
        CameraSummary {
            id: DEMO_CAMERA_ID.into(),
            manufacturer: None,
            model: self.model.clone(),
            serial: (!self.serial.is_empty()).then(|| self.serial.clone()),
            vendor_id: 0,
            product_id: 0,
            usb_speed: None,
            slow_link: false,
            is_demo: true,
        }
    }
}

pub struct MockCamera {
    root: PathBuf,
    opts: MockOptions,
    storages: Vec<Storage>,
    index: Mutex<Index>,
    state: AtomicU8,
    /// Held for the length of each simulated transaction, so requests are answered one at a
    /// time like PTP.
    bus: tokio::sync::Mutex<()>,
}

impl fmt::Debug for MockCamera {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MockCamera")
            .field("root", &self.root)
            .field("opts", &self.opts)
            .field("storages", &self.storages)
            .field("state", &self.state.load(Ordering::SeqCst))
            .finish_non_exhaustive()
    }
}

impl MockCamera {
    /// Scan `root` and assign handles. `root` must exist.
    pub fn open(root: &Path, opts: MockOptions) -> CoreResult<MockCamera> {
        let (storages, index) = index::scan(root)?;
        tracing::debug!(
            root = %root.display(),
            storages = storages.len(),
            objects = index.objects().count(),
            "opened mock camera"
        );
        Ok(MockCamera {
            root: root.to_path_buf(),
            opts,
            storages,
            index: Mutex::new(index),
            state: AtomicU8::new(OPEN),
            bus: tokio::sync::Mutex::new(()),
        })
    }

    /// The demo camera: fills `dir` with generated photos via `crate::demo::ensure_demo_assets`
    /// when it is empty, then opens it with a small latency so the UI feels like a camera.
    ///
    /// Blocking: the first call generates the demo photos (a second or two), so async callers
    /// should run it on a blocking thread.
    pub fn open_demo(dir: &Path) -> CoreResult<MockCamera> {
        fs::create_dir_all(dir).map_err(|err| {
            CoreError::new(
                ErrorKind::Io,
                "Couldn't create the folder for the demo camera.",
            )
            .with_detail(format!("{}: {err}", dir.display()))
        })?;
        crate::demo::ensure_demo_assets(dir)?;
        MockCamera::open(dir, MockOptions::demo())
    }

    /// Write `files` under `root` and open it: the quickest way to get a camera in a test.
    /// Paths are relative to `root` and start with the storage folder, e.g.
    /// `("SD card/DCIM/100MEDIA/IMG_0001.JPG", bytes)`. Missing folders are created; `root`
    /// itself is created too, so an empty `files` gives a camera without storages.
    pub fn create<P, B>(
        root: &Path,
        files: impl IntoIterator<Item = (P, B)>,
        opts: MockOptions,
    ) -> CoreResult<MockCamera>
    where
        P: AsRef<Path>,
        B: AsRef<[u8]>,
    {
        let write_failed = |path: &Path, err: io::Error| {
            CoreError::new(ErrorKind::Io, "Couldn't write the demo camera's files.")
                .with_detail(format!("{}: {err}", path.display()))
        };
        fs::create_dir_all(root).map_err(|err| write_failed(root, err))?;
        for (relative, contents) in files {
            let relative = relative.as_ref();
            let clean = index::normalise(relative)
                .filter(|p| p.components().count() >= 2)
                .ok_or_else(|| {
                    CoreError::invalid_input(
                        "Mock camera files need a path inside a storage folder.",
                    )
                    .with_detail(format!("{:?} is not \"<storage>/<path>\"", relative))
                })?;
            let path = root.join(clean);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).map_err(|err| write_failed(parent, err))?;
            }
            fs::write(&path, contents.as_ref()).map_err(|err| write_failed(&path, err))?;
        }
        MockCamera::open(root, opts)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn options(&self) -> &MockOptions {
        &self.opts
    }

    /// Handle of a file or folder by its path below `root`, e.g.
    /// `"Internal memory/DCIM/100MEDIA/IMG_0001.JPG"`. `None` when unknown or deleted.
    pub fn handle_of(&self, relative: impl AsRef<Path>) -> Option<u32> {
        self.lock_index().handle_of(relative.as_ref())
    }

    /// Where the object with `handle` lives on disk.
    pub fn path_of(&self, handle: u32) -> Option<PathBuf> {
        self.lock_index().get(handle).map(|o| o.path.clone())
    }

    /// The catalogue entry for one file, read from disk now (no latency, works when closed).
    /// `None` for folders and unknown handles.
    pub fn file(&self, handle: u32) -> Option<CameraFile> {
        let object = self
            .lock_index()
            .get(handle)
            .filter(|o| !o.is_folder)
            .cloned()?;
        let meta = stat(&object.path).ok()?;
        Some(camera_file(&object, &meta, &self.opts))
    }

    /// Every file on every storage, in handle order (no latency, works when closed).
    pub fn files(&self) -> Vec<CameraFile> {
        let objects: Vec<Object> = self
            .lock_index()
            .objects()
            .filter(|o| !o.is_folder)
            .cloned()
            .collect();
        objects
            .iter()
            .filter_map(|o| {
                stat(&o.path)
                    .ok()
                    .map(|meta| camera_file(o, &meta, &self.opts))
            })
            .collect()
    }

    /// Set or clear the camera's "protect" flag of a file (read-only on disk).
    pub fn set_protected(&self, handle: u32, protected: bool) -> CoreResult<()> {
        let object = self.file_object(handle)?;
        set_read_only(&object.path, protected).map_err(|err| {
            CoreError::new(ErrorKind::Io, "Couldn't change the file's protection.")
                .with_detail(format!("{}: {err}", object.path.display()))
        })
    }

    /// From now on every call fails with `ErrorKind::Disconnected`, as if the cable was
    /// pulled. Transfers notice it before their next chunk. `close` still succeeds.
    pub fn simulate_disconnect(&self) {
        let _ = self
            .state
            .compare_exchange(OPEN, DISCONNECTED, Ordering::SeqCst, Ordering::SeqCst);
    }

    fn lock_index(&self) -> MutexGuard<'_, Index> {
        self.index.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn ensure_connected(&self) -> CoreResult<()> {
        match self.state.load(Ordering::SeqCst) {
            OPEN => Ok(()),
            DISCONNECTED => Err(CoreError::new(
                ErrorKind::Disconnected,
                "The camera was disconnected.",
            )
            .with_detail("The mock camera simulated a disconnect")),
            _ => Err(CoreError::not_connected()),
        }
    }

    /// Start a transaction: wait until the camera is free, then spend `delay` on it.
    async fn transaction(&self, delay: Duration) -> CoreResult<tokio::sync::MutexGuard<'_, ()>> {
        self.ensure_connected()?;
        let bus = self.bus.lock().await;
        self.pause(delay).await?;
        Ok(bus)
    }

    /// Simulated time on the wire. Fails if the camera went away meanwhile.
    async fn pause(&self, delay: Duration) -> CoreResult<()> {
        if !delay.is_zero() {
            tokio::time::sleep(delay).await;
        }
        self.ensure_connected()
    }

    fn object(&self, handle: u32) -> CoreResult<Object> {
        self.lock_index()
            .get(handle)
            .cloned()
            .ok_or_else(|| unknown_handle(handle))
    }

    fn file_object(&self, handle: u32) -> CoreResult<Object> {
        let object = self.object(handle)?;
        if object.is_folder {
            return Err(
                CoreError::invalid_input("This is a folder, not a file.").with_detail(format!(
                    "Object 0x{handle:08X} ({}) is a folder",
                    object.relative.display()
                )),
            );
        }
        Ok(object)
    }

    fn capabilities(&self) -> Capabilities {
        let opts = &self.opts;
        let mut codes = vec![
            op::GET_DEVICE_INFO,
            op::OPEN_SESSION,
            op::CLOSE_SESSION,
            op::GET_STORAGE_IDS,
            op::GET_STORAGE_INFO,
            op::GET_NUM_OBJECTS,
            op::GET_OBJECT_HANDLES,
            op::GET_OBJECT_INFO,
            op::GET_OBJECT,
        ];
        if opts.can_thumbnail {
            codes.push(op::GET_THUMB);
        }
        if opts.can_delete {
            codes.push(op::DELETE_OBJECT);
        }
        if opts.battery_percent.is_some() {
            codes.extend([op::GET_DEVICE_PROP_DESC, op::GET_DEVICE_PROP_VALUE]);
        }
        if opts.can_partial_read {
            codes.push(op::GET_PARTIAL_OBJECT);
        }
        codes.sort_unstable();
        Capabilities {
            can_delete: opts.can_delete,
            can_partial_read: opts.can_partial_read,
            can_thumbnail: opts.can_thumbnail,
            can_upload: false,
            supported_operations: codes.iter().map(|code| format!("0x{code:04X}")).collect(),
            vendor_extension: None,
        }
    }
}

#[async_trait]
impl Camera for MockCamera {
    fn summary(&self) -> CameraSummary {
        self.opts.summary()
    }

    fn cache_key(&self) -> String {
        let serial: String = self
            .opts
            .serial
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        if serial.is_empty() {
            DEMO_CAMERA_ID.to_owned()
        } else {
            format!("{DEMO_CAMERA_ID}-{serial}")
        }
    }

    async fn details(&self) -> CoreResult<CameraDetails> {
        let _bus = self.transaction(self.opts.latency).await?;
        let files: Vec<(u32, PathBuf)> = self
            .lock_index()
            .objects()
            .filter(|o| !o.is_folder)
            .map(|o| (o.storage_id, o.path.clone()))
            .collect();
        let dirs: Vec<(u32, PathBuf)> = self
            .storages
            .iter()
            .map(|s| (s.id, s.dir.clone()))
            .collect();
        let usage = blocking(move || {
            dirs.iter()
                .map(|(id, dir)| {
                    let used = files
                        .iter()
                        .filter(|(storage, _)| storage == id)
                        .filter_map(|(_, path)| fs::metadata(path).ok())
                        .fold(0u64, |sum, meta| sum.saturating_add(meta.len()));
                    let read_only = fs::metadata(dir).is_ok_and(|m| m.permissions().readonly());
                    (used, read_only)
                })
                .collect::<Vec<_>>()
        })
        .await?;
        let storages = self
            .storages
            .iter()
            .zip(usage)
            .map(|(storage, (used, read_only))| {
                let capacity = match storage.kind {
                    StorageKind::Removable => REMOVABLE_CAPACITY,
                    StorageKind::Internal | StorageKind::Other => INTERNAL_CAPACITY,
                };
                StorageSummary {
                    id: storage.id,
                    label: storage.label.clone(),
                    kind: storage.kind,
                    capacity_bytes: capacity,
                    free_bytes: capacity.saturating_sub(used),
                    read_only,
                    is_media: true,
                }
            })
            .collect();
        Ok(CameraDetails {
            summary: self.summary(),
            firmware: Some(FIRMWARE_VERSION.into()),
            battery_percent: self.opts.battery_percent,
            capabilities: self.capabilities(),
            storages,
            session: 0,
        })
    }

    async fn list_storage(
        &self,
        storage_id: u32,
        request: &ListRequest<'_>,
    ) -> CoreResult<Vec<CameraFile>> {
        // Listing the objects is one transaction, like one flat GetObjectHandles.
        let objects: Vec<Object> = {
            let _bus = self.transaction(self.opts.latency).await?;
            if !self.storages.iter().any(|s| s.id == storage_id) {
                return Err(CoreError::new(
                    ErrorKind::NotFound,
                    "This storage is no longer available on the camera.",
                )
                .with_detail(format!("No storage with id 0x{storage_id:08X}")));
            }
            let mut objects: Vec<Object> = self
                .lock_index()
                .objects()
                .filter(|o| o.storage_id == storage_id)
                .cloned()
                .collect();
            // Newest first, as a camera numbers what it writes.
            objects.sort_by_key(|o| std::cmp::Reverse(o.handle));
            objects
        };
        let handles: Vec<u32> = objects.iter().map(|o| o.handle).collect();
        let fingerprint = Fingerprint::new(&handles, request.free_bytes);
        let key = self.cache_key();
        if let Some(saved) = request.reuse(&key, storage_id, &fingerprint).await {
            return Ok(saved.files);
        }

        let paths: Vec<Option<PathBuf>> = objects
            .iter()
            .map(|o| (!o.is_folder).then(|| o.path.clone()))
            .collect();
        // Describing the files is the camera's work too, but costs no extra latency here.
        let metas: Vec<Option<io::Result<FileMeta>>> = {
            let _bus = self.transaction(Duration::ZERO).await?;
            blocking(move || paths.iter().map(|p| p.as_deref().map(stat)).collect()).await?
        };
        let total = u32::try_from(objects.len()).unwrap_or(u32::MAX);
        let report = |scanned: u32, folders: u32, current: Option<String>| {
            CatalogProgress::scanning(storage_id, scanned, folders, current, Some(total))
        };
        request.sink.progress(report(0, 0, None)).await;

        let mut files = Vec::new();
        let mut folders = Vec::new();
        let mut complete = true;
        let mut scanned = 0u32;
        for (object, meta) in objects.iter().zip(metas) {
            scanned += 1;
            match meta {
                None => {
                    folders.push(object.handle);
                    let current = Some(object.path_in_storage());
                    let folders_scanned = u32::try_from(folders.len()).unwrap_or(u32::MAX);
                    request
                        .sink
                        .progress(report(scanned, folders_scanned, current))
                        .await;
                }
                Some(Ok(meta)) => {
                    let file = camera_file(object, &meta, &self.opts);
                    request.sink.files(vec![file.clone()], false).await;
                    files.push(file);
                }
                Some(Err(err)) => {
                    complete = false;
                    let path = object.path.display();
                    tracing::warn!(%path, %err, "mock camera file vanished; not listed");
                }
            }
        }
        let folders_scanned = u32::try_from(folders.len()).unwrap_or(u32::MAX);
        request
            .sink
            .progress(report(scanned, folders_scanned, None))
            .await;
        if complete {
            let listing = SavedListing {
                fingerprint,
                files: files.clone(),
                folders,
            };
            request.save(&key, storage_id, listing).await;
        }
        Ok(files)
    }

    async fn camera_thumbnail(&self, handle: u32) -> CoreResult<Option<Vec<u8>>> {
        if !self.opts.can_thumbnail {
            // A camera without GetThumb is never asked, so this costs no transaction.
            self.ensure_connected()?;
            self.object(handle)?;
            return Ok(None);
        }
        let _bus = self.transaction(self.opts.latency).await?;
        let object = self.object(handle)?;
        if object.is_folder || !has_embedded_thumbnail(FileFormat::from_filename(&object.name)) {
            return Ok(None);
        }
        let path = object.path.clone();
        let head = blocking(move || read_head(&path, THUMBNAIL_HEAD))
            .await?
            .map_err(|err| read_failed(&object, err))?;
        self.pause(transfer_delay(self.opts.latency, head.len() as u64))
            .await?;
        Ok(crate::imaging::embedded_thumbnail(&head))
    }

    async fn read_range(&self, handle: u32, offset: u64, len: u32) -> CoreResult<Vec<u8>> {
        self.ensure_connected()?;
        if !self.opts.can_partial_read {
            return Err(
                CoreError::unsupported("This camera can't send part of a file.").with_detail(
                    "GetPartialObject (0x101B) is not in the camera's supported operations",
                ),
            );
        }
        let _bus = self.transaction(self.opts.latency).await?;
        let object = self.file_object(handle)?;
        let bytes = read_at(&object.path, offset, len)
            .await
            .map_err(|err| read_failed(&object, err))?;
        self.pause(transfer_delay(self.opts.latency, bytes.len() as u64))
            .await?;
        Ok(bytes)
    }

    async fn download(
        &self,
        handle: u32,
        _size_hint: u64,
        sink: ChunkSink<'_>,
        cancel: &CancelToken,
    ) -> CoreResult<u64> {
        self.ensure_connected()?;
        cancel.check()?;
        let (object, mut file, len) = {
            let _bus = self.transaction(self.opts.latency).await?;
            let object = self.file_object(handle)?;
            let file = tokio::fs::File::open(&object.path)
                .await
                .map_err(|err| read_failed(&object, err))?;
            let len = file
                .metadata()
                .await
                .map_err(|err| read_failed(&object, err))?
                .len();
            (object, file, len)
        };
        let mut buf = vec![0u8; usize::try_from(len).unwrap_or(usize::MAX).min(CHUNK_SIZE)];
        let mut delivered = 0u64;
        while delivered < len {
            cancel.check()?;
            let want = usize::try_from(len - delivered)
                .unwrap_or(usize::MAX)
                .min(CHUNK_SIZE);
            let got = {
                let _bus = self
                    .transaction(transfer_delay(self.opts.latency, want as u64))
                    .await?;
                read_up_to(&mut file, &mut buf[..want])
                    .await
                    .map_err(|err| read_failed(&object, err))?
            };
            if got == 0 {
                // The file shrank on disk since the download started; the caller compares
                // the byte count with the catalogue size.
                break;
            }
            sink(&buf[..got])?;
            delivered += got as u64;
        }
        Ok(delivered)
    }

    async fn delete(&self, file: &CameraFile) -> CoreResult<()> {
        self.ensure_connected()?;
        if !self.opts.can_delete {
            return Err(CoreError::unsupported(
                "This camera doesn't allow deleting files over USB.",
            )
            .with_detail("DeleteObject (0x100B) is not in the camera's supported operations"));
        }
        let handle = file.handle;
        let _bus = self.transaction(self.opts.latency).await?;
        let object = self.object(handle)?;
        if object.is_folder {
            return Err(
                CoreError::invalid_input("Only files can be deleted, not folders.").with_detail(
                    format!(
                        "Object 0x{handle:08X} ({}) is a folder",
                        object.relative.display()
                    ),
                ),
            );
        }
        // What the camera holds under the handle now must still be the catalogue's file.
        let path = object.path.clone();
        let meta = match blocking(move || stat(&path)).await? {
            Ok(meta) => meta,
            Err(err) => {
                if err.kind() == io::ErrorKind::NotFound {
                    self.lock_index().remove(handle);
                }
                return Err(read_failed(&object, err));
            }
        };
        let now = camera_file(&object, &meta, &self.opts);
        if let Some(changes) = changed_since_listed(file, &now) {
            tracing::warn!(file = %file.filename, %changes, "the demo camera's file changed; not deleting it");
            return Err(changed_on_camera(file, &changes));
        }
        let path = object.path.clone();
        match blocking(move || remove_unless_read_only(&path)).await? {
            Ok(()) => {
                self.lock_index().remove(handle);
                Ok(())
            }
            Err(Removal::ReadOnly) => Err(write_protected(&object, "the file is read-only")),
            Err(Removal::Failed(err)) => match err.kind() {
                io::ErrorKind::NotFound => {
                    self.lock_index().remove(handle);
                    Err(gone(&object, &err))
                }
                io::ErrorKind::PermissionDenied => Err(write_protected(&object, &err.to_string())),
                _ => Err(CoreError::new(
                    ErrorKind::Protocol,
                    "The camera couldn't delete this file.",
                )
                .with_detail(format!("{}: {err}", object.path.display()))),
            },
        }
    }

    async fn close(&self) -> CoreResult<()> {
        self.state.store(CLOSED, Ordering::SeqCst);
        // Let a transaction in flight finish, so nothing touches the folder after this.
        drop(self.bus.lock().await);
        Ok(())
    }
}

/// What the mock reads from disk for each file.
struct FileMeta {
    size: u64,
    modified: Option<SystemTime>,
    read_only: bool,
}

fn stat(path: &Path) -> io::Result<FileMeta> {
    let meta = fs::metadata(path)?;
    Ok(FileMeta {
        size: meta.len(),
        modified: meta.modified().ok(),
        read_only: meta.permissions().readonly(),
    })
}

fn camera_file(object: &Object, meta: &FileMeta, opts: &MockOptions) -> CameraFile {
    let format = FileFormat::from_filename(&object.name);
    let date = meta.modified.map(local_timestamp);
    CameraFile {
        handle: object.handle,
        storage_id: object.storage_id,
        parent: object.parent,
        folder: object.folder.clone(),
        filename: object.name.clone(),
        format,
        size: meta.size,
        captured_at: date.clone(),
        modified_at: date,
        width: None,
        height: None,
        protected: meta.read_only,
        has_thumbnail: opts.can_thumbnail && has_embedded_thumbnail(format),
    }
}

/// JPEGs carry an EXIF thumbnail and DNGs a small preview, which is what the camera serves.
fn has_embedded_thumbnail(format: FileFormat) -> bool {
    matches!(format, FileFormat::Jpeg | FileFormat::Dng)
}

/// "YYYY-MM-DDTHH:MM:SS" in the computer's time zone, like a camera clock set to local time.
fn local_timestamp(time: SystemTime) -> String {
    chrono::DateTime::<chrono::Local>::from(time)
        .format("%Y-%m-%dT%H:%M:%S")
        .to_string()
}

/// Delay for moving `bytes`: `latency` per `LATENCY_BYTES`, pro rata.
fn transfer_delay(latency: Duration, bytes: u64) -> Duration {
    let nanos = latency.as_nanos().saturating_mul(u128::from(bytes)) / u128::from(LATENCY_BYTES);
    Duration::from_nanos(u64::try_from(nanos).unwrap_or(u64::MAX))
}

async fn blocking<T, F>(work: F) -> CoreResult<T>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    tokio::task::spawn_blocking(work).await.map_err(|err| {
        CoreError::internal("The demo camera stopped responding.")
            .with_detail(format!("Blocking task failed: {err}"))
    })
}

fn read_head(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    use std::io::Read;
    let mut head = Vec::new();
    fs::File::open(path)?.take(limit).read_to_end(&mut head)?;
    Ok(head)
}

async fn read_at(path: &Path, offset: u64, len: u32) -> io::Result<Vec<u8>> {
    let mut file = tokio::fs::File::open(path).await?;
    let size = file.metadata().await?.len();
    let available = size.saturating_sub(offset).min(u64::from(len));
    let mut bytes = Vec::with_capacity(usize::try_from(available).unwrap_or(0));
    if available > 0 {
        file.seek(io::SeekFrom::Start(offset)).await?;
        file.take(available).read_to_end(&mut bytes).await?;
    }
    Ok(bytes)
}

/// Fill `buf` from `file`; fewer bytes only at end of file.
async fn read_up_to(file: &mut tokio::fs::File, buf: &mut [u8]) -> io::Result<usize> {
    let mut filled = 0;
    while filled < buf.len() {
        match file.read(&mut buf[filled..]).await {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
            Err(err) => return Err(err),
        }
    }
    Ok(filled)
}

enum Removal {
    /// The protect flag is set; nothing was changed.
    ReadOnly,
    Failed(io::Error),
}

fn remove_unless_read_only(path: &Path) -> Result<(), Removal> {
    // Unix happily unlinks read-only files, so the protect flag has to be checked here.
    let meta = fs::metadata(path).map_err(Removal::Failed)?;
    if meta.permissions().readonly() {
        return Err(Removal::ReadOnly);
    }
    fs::remove_file(path).map_err(Removal::Failed)
}

#[cfg(unix)]
fn set_read_only(path: &Path, read_only: bool) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mut perms = fs::metadata(path)?.permissions();
    let mode = perms.mode();
    // Clearing protection only gives the owner write access back.
    perms.set_mode(if read_only {
        mode & !0o222
    } else {
        mode | 0o200
    });
    fs::set_permissions(path, perms)
}

#[cfg(not(unix))]
fn set_read_only(path: &Path, read_only: bool) -> io::Result<()> {
    let mut perms = fs::metadata(path)?.permissions();
    perms.set_readonly(read_only);
    fs::set_permissions(path, perms)
}

fn unknown_handle(handle: u32) -> CoreError {
    CoreError::new(ErrorKind::NotFound, "This file is no longer on the camera.")
        .with_detail(format!("No object with handle 0x{handle:08X}"))
}

fn gone(object: &Object, err: &io::Error) -> CoreError {
    CoreError::new(ErrorKind::NotFound, "This file is no longer on the camera.")
        .with_detail(format!("{}: {err}", object.path.display()))
}

fn read_failed(object: &Object, err: io::Error) -> CoreError {
    if err.kind() == io::ErrorKind::NotFound {
        return gone(object, &err);
    }
    CoreError::new(ErrorKind::Protocol, "The camera couldn't read this file.")
        .with_detail(format!("{}: {err}", object.path.display()))
}

fn write_protected(object: &Object, reason: &str) -> CoreError {
    CoreError::new(
        ErrorKind::WriteProtected,
        "This file is protected on the camera.",
    )
    .with_detail(format!("{}: {reason}", object.relative.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transfer_delay_is_pro_rata() {
        let latency = Duration::from_millis(20);
        assert_eq!(transfer_delay(latency, 0), Duration::ZERO);
        assert_eq!(transfer_delay(latency, LATENCY_BYTES), latency);
        assert_eq!(
            transfer_delay(latency, LATENCY_BYTES / 4),
            Duration::from_millis(5)
        );
        assert_eq!(
            transfer_delay(latency, 3 * LATENCY_BYTES),
            Duration::from_millis(60)
        );
        assert_eq!(transfer_delay(Duration::ZERO, u64::MAX), Duration::ZERO);
        assert!(transfer_delay(Duration::MAX, u64::MAX) > Duration::from_secs(1));
    }

    #[test]
    fn timestamps_use_local_time_without_offset() {
        use chrono::TimeZone;
        let local = chrono::Local
            .with_ymd_and_hms(2026, 11, 2, 18, 31, 45)
            .earliest()
            .unwrap();
        assert_eq!(
            local_timestamp(SystemTime::from(local)),
            "2026-11-02T18:31:45"
        );
    }

    #[test]
    fn only_jpeg_and_dng_have_embedded_thumbnails() {
        assert!(has_embedded_thumbnail(FileFormat::Jpeg));
        assert!(has_embedded_thumbnail(FileFormat::Dng));
        assert!(!has_embedded_thumbnail(FileFormat::Raw));
        assert!(!has_embedded_thumbnail(FileFormat::Video));
        assert!(!has_embedded_thumbnail(FileFormat::Other));
    }

    #[test]
    fn demo_options_add_latency_only() {
        let demo = MockOptions::demo();
        let defaults = MockOptions::default();
        assert_eq!(demo.latency, DEMO_LATENCY);
        assert_eq!(demo.model, defaults.model);
        assert_eq!(demo.serial, defaults.serial);
        assert_eq!(
            (
                demo.can_delete,
                demo.can_thumbnail,
                demo.can_partial_read,
                demo.battery_percent
            ),
            (
                defaults.can_delete,
                defaults.can_thumbnail,
                defaults.can_partial_read,
                defaults.battery_percent
            )
        );
    }
}
