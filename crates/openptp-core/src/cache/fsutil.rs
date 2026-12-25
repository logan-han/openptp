//! Local file helpers shared by the cache, transfers, crops and settings: atomic writes, temp
//! files that clean up after themselves, placing a finished file without overwriting
//! anything, fsync, capture times for mtimes, streaming downloaded chunks to disk without
//! blocking the async threads, checksums, reading a file back from the disk itself, and how
//! much room a disk has left.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::time::{Duration, SystemTime};

use chrono::{DateTime, Local, LocalResult, NaiveDateTime, TimeDelta, TimeZone};
use sha2::{Digest, Sha256};
use tracing::{debug, error, warn};

use crate::cancel::CancelToken;
use crate::error::{CoreError, CoreResult, ErrorKind};
use crate::model::CameraFile;

/// Suffix of the temp file a transfer or crop writes before moving it into place.
pub(crate) const PART_SUFFIX: &str = ".openptp-part";
/// Suffix of the cache's temp files.
pub(crate) const TEMP_SUFFIX: &str = ".tmp";

/// A `.openptp-part` file this old belongs to no running job: a crash or power cut left it.
const STALE_PART_AGE: Duration = Duration::from_secs(24 * 60 * 60);
/// Temp names tried before giving up (each attempt is a fresh, unused name).
const TEMP_ATTEMPTS: u32 = 100;
/// Bytes gathered from small chunks before a batch goes to the writer thread.
const BATCH_BYTES: usize = 1024 * 1024;
/// Batches queued for the writer thread before the download waits for the disk.
const QUEUE_DEPTH: usize = 4;
/// Read size when comparing two files.
const COMPARE_CHUNK: usize = 256 * 1024;
/// Read size when reading a file back; a cancel is noticed between reads.
const READ_BACK_CHUNK: usize = 1024 * 1024;
/// How far a saved file's modification time may be from the capture time OpenPTP set: FAT
/// and exFAT disks store times in steps of two seconds.
const MTIME_TOLERANCE: Duration = Duration::from_secs(2);

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// A temp file that is removed when dropped, unless it was moved into place first.
#[derive(Debug)]
pub(crate) struct TempPath {
    path: PathBuf,
    armed: bool,
}

impl TempPath {
    fn new(path: PathBuf) -> TempPath {
        TempPath { path, armed: true }
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    /// The file was renamed or linked into place: there is nothing left to clean up, and the
    /// temp name may already belong to someone else.
    pub(crate) fn disarm(mut self) {
        self.armed = false;
    }
}

impl Drop for TempPath {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        match fs::remove_file(&self.path) {
            Ok(()) => {}
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => warn!(path = %self.path.display(), %err, "couldn't remove a temp file"),
        }
    }
}

/// A fresh hidden temp file next to `target`, for writing it atomically.
/// Names are `.<target name>.<pid>-<n>.tmp`; an existing file is never reused.
pub(crate) fn create_temp_beside(target: &Path) -> io::Result<(TempPath, File)> {
    let dir = parent_of(target)?;
    let name = target
        .file_name()
        .ok_or_else(|| invalid_path(target))?
        .to_string_lossy()
        .into_owned();
    let pid = std::process::id();
    for _ in 0..TEMP_ATTEMPTS {
        let n = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = dir.join(format!(".{name}.{pid}-{n}{TEMP_SUFFIX}"));
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => return Ok((TempPath::new(path), file)),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        format!("no free temp name next to {}", target.display()),
    ))
}

/// Create `.<name>.openptp-part` in `dir` for a file that will become `dir/<name>`.
///
/// An existing part file is never reused or truncated, because another job may be writing
/// it: the next free `.<name>.<n>.openptp-part` is used instead. Part files old enough to be
/// leftovers from a crash are removed on the way.
pub(crate) fn create_part(dir: &Path, name: &str) -> io::Result<(TempPath, File)> {
    for n in 0..TEMP_ATTEMPTS {
        let part_name = if n == 0 {
            format!(".{name}{PART_SUFFIX}")
        } else {
            format!(".{name}.{n}{PART_SUFFIX}")
        };
        let path = dir.join(part_name);
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => return Ok((TempPath::new(path), file)),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => remove_if_stale(&path),
            Err(err) => return Err(err),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        format!("no free temp name for {name} in {}", dir.display()),
    ))
}

