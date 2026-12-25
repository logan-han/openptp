//! Helpers shared by the `media_*`, `transfer_*` and `editing_*` integration tests: a camera
//! wrapper that counts and intercepts calls, small fixtures, a transfer runner that records
//! events, and filesystem checks.
#![allow(dead_code)]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use async_trait::async_trait;
use chrono::{Local, TimeZone};
use openptp_core::cache::Cache;
use openptp_core::camera::mock::{MockCamera, MockOptions};
use openptp_core::camera::{Camera, ChunkSink, ListRequest};
use openptp_core::media::MediaService;
use openptp_core::model::{
    CameraDetails, CameraFile, CameraSummary, ConflictPolicy, FileStatus, FolderLayout,
    TransferEvent, TransferMode, TransferOutcome, TransferRequest,
};
use openptp_core::transfer::{run_transfer, EmitFn};
use openptp_core::{CancelToken, CoreError, CoreResult};

pub const INTERNAL: &str = "Internal memory/DCIM/100MEDIA";
pub const SD: &str = "SD card/DCIM/101MEDIA";

/// Calls that went through a `Probe`.
#[derive(Default, Debug)]
pub struct Calls {
    pub details: AtomicUsize,
    pub reads: AtomicUsize,
    pub read_bytes: AtomicU64,
    pub downloads: AtomicUsize,
    pub thumbnails: AtomicUsize,
    pub deletes: AtomicUsize,
}

impl Calls {
    pub fn reads(&self) -> usize {
        self.reads.load(Ordering::SeqCst)
    }
    pub fn downloads(&self) -> usize {
        self.downloads.load(Ordering::SeqCst)
    }
    pub fn thumbnails(&self) -> usize {
        self.thumbnails.load(Ordering::SeqCst)
    }
    pub fn deletes(&self) -> usize {
        self.deletes.load(Ordering::SeqCst)
    }
}

/// Called with the handle before a delete reaches the camera.
pub type DeleteHook = Arc<dyn Fn(u32) + Send + Sync>;
/// Called with (handle, 0-based chunk number) before each downloaded chunk reaches the sink;
/// an error fails the download as a camera error would.
pub type ChunkHook = Arc<dyn Fn(u32, usize) -> CoreResult<()> + Send + Sync>;

/// A `MockCamera` that counts calls and lets a test step in.
pub struct Probe {
    pub mock: MockCamera,
    pub calls: Calls,
    before_delete: Mutex<Option<DeleteHook>>,
    on_chunk: Mutex<Option<ChunkHook>>,
    read_error: Mutex<Option<CoreError>>,
    /// Downloads end after this many bytes, as if the camera stopped early but said OK.
    cut_downloads: Mutex<Option<u64>>,
    /// Ranged reads answer with at most this many bytes, as some cameras do mid-file.
    short_reads: Mutex<Option<u32>>,
}

impl Probe {
    pub fn new(mock: MockCamera) -> Arc<Probe> {
        Arc::new(Probe {
            mock,
            calls: Calls::default(),
            before_delete: Mutex::new(None),
            on_chunk: Mutex::new(None),
            read_error: Mutex::new(None),
            cut_downloads: Mutex::new(None),
            short_reads: Mutex::new(None),
        })
    }

    /// From now on every ranged read answers with at most `len` bytes.
    pub fn answer_reads_short(&self, len: u32) {
        *self
            .short_reads
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(len);
    }

    /// From now on every download ends, successfully, after `len` bytes.
    pub fn cut_downloads_at(&self, len: u64) {
        *self
            .cut_downloads
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(len);
    }

    /// Every ranged read fails with `err` from now on.
    pub fn fail_reads(&self, err: CoreError) {
        *self
            .read_error
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(err);
    }

    pub fn before_delete(&self, hook: impl Fn(u32) + Send + Sync + 'static) {
        *self
            .before_delete
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(Arc::new(hook));
    }

    pub fn on_chunk(&self, hook: impl Fn(u32, usize) -> CoreResult<()> + Send + Sync + 'static) {
        *self.on_chunk.lock().unwrap_or_else(PoisonError::into_inner) = Some(Arc::new(hook));
    }

    pub fn handle(&self, relative: &str) -> u32 {
        self.mock
            .handle_of(relative)
            .unwrap_or_else(|| panic!("no handle for {relative}"))
    }

    /// The catalogue entry for a file, read from disk now.
    pub fn file(&self, relative: &str) -> CameraFile {
        self.mock
            .file(self.handle(relative))
            .unwrap_or_else(|| panic!("no file {relative}"))
    }

    /// Whether the camera still has the file at `relative`.
    pub fn has(&self, relative: &str) -> bool {
        self.mock.root().join(relative).exists() && self.mock.handle_of(relative).is_some()
    }
}