fn remove_if_stale(path: &Path) {
    let stale = fs::symlink_metadata(path).is_ok_and(|meta| {
        meta.is_file()
            && meta
                .modified()
                .ok()
                .and_then(|modified| modified.elapsed().ok())
                .is_some_and(|age| age > STALE_PART_AGE)
    });
    if stale {
        match fs::remove_file(path) {
            Ok(()) => debug!(path = %path.display(), "removed a part file left by a crash"),
            Err(err) => debug!(path = %path.display(), %err, "couldn't remove an old part file"),
        }
    }
}

/// Write `bytes` to `path` through a temp file and a rename, creating the parent folder.
/// With `durable`, the data and the rename are flushed to disk before this returns.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8], durable: bool) -> io::Result<()> {
    let dir = parent_of(path)?;
    fs::create_dir_all(dir)?;
    let (temp, mut file) = create_temp_beside(path)?;
    file.write_all(bytes)?;
    if durable {
        file.sync_all()?;
    }
    drop(file);
    fs::rename(temp.path(), path)?;
    temp.disarm();
    if durable {
        sync_dir(dir);
    }
    Ok(())
}

/// Move the finished temp file `from` to `to` without replacing anything: fails with
/// `AlreadyExists` when `to` is taken.
///
/// A hard link is atomic and never replaces, so the file is linked and the temp name
/// removed. Filesystems without hard links (FAT, exFAT, many network shares) get an
/// exclusive placeholder at `to` instead, which the rename then replaces; nothing else can
/// claim the name in between.
pub(crate) fn place_new(from: &Path, to: &Path) -> io::Result<()> {
    match fs::hard_link(from, to) {
        Ok(()) => {
            if let Err(err) = fs::remove_file(from) {
                warn!(path = %from.display(), %err, "couldn't remove the temp name after linking");
            }
            Ok(())
        }
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => Err(err),
        Err(link_err) => {
            debug!(%link_err, target = %to.display(), "no hard links here; reserving the name");
            drop(OpenOptions::new().write(true).create_new(true).open(to)?);
            if let Err(err) = fs::rename(from, to) {
                // The placeholder is ours and empty; don't leave it behind.
                let _ = fs::remove_file(to);
                return Err(err);
            }
            Ok(())
        }
    }
}

/// Flush a directory's entries (a new or renamed file in it) to disk. Some filesystems
/// refuse to sync directories, which isn't worth failing over, so errors are only logged.
pub(crate) fn sync_dir(dir: &Path) {
    #[cfg(unix)]
    if let Err(err) = File::open(dir).and_then(|d| d.sync_all()) {
        debug!(dir = %dir.display(), %err, "couldn't sync the folder");
    }
    #[cfg(not(unix))]
    let _ = dir;
}

/// Whether two files have exactly the same bytes.
pub(crate) fn files_equal(a: &Path, b: &Path) -> io::Result<bool> {
    let mut fa = File::open(a)?;
    let mut fb = File::open(b)?;
    if fa.metadata()?.len() != fb.metadata()?.len() {
        return Ok(false);
    }
    let mut ba = vec![0u8; COMPARE_CHUNK];
    let mut bb = vec![0u8; COMPARE_CHUNK];
    loop {
        let na = read_full(&mut fa, &mut ba)?;
        let nb = read_full(&mut fb, &mut bb)?;
        if na != nb || ba[..na] != bb[..nb] {
            return Ok(false);
        }
        if na == 0 {
            return Ok(true);
        }
    }
}

/// Fill `buf` from `file`; fewer bytes only at the end of the file.
pub(crate) fn read_full(file: &mut File, buf: &mut [u8]) -> io::Result<usize> {
    let mut filled = 0;
    while filled < buf.len() {
        match file.read(&mut buf[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
            Err(err) => return Err(err),
        }
    }
    Ok(filled)
}

/// The SHA-256 of a file's bytes, to tell whether two copies are the same without having both.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct Checksum([u8; 32]);

impl Checksum {
    pub(crate) fn of(bytes: &[u8]) -> Checksum {
        Checksum(Sha256::digest(bytes).into())
    }
}

impl std::fmt::Display for Checksum {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.iter().try_for_each(|byte| write!(f, "{byte:02x}"))
    }
}

impl std::fmt::Debug for Checksum {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Checksum({self})")
    }
}

/// The checksum of what the disk holds at `path`, which must have been flushed already.
///
/// Right after a file is written the system still has all of it in memory and would answer from
/// there, which says nothing about the disk. So that copy is dropped first and the bytes come
/// back from the disk (or the server, for a network folder). Where the system won't drop it,
/// this still checks what the system holds. `None` when `cancel` fired.
pub(crate) fn read_back(path: &Path, cancel: &CancelToken) -> io::Result<Option<Checksum>> {
    let mut file = File::open(path)?;
    drop_from_memory(&file);
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; READ_BACK_CHUNK];
    loop {
        if cancel.is_cancelled() {
            return Ok(None);
        }
        let n = read_full(&mut file, &mut buf)?;
        if n == 0 {
            return Ok(Some(Checksum(hasher.finalize().into())));
        }
        hasher.update(&buf[..n]);
    }
}

/// Ask the system to let go of the pages of `file` it keeps in memory, so the next read goes to
/// the disk. Only a request: a failure leaves the pages where they are.
#[cfg(target_os = "macos")]
fn drop_from_memory(file: &File) {
    use std::os::fd::AsRawFd;
    let fd = file.as_raw_fd();
    let len = file.metadata().map_or(0, |meta| meta.len());
    let Ok(len) = usize::try_from(len) else {
        return;
    };
    if len == 0 {
        return;
    }
    // Reading without the cache isn't enough by itself: pages already in memory still answer.
    // Invalidating a mapping of the file is what drops them.
    // SAFETY: the mapping is of an open file, is never read through, and is unmapped before
    // `file` can close. msync and munmap get the address and length mmap was given.
    unsafe {
        let map = libc::mmap(
            std::ptr::null_mut(),
            len,
            libc::PROT_READ,
            libc::MAP_SHARED,
            fd,
            0,
        );
        if map == libc::MAP_FAILED {
            debug!(err = %io::Error::last_os_error(), "couldn't map the file to drop it from memory");
        } else {
            if libc::msync(map, len, libc::MS_INVALIDATE) != 0 {
                debug!(err = %io::Error::last_os_error(), "couldn't drop the file from memory");
            }
            libc::munmap(map, len);
        }
        // SAFETY: a plain flag on an open descriptor.
        libc::fcntl(fd, libc::F_NOCACHE, 1);
    }
}

/// See the macOS version.
#[cfg(target_os = "linux")]
fn drop_from_memory(file: &File) {
    use std::os::fd::AsRawFd;
    // SAFETY: a hint about an open descriptor; it touches no memory of ours.
    let err = unsafe { libc::posix_fadvise(file.as_raw_fd(), 0, 0, libc::POSIX_FADV_DONTNEED) };
    if err != 0 {
        debug!(err = %io::Error::from_raw_os_error(err), "couldn't drop the file from memory");
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn drop_from_memory(_file: &File) {}

/// Bytes this user can still write to the disk that holds `path`. The folder needn't exist yet:
/// its nearest parent that does is asked. `None` when the system doesn't say, as for some
/// network folders.
pub(crate) fn free_space(path: &Path) -> Option<u64> {
    let existing = path.ancestors().find(|dir| dir.exists())?;
    match free_bytes(existing) {
        Ok(free) => free,
        Err(err) => {
            debug!(path = %existing.display(), %err, "couldn't ask how much room the disk has");
            None
        }
    }
}

/// `None` for a disk that claims to have no size at all.
#[cfg(unix)]
fn free_bytes(dir: &Path) -> io::Result<Option<u64>> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(dir.as_os_str().as_bytes())?;
    // macOS's statvfs counts blocks in 32 bits, too few for a disk of 16 TiB or more.
    #[cfg(target_os = "macos")]
    let (blocks, available, size) = {
        // SAFETY: statfs is plain data, for which all zeros is a valid value.
        let mut info: libc::statfs = unsafe { std::mem::zeroed() };
        // SAFETY: `path` is NUL-terminated and `info` outlives the call.
        if unsafe { libc::statfs(path.as_ptr(), &mut info) } != 0 {
            return Err(io::Error::last_os_error());
        }
        (info.f_blocks, info.f_bavail, u64::from(info.f_bsize))
    };
    #[cfg(not(target_os = "macos"))]
    let (blocks, available, size) = {
        // SAFETY: statvfs is plain data, for which all zeros is a valid value.
        let mut info: libc::statvfs = unsafe { std::mem::zeroed() };
        // SAFETY: `path` is NUL-terminated and `info` outlives the call.
        if unsafe { libc::statvfs(path.as_ptr(), &mut info) } != 0 {
            return Err(io::Error::last_os_error());
        }
        (info.f_blocks, info.f_bavail, info.f_frsize)
    };
    Ok((blocks > 0).then(|| available.saturating_mul(size)))
}

#[cfg(not(unix))]
fn free_bytes(_dir: &Path) -> io::Result<Option<u64>> {
    Ok(None)
}

/// Which file on which disk a path names: the same for every name of one file (hard links,
/// and names that differ only in case on a case-insensitive disk), different for a file that
/// replaced it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct FileId {
    device: u64,
    inode: u64,
}