#[async_trait]
impl Camera for Probe {
    fn summary(&self) -> CameraSummary {
        self.mock.summary()
    }

    fn cache_key(&self) -> String {
        self.mock.cache_key()
    }

    async fn details(&self) -> CoreResult<CameraDetails> {
        self.calls.details.fetch_add(1, Ordering::SeqCst);
        self.mock.details().await
    }

    async fn list_storage(
        &self,
        storage_id: u32,
        request: &ListRequest<'_>,
    ) -> CoreResult<Vec<CameraFile>> {
        self.mock.list_storage(storage_id, request).await
    }

    async fn camera_thumbnail(&self, handle: u32) -> CoreResult<Option<Vec<u8>>> {
        self.calls.thumbnails.fetch_add(1, Ordering::SeqCst);
        self.mock.camera_thumbnail(handle).await
    }

    async fn read_range(&self, handle: u32, offset: u64, len: u32) -> CoreResult<Vec<u8>> {
        self.calls.reads.fetch_add(1, Ordering::SeqCst);
        let injected = self
            .read_error
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(err) = injected {
            return Err(err);
        }
        let short = *self
            .short_reads
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let len = short.map_or(len, |most| len.min(most));
        let bytes = self.mock.read_range(handle, offset, len).await?;
        self.calls
            .read_bytes
            .fetch_add(bytes.len() as u64, Ordering::SeqCst);
        Ok(bytes)
    }

    async fn download(
        &self,
        handle: u32,
        size_hint: u64,
        sink: ChunkSink<'_>,
        cancel: &CancelToken,
    ) -> CoreResult<u64> {
        self.calls.downloads.fetch_add(1, Ordering::SeqCst);
        let hook = self
            .on_chunk
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let cut = *self
            .cut_downloads
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let mut chunk_no = 0usize;
        let mut passed = 0u64;
        let mut wrapped = |chunk: &[u8]| -> CoreResult<()> {
            if let Some(hook) = &hook {
                hook(handle, chunk_no)?;
            }
            chunk_no += 1;
            let keep = match cut {
                Some(cut) => chunk
                    .len()
                    .min(usize::try_from(cut.saturating_sub(passed)).unwrap()),
                None => chunk.len(),
            };
            passed += keep as u64;
            if keep > 0 {
                sink(&chunk[..keep])?;
            }
            Ok(())
        };
        let delivered = self
            .mock
            .download(handle, size_hint, &mut wrapped, cancel)
            .await?;
        Ok(cut.map_or(delivered, |cut| delivered.min(cut)))
    }

    async fn delete(&self, file: &CameraFile) -> CoreResult<()> {
        self.calls.deletes.fetch_add(1, Ordering::SeqCst);
        let hook = self
            .before_delete
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(hook) = hook {
            hook(file.handle);
        }
        self.mock.delete(file).await
    }

    async fn close(&self) -> CoreResult<()> {
        self.mock.close().await
    }
}

/// Deterministic filler bytes.
pub fn bytes(len: usize, seed: u8) -> Vec<u8> {
    (0..len)
        .map(|i| ((i % 251) as u8).wrapping_mul(31).wrapping_add(seed))
        .collect()
}

/// A camera with `files` (paths start with the storage folder) under `root`.
pub fn camera(root: &Path, files: Vec<(String, Vec<u8>)>, opts: MockOptions) -> Arc<Probe> {
    Probe::new(MockCamera::create(root, files, opts).unwrap())
}

/// A camera where every file's capture time (its mtime on disk) is set as given.
pub fn dated_camera(
    root: &Path,
    files: Vec<(String, Vec<u8>, SystemTime)>,
    opts: MockOptions,
) -> Arc<Probe> {
    let times: Vec<(String, SystemTime)> = files
        .iter()
        .map(|(path, _, time)| (path.clone(), *time))
        .collect();
    let cam = camera(
        root,
        files
            .into_iter()
            .map(|(path, data, _)| (path, data))
            .collect(),
        opts,
    );
    for (path, time) in times {
        set_mtime(&root.join(path), time);
    }
    cam
}

pub fn set_mtime(path: &Path, time: SystemTime) {
    filetime::set_file_mtime(path, filetime::FileTime::from_system_time(time)).unwrap();
}

/// A local wall-clock time on the computer.
pub fn local(y: i32, mo: u32, d: u32, h: u32, mi: u32, s: u32) -> SystemTime {
    Local
        .with_ymd_and_hms(y, mo, d, h, mi, s)
        .earliest()
        .unwrap()
        .into()
}

pub fn mtime_of(path: &Path) -> SystemTime {
    fs::metadata(path).unwrap().modified().unwrap()
}