/// The identity of the file `meta` describes; `None` where the platform doesn't say.
pub(crate) fn file_id(meta: &fs::Metadata) -> Option<FileId> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Some(FileId {
            device: meta.dev(),
            inode: meta.ino(),
        })
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        None
    }
}

/// A file as it was at one moment: which file and how long. A download that is renamed over
/// it, or anything else that replaces it, changes the stamp.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct FileStamp {
    id: FileId,
    len: u64,
}

/// The stamp of the regular file `meta` describes, when the platform gives file identities.
pub(crate) fn stamp_of(meta: &fs::Metadata) -> Option<FileStamp> {
    if !meta.is_file() {
        return None;
    }
    Some(FileStamp {
        id: file_id(meta)?,
        len: meta.len(),
    })
}

/// The stamp of the file at `path` now; `None` when it is gone or not a regular file.
pub(crate) fn stamp_at(path: &Path) -> Option<FileStamp> {
    stamp_of(&fs::metadata(path).ok()?)
}

/// Whether a file's modification time is the capture time OpenPTP gives the files it saves,
/// within the two seconds FAT and exFAT disks round to. Without a capture time, never.
pub(crate) fn has_capture_time(meta: &fs::Metadata, capture: Option<SystemTime>) -> bool {
    let (Some(capture), Ok(modified)) = (capture, meta.modified()) else {
        return false;
    };
    let gap = modified
        .duration_since(capture)
        .or_else(|_| capture.duration_since(modified))
        .unwrap_or(Duration::MAX);
    gap <= MTIME_TOLERANCE
}

/// The first `len` bytes of a file (fewer when it is shorter).
pub(crate) fn read_head(path: &Path, len: usize) -> io::Result<Vec<u8>> {
    let mut file = File::open(path)?;
    let mut buf = vec![0u8; len];
    let n = read_full(&mut file, &mut buf)?;
    buf.truncate(n);
    Ok(buf)
}

/// Set the modification time; failures are logged, since some disks (FAT before 1980)
/// can't store every date and the mtime is a convenience, not data.
pub(crate) fn set_mtime(file: &File, path: &Path, time: Option<SystemTime>) {
    if let Some(time) = time {
        if let Err(err) = file.set_modified(time) {
            debug!(path = %path.display(), %err, "couldn't set the modification time");
        }
    }
}

/// When a file was taken: its capture timestamp, else its modification timestamp. Times
/// without an offset are the camera's clock, read in the computer's time zone.
pub(crate) fn capture_time(file: &CameraFile) -> Option<SystemTime> {
    [file.captured_at.as_deref(), file.modified_at.as_deref()]
        .into_iter()
        .flatten()
        .find_map(parse_camera_time)
}

/// "YYYY-MM-DDTHH:MM:SS", optionally with fractional seconds and an offset ("+10:00",
/// "+1000", "Z").
pub(crate) fn parse_camera_time(text: &str) -> Option<SystemTime> {
    let text = text.trim();
    if let Ok(time) = DateTime::parse_from_rfc3339(text) {
        return Some(time.into());
    }
    for format in ["%Y-%m-%dT%H:%M:%S%.f%z", "%Y-%m-%dT%H:%M:%S%z"] {
        if let Ok(time) = DateTime::parse_from_str(text, format) {
            return Some(time.into());
        }
    }
    let naive = [
        "%Y-%m-%dT%H:%M:%S%.f",
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%d %H:%M:%S",
    ]
    .iter()
    .find_map(|format| NaiveDateTime::parse_from_str(text, format).ok())?;
    match Local.from_local_datetime(&naive) {
        LocalResult::Single(time) | LocalResult::Ambiguous(time, _) => Some(time.into()),
        // A time a daylight-saving change skipped: the camera clock was still on the old
        // offset, which is an hour later on the new one.
        LocalResult::None => Local
            .from_local_datetime(&(naive + TimeDelta::hours(1)))
            .earliest()
            .map(Into::into),
    }
}

/// Run `work` on the blocking thread pool.
pub(crate) async fn blocking<T, F>(work: F) -> CoreResult<T>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    tokio::task::spawn_blocking(work).await.map_err(|err| {
        error!(%err, "a blocking task failed");
        CoreError::internal("Something went wrong while working on the file.")
            .with_detail(format!("blocking task failed: {err}"))
    })
}

/// Run blocking work from async code. On the multi-threaded runtime the worker thread is
/// handed over first (`block_in_place`), so other tasks keep running; elsewhere it just runs.
pub(crate) fn blocking_section<R>(work: impl FnOnce() -> R) -> R {
    match tokio::runtime::Handle::try_current() {
        Ok(handle) if handle.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread => {
            tokio::task::block_in_place(work)
        }
        _ => work(),
    }
}

/// The writer thread stopped; `ChunkWriter::finish` reports why.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WriterStopped;

/// Writes downloaded chunks to a file on a blocking thread, so the camera's next read
/// overlaps the disk write and the async threads never wait on the disk. When the disk is
/// slower than the camera, the download waits once a few batches are queued.
pub(crate) struct ChunkWriter {
    queue: Option<mpsc::SyncSender<Vec<u8>>>,
    pending: Vec<u8>,
    worker: Option<tokio::task::JoinHandle<io::Result<Written>>>,
}

/// What a [`ChunkWriter`] wrote.
#[derive(Debug)]
pub(crate) struct Written {
    pub(crate) file: File,
    pub(crate) len: u64,
    /// Of the bytes as they came in, before they went to the disk.
    pub(crate) checksum: Checksum,
}

impl ChunkWriter {
    pub(crate) fn start(file: File) -> ChunkWriter {
        let (queue, batches) = mpsc::sync_channel::<Vec<u8>>(QUEUE_DEPTH);
        let worker = tokio::task::spawn_blocking(move || {
            let mut file = file;
            let mut len = 0u64;
            let mut hasher = Sha256::new();
            for batch in batches {
                hasher.update(&batch);
                file.write_all(&batch)?;
                len += batch.len() as u64;
            }
            Ok(Written {
                file,
                len,
                checksum: Checksum(hasher.finalize().into()),
            })
        });
        ChunkWriter {
            queue: Some(queue),
            pending: Vec::new(),
            worker: Some(worker),
        }
    }

    /// Queue `chunk` for writing. Fails only once the writer has stopped.
    pub(crate) fn write(&mut self, chunk: &[u8]) -> Result<(), WriterStopped> {
        if self.pending.is_empty() && chunk.len() >= BATCH_BYTES {
            return self.send(chunk.to_vec());
        }
        self.pending.extend_from_slice(chunk);
        if self.pending.len() >= BATCH_BYTES {
            let batch = std::mem::take(&mut self.pending);
            return self.send(batch);
        }
        Ok(())
    }

    fn send(&self, batch: Vec<u8>) -> Result<(), WriterStopped> {
        let queue = self.queue.as_ref().ok_or(WriterStopped)?;
        match queue.try_send(batch) {
            Ok(()) => Ok(()),
            Err(mpsc::TrySendError::Full(batch)) => {
                blocking_section(|| queue.send(batch)).map_err(|_| WriterStopped)
            }
            Err(mpsc::TrySendError::Disconnected(_)) => Err(WriterStopped),
        }
    }

    /// Hand over what is left, wait for the writer, and return the file with the number of
    /// bytes written to it and their checksum.
    pub(crate) async fn finish(mut self) -> io::Result<Written> {
        let rest = std::mem::take(&mut self.pending);
        let flushed = if rest.is_empty() {
            Ok(())
        } else {
            self.send(rest)
        };
        // Closing the queue lets the writer drain it and return.
        self.queue = None;
        let worker = self
            .worker
            .take()
            .ok_or_else(|| io::Error::other("the file writer already finished"))?;
        let written = worker
            .await
            .map_err(|err| io::Error::other(format!("the file writer failed: {err}")))??;
        if flushed.is_err() {
            return Err(io::Error::other("the file writer stopped early"));
        }
        Ok(written)
    }
}

/// What OpenPTP was doing on the computer when a filesystem call failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LocalOp {
    CreateFolder,
    Write,
    Read,
}