/// Whether two times are within a second (some filesystems store whole seconds).
pub fn about_the_same(a: SystemTime, b: SystemTime) -> bool {
    let gap = a
        .duration_since(b)
        .or_else(|_| b.duration_since(a))
        .unwrap();
    gap <= Duration::from_secs(1)
}

/// A media service in its first camera connection, as the app has one once a camera is
/// connected. Call `begin_connection` again to stand for a reconnect.
pub fn media(cache_dir: &Path) -> Arc<MediaService> {
    let media = Arc::new(MediaService::new(Arc::new(
        Cache::new(cache_dir.to_path_buf()).unwrap(),
    )));
    media.begin_connection();
    media
}

pub fn request(
    files: &[CameraFile],
    mode: TransferMode,
    destination: &Path,
    layout: FolderLayout,
    conflict: ConflictPolicy,
) -> TransferRequest {
    TransferRequest {
        handles: files.iter().map(|f| f.handle).collect(),
        mode,
        destination_dir: destination.to_string_lossy().into_owned(),
        layout,
        conflict,
        ignore_free_space: false,
    }
}

pub struct Run {
    pub outcome: TransferOutcome,
    pub events: Vec<TransferEvent>,
}

impl Run {
    /// (handle, status, path, message) of every `FileDone`, in order.
    pub fn done(&self) -> Vec<(u32, FileStatus, Option<String>, Option<String>)> {
        self.events
            .iter()
            .filter_map(|e| match e {
                TransferEvent::FileDone {
                    handle,
                    status,
                    path,
                    message,
                    ..
                } => Some((*handle, *status, path.clone(), message.clone())),
                _ => None,
            })
            .collect()
    }

    pub fn statuses(&self) -> Vec<FileStatus> {
        self.done().into_iter().map(|d| d.1).collect()
    }

    /// Whether each `FileDone` said the computer has the file, in order.
    pub fn on_computer(&self) -> Vec<bool> {
        self.events
            .iter()
            .filter_map(|e| match e {
                TransferEvent::FileDone { on_computer, .. } => Some(*on_computer),
                _ => None,
            })
            .collect()
    }

    pub fn progress_count(&self) -> usize {
        self.events
            .iter()
            .filter(|e| matches!(e, TransferEvent::Progress { .. }))
            .count()
    }
}

pub async fn transfer(
    cam: Arc<Probe>,
    media: Arc<MediaService>,
    files: Vec<CameraFile>,
    req: TransferRequest,
) -> Run {
    transfer_with(cam, media, files, req, CancelToken::new(), |_| {}).await
}

/// Run a transfer, recording every event and showing each to `watch` as it happens.
pub async fn transfer_with(
    cam: Arc<Probe>,
    media: Arc<MediaService>,
    files: Vec<CameraFile>,
    req: TransferRequest,
    cancel: CancelToken,
    watch: impl Fn(&TransferEvent) + Send + Sync + 'static,
) -> Run {
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = events.clone();
    let emit: EmitFn = Arc::new(move |event: TransferEvent| {
        watch(&event);
        sink.lock().unwrap().push(event);
    });
    let outcome = run_transfer(cam, media, files, req, "job-1".into(), cancel, emit).await;
    let events = events.lock().unwrap().clone();
    Run { outcome, events }
}

/// Every file below `dir`, sorted, as paths relative to it.
pub fn files_under(dir: &Path) -> Vec<String> {
    fn walk(dir: &Path, base: &Path, out: &mut Vec<String>) {
        let Ok(listing) = fs::read_dir(dir) else {
            return;
        };
        for entry in listing {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(&path, base, out);
            } else {
                out.push(
                    path.strip_prefix(base)
                        .unwrap()
                        .to_string_lossy()
                        .into_owned(),
                );
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, dir, &mut out);
    out.sort();
    out
}

pub fn assert_no_temp_files(dir: &Path) {
    let leftovers: Vec<String> = files_under(dir)
        .into_iter()
        .filter(|f| {
            let name = f.rsplit('/').next().unwrap_or(f);
            name.ends_with(".openptp-part") || (name.starts_with('.') && name.ends_with(".tmp"))
        })
        .collect();
    assert!(
        leftovers.is_empty(),
        "temp files left behind: {leftovers:?}"
    );
}

/// True when the current user can create files in `dir` despite its permissions (root).
pub fn permissions_ignored(dir: &Path) -> bool {
    let probe = dir.join(".probe");
    let ignored = fs::write(&probe, b"").is_ok();
    let _ = fs::remove_file(probe);
    ignored
}

#[cfg(unix)]
pub fn set_mode(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

pub fn path_buf(path: &Option<String>) -> PathBuf {
    PathBuf::from(path.as_deref().expect("a path"))
}