/// A user-facing error for a failed filesystem call: a plain sentence naming the likely
/// cause, with the path and OS error as the detail.
pub(crate) fn local_error(op: LocalOp, path: &Path, err: &io::Error) -> CoreError {
    use io::ErrorKind as K;
    let message = match (err.kind(), op) {
        (K::PermissionDenied, LocalOp::CreateFolder) => {
            "OpenPTP isn't allowed to create folders there. Choose another destination folder."
        }
        (K::PermissionDenied, LocalOp::Write) => {
            "OpenPTP isn't allowed to save files there. Choose another destination folder."
        }
        (K::PermissionDenied, LocalOp::Read) => "OpenPTP isn't allowed to read that file.",
        (K::ReadOnlyFilesystem, _) => "The destination disk is read-only.",
        (K::StorageFull | K::QuotaExceeded, _) => "The destination disk is full.",
        (K::FileTooLarge, _) => "This file is too big for the destination disk's format.",
        (K::InvalidFilename, _) => "The destination disk can't store a file with this name.",
        (K::NotADirectory | K::AlreadyExists, LocalOp::CreateFolder) => {
            "A file is in the way of the destination folder."
        }
        (K::NotFound, LocalOp::Read) => "The file isn't there any more.",
        (K::NotFound, _) => "The destination folder isn't available any more.",
        (_, LocalOp::CreateFolder) => "Couldn't create the destination folder.",
        (_, LocalOp::Write) => "Couldn't save the file on the computer.",
        (_, LocalOp::Read) => "Couldn't read the file on the computer.",
    };
    let kind = match err.kind() {
        K::StorageFull | K::QuotaExceeded => ErrorKind::DiskFull,
        _ => ErrorKind::Io,
    };
    CoreError::new(kind, message).with_detail(format!("{}: {err}", path.display()))
}

/// The error for a job without a destination folder.
pub(crate) fn no_destination() -> CoreError {
    CoreError::invalid_input("Choose a destination folder first.")
}

/// The error for a destination folder that isn't a full path.
pub(crate) fn relative_destination(dir: &str) -> CoreError {
    let example = if cfg!(target_os = "macos") {
        "/Users/you/Pictures/OpenPTP"
    } else {
        "/home/you/Pictures/OpenPTP"
    };
    CoreError::invalid_input(format!(
        "The destination folder needs to be a full path, such as {example}."
    ))
    .with_detail(format!("{dir:?} is not an absolute path"))
}

fn parent_of(path: &Path) -> io::Result<&Path> {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| invalid_path(path))
}

fn invalid_path(path: &Path) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        format!("{} is not a file path inside a folder", path.display()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn temp_paths_clean_up_unless_disarmed() {
        let tmp = tempfile::tempdir().unwrap();
        let (temp, file) = create_part(tmp.path(), "IMG_1234.JPG").unwrap();
        drop(file);
        assert_eq!(names(tmp.path()), [".IMG_1234.JPG.openptp-part"]);
        drop(temp);
        assert!(names(tmp.path()).is_empty());

        let (temp, file) = create_temp_beside(&tmp.path().join("entry.jpg")).unwrap();
        drop(file);
        let kept = temp.path().to_path_buf();
        temp.disarm();
        assert!(kept.exists());
        let name = kept.file_name().unwrap().to_string_lossy().into_owned();
        assert!(
            name.starts_with(".entry.jpg.") && name.ends_with(TEMP_SUFFIX),
            "{name}"
        );
    }

    #[test]
    fn part_files_in_use_are_never_reused() {
        let tmp = tempfile::tempdir().unwrap();
        let (first, _f1) = create_part(tmp.path(), "A.JPG").unwrap();
        let (second, _f2) = create_part(tmp.path(), "A.JPG").unwrap();
        assert_ne!(first.path(), second.path());
        assert_eq!(
            second.path().file_name().unwrap(),
            ".A.JPG.1.openptp-part",
            "the next free part name"
        );
    }

    #[test]
    fn stale_part_files_are_cleared() {
        let tmp = tempfile::tempdir().unwrap();
        let stale = tmp.path().join(".A.JPG.openptp-part");
        fs::write(&stale, b"left by a crash").unwrap();
        let old = SystemTime::now() - Duration::from_secs(3 * 24 * 60 * 60);
        filetime::set_file_mtime(&stale, filetime::FileTime::from_system_time(old)).unwrap();
        let (part, file) = create_part(tmp.path(), "A.JPG").unwrap();
        assert!(!stale.exists(), "the leftover is gone");
        drop(file);
        drop(part);
        assert!(names(tmp.path()).is_empty());
    }

    #[test]
    fn place_new_never_replaces() {
        let tmp = tempfile::tempdir().unwrap();
        let from = tmp.path().join(".x.openptp-part");
        let to = tmp.path().join("x.jpg");
        fs::write(&from, b"new").unwrap();
        fs::write(&to, b"old").unwrap();
        let err = place_new(&from, &to).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&to).unwrap(), b"old");
        assert!(from.exists(), "the temp file is left for the caller");

        fs::remove_file(&to).unwrap();
        place_new(&from, &to).unwrap();
        assert_eq!(fs::read(&to).unwrap(), b"new");
        assert!(!from.exists());
    }

    #[test]
    fn atomic_writes_leave_no_temp_files() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("deep").join("settings.json");
        write_atomic(&path, b"{}", true).unwrap();
        write_atomic(&path, b"{\"a\":1}", false).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"{\"a\":1}");
        assert_eq!(names(&tmp.path().join("deep")), ["settings.json"]);
    }

    #[test]
    fn compares_files_byte_for_byte() {
        let tmp = tempfile::tempdir().unwrap();
        let a = tmp.path().join("a");
        let b = tmp.path().join("b");
        let big: Vec<u8> = (0..(COMPARE_CHUNK * 2 + 17))
            .map(|i| (i % 253) as u8)
            .collect();
        fs::write(&a, &big).unwrap();
        fs::write(&b, &big).unwrap();
        assert!(files_equal(&a, &b).unwrap());
        let mut changed = big.clone();
        *changed.last_mut().unwrap() ^= 1;
        fs::write(&b, &changed).unwrap();
        assert!(!files_equal(&a, &b).unwrap());
        fs::write(&b, &big[..big.len() - 1]).unwrap();
        assert!(!files_equal(&a, &b).unwrap());
        fs::write(&a, b"").unwrap();
        fs::write(&b, b"").unwrap();
        assert!(files_equal(&a, &b).unwrap());
    }

    #[test]
    fn camera_times_are_local_unless_they_carry_an_offset() {
        use chrono::Utc;
        let local = parse_camera_time("2026-11-04T09:30:00").unwrap();
        let expected = Local
            .with_ymd_and_hms(2026, 11, 4, 9, 30, 0)
            .earliest()
            .unwrap();
        assert_eq!(local, SystemTime::from(expected));

        let melbourne = parse_camera_time("2026-11-04T09:30:00+11:00").unwrap();
        let utc = Utc.with_ymd_and_hms(2026, 11, 3, 22, 30, 0).unwrap();
        assert_eq!(melbourne, SystemTime::from(utc));
        assert_eq!(
            parse_camera_time("2026-11-04T09:30:00+1100"),
            Some(melbourne)
        );
        assert_eq!(parse_camera_time("2026-11-03T22:30:00Z"), Some(melbourne));
        assert_eq!(
            parse_camera_time("2026-11-04T09:30:00.000+11:00"),
            Some(melbourne)
        );
        assert!(parse_camera_time("2026-11-04T09:30:00.5").is_some());
        assert_eq!(parse_camera_time("yesterday"), None);
        assert_eq!(parse_camera_time("2026-13-01T00:00:00"), None);
    }

    #[test]
    fn capture_time_falls_back_to_the_modified_time() {
        let mut file = CameraFile {
            handle: 1,
            storage_id: 1,
            parent: 0,
            folder: String::new(),
            filename: "A.JPG".into(),
            format: crate::model::FileFormat::Jpeg,
            size: 1,
            captured_at: Some("garbage".into()),
            modified_at: Some("2026-01-02T03:04:05+00:00".into()),
            width: None,
            height: None,
            protected: false,
            has_thumbnail: false,
        };
        let expected = parse_camera_time("2026-01-02T03:04:05Z");
        assert_eq!(capture_time(&file), expected);
        file.modified_at = None;
        assert_eq!(capture_time(&file), None);
    }

    #[test]
    fn friendly_messages_for_common_failures() {
        let path = Path::new("/Volumes/CARD/2026-11-04");
        let denied = io::Error::from(io::ErrorKind::PermissionDenied);
        let err = local_error(LocalOp::Write, path, &denied);
        assert_eq!(err.kind, ErrorKind::Io);
        assert_eq!(
            err.message,
            "OpenPTP isn't allowed to save files there. Choose another destination folder."
        );
        assert!(err
            .detail
            .unwrap()
            .starts_with("/Volumes/CARD/2026-11-04: "));
        let full = io::Error::from(io::ErrorKind::StorageFull);
        assert_eq!(
            local_error(LocalOp::Write, path, &full).message,
            "The destination disk is full."
        );
        let in_the_way = io::Error::from(io::ErrorKind::NotADirectory);
        assert_eq!(
            local_error(LocalOp::CreateFolder, path, &in_the_way).message,
            "A file is in the way of the destination folder."
        );
    }

    #[tokio::test]
    async fn chunk_writer_writes_everything_in_order() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("out.bin");
        let file = File::create(&path).unwrap();
        let mut writer = ChunkWriter::start(file);
        let mut expected = Vec::new();
        for i in 0..200u32 {
            // Mix tiny chunks (batched) with big ones (sent as they are).
            let len = if i % 50 == 0 {
                BATCH_BYTES + 3
            } else {
                1000 + i as usize
            };
            let chunk: Vec<u8> = (0..len).map(|j| (j as u32 ^ i) as u8).collect();
            writer.write(&chunk).unwrap();
            expected.extend_from_slice(&chunk);
        }
        let Written {
            file,
            len: written,
            checksum,
        } = writer.finish().await.unwrap();
        drop(file);
        assert_eq!(written, expected.len() as u64);
        assert_eq!(fs::read(&path).unwrap(), expected);
        assert_eq!(checksum, Checksum::of(&expected));
        assert_eq!(
            read_back(&path, &CancelToken::new()).unwrap(),
            Some(checksum)
        );
    }

    #[test]
    fn reading_back_sees_what_is_on_the_disk() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("photo.jpg");
        let mut bytes: Vec<u8> = (0..3 * READ_BACK_CHUNK + 17)
            .map(|i| (i % 251) as u8)
            .collect();
        write_atomic(&path, &bytes, true).unwrap();
        let sent = Checksum::of(&bytes);
        let keep_going = CancelToken::new();
        assert_eq!(read_back(&path, &keep_going).unwrap(), Some(sent));
        // One byte off, with the size unchanged.
        bytes[2 * READ_BACK_CHUNK] ^= 1;
        write_atomic(&path, &bytes, true).unwrap();
        assert_ne!(read_back(&path, &keep_going).unwrap(), Some(sent));
        // An empty file has nothing to map.
        write_atomic(&path, b"", true).unwrap();
        assert_eq!(
            read_back(&path, &keep_going).unwrap(),
            Some(Checksum::of(b""))
        );

        let cancelled = CancelToken::new();
        cancelled.cancel();
        assert_eq!(read_back(&path, &cancelled).unwrap(), None);
        assert!(read_back(&tmp.path().join("gone"), &keep_going).is_err());
    }

    /// Without this, reading back would only compare the system's memory with itself.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_flushed_file_can_be_dropped_from_memory() {
        use std::os::fd::AsRawFd;
        fn pages_in_memory(file: &File, len: usize) -> usize {
            // SAFETY: the mapping is unmapped before `file` closes, and `pages` has room for
            // one byte for each page of it.
            unsafe {
                let page = usize::try_from(libc::sysconf(libc::_SC_PAGESIZE)).unwrap();
                let mut pages = vec![0 as libc::c_char; len.div_ceil(page)];
                let map = libc::mmap(
                    std::ptr::null_mut(),
                    len,
                    libc::PROT_READ,
                    libc::MAP_SHARED,
                    file.as_raw_fd(),
                    0,
                );
                assert_ne!(map, libc::MAP_FAILED);
                assert_eq!(libc::mincore(map, len, pages.as_mut_ptr()), 0);
                libc::munmap(map, len);
                pages.iter().filter(|page| **page & 1 != 0).count()
            }
        }
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("photo.jpg");
        let len = 8 * 1024 * 1024;
        write_atomic(&path, &vec![7u8; len], true).unwrap();
        let file = File::open(&path).unwrap();
        assert!(pages_in_memory(&file, len) > 0, "still there after a flush");
        drop_from_memory(&file);
        assert_eq!(pages_in_memory(&file, len), 0);
    }

    #[test]
    fn free_space_of_a_folder_and_of_one_to_come() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(free_space(tmp.path()).is_some_and(|free| free > 0));
        assert!(free_space(&tmp.path().join("2026/2026-11-04")).is_some());
        assert_eq!(free_space(Path::new("")), None);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn chunk_writer_waits_for_a_slow_disk_on_the_threaded_runtime() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("out.bin");
        let mut writer = ChunkWriter::start(File::create(&path).unwrap());
        let chunk = vec![5u8; BATCH_BYTES];
        // More batches than the queue holds: later writes wait instead of failing.
        for _ in 0..(QUEUE_DEPTH * 3) {
            writer.write(&chunk).unwrap();
        }
        let written = writer.finish().await.unwrap().len;
        assert_eq!(written, (BATCH_BYTES * QUEUE_DEPTH * 3) as u64);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn chunk_writer_reports_the_os_error() {
        // A handle opened read-only fails the first write with an OS error.
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("ro.bin");
        fs::write(&path, b"").unwrap();
        let mut writer = ChunkWriter::start(File::open(&path).unwrap());
        let chunk = vec![1u8; BATCH_BYTES];
        for _ in 0..(QUEUE_DEPTH * 4) {
            if writer.write(&chunk).is_err() {
                break;
            }
            tokio::task::yield_now().await;
        }
        let err = writer.finish().await.unwrap_err();
        assert!(
            err.raw_os_error().is_some(),
            "the OS error, not a generic one: {err}"
        );
    }
}
