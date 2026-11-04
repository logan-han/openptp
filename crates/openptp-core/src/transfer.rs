//! Copy and move jobs. Safety rules, in order of importance:
//! 1. Never delete from the camera unless the local copy is complete, flushed (fsync) and its
//!    size equals the camera's size, under its final name.
//! 2. Never leave partial files under a final name: write `.<name>.openptp-part` in the target
//!    folder, fsync, then rename. Remove the temp file on any failure or cancel.
//! 3. Never overwrite unless the policy says so.
//! 4. One file failing doesn't stop the job; a disconnect does (remaining files fail fast).
//!
//! Reuses `MediaService::original` cache entries when present and size-verified (no second
//! download). Sets the local mtime to the capture time (camera local time interpreted in the
//! computer's time zone). Move with an identical file already present: verify the bytes match
//! (download + compare) before deleting the camera copy.
//!
//! How a file is put in place: a hard link (atomic, never replaces) and removal of the temp
//! name, or on filesystems without hard links an exclusive placeholder that a rename then
//! replaces; `Overwrite` renames over the old file. The folder is synced afterwards. With
//! `SkipIdentical`, a Move whose bytes differ from the same-named, same-sized file already
//! there saves the new file under a numbered name and keeps the camera copy: the same name
//! and size with different content needs a person to look at it. A file that is already on
//! the computer is never downloaded again just to be skipped.

mod local;

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use tracing::{debug, info, warn};

use crate::cache::fsutil::{self, blocking, ChunkWriter, LocalOp, TempPath};
use crate::camera::Camera;
use crate::cancel::CancelToken;
use crate::error::{CoreError, CoreResult, ErrorKind};
use crate::media::{self, MediaService};
use crate::model::{
    CameraFile, ConflictPolicy, DeleteOutcome, FileFailure, FileStatus, FolderLayout,
    TransferEvent, TransferMode, TransferOutcome, TransferRequest,
};
use crate::naming::{self, ConflictResolution};

use self::local::{CopyError, Settled};

pub type EmitFn = Arc<dyn Fn(TransferEvent) + Send + Sync>;

/// `Progress` events are at least this far apart (about ten a second).
const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);

const DISCONNECTED: &str = "The camera was disconnected.";
const CANT_DELETE: &str = "This camera doesn't allow deleting files over USB.";

/// Run a transfer to completion. `files` are the catalogue entries for `req.handles` (same
/// order; unknown handles were already rejected by the caller). Emits `Started`, periodic
/// `Progress` (at most ~10 per second), one `FileDone` per file and finally `Finished`
/// (whose outcome is also returned). Cancellation stops after the current chunk; files
/// already moved stay moved.
///
/// A file listed twice is transferred once. `bytes_done` in `Progress` counts every file
/// dealt with (skipped and failed ones too), so it reaches `bytes_total`; the outcome's
/// `bytes_transferred` counts only bytes written to new files. A cancelled file gets no
/// `FileDone`, and neither do the files after it. The outcome's `failures` explain every
/// `Failed` and `CopiedNotDeleted` file, with the same message as its `FileDone`.
pub async fn run_transfer(
    cam: Arc<dyn Camera>,
    media: Arc<MediaService>,
    files: Vec<CameraFile>,
    req: TransferRequest,
    job_id: String,
    cancel: CancelToken,
    emit: EmitFn,
) -> TransferOutcome {
    let mut seen = HashSet::new();
    let files: Vec<CameraFile> = files
        .into_iter()
        .filter(|f| seen.insert(f.handle))
        .collect();
    let file_count = u32::try_from(files.len()).unwrap_or(u32::MAX);
    let bytes_total = files.iter().map(|f| f.size).sum();
    emit(TransferEvent::Started {
        job_id: job_id.clone(),
        file_count,
        bytes_total,
    });
    info!(job = %job_id, files = file_count, bytes = bytes_total, mode = ?req.mode, "transfer started");

    let mut job = Job::new(
        cam,
        media,
        &req,
        job_id,
        cancel,
        emit,
        file_count,
        bytes_total,
    );
    if !files.is_empty() {
        job.check_deletes().await;
    }
    for (index, file) in files.iter().enumerate() {
        if job.cancel.is_cancelled() {
            job.outcome.cancelled = true;
            break;
        }
        let index = u32::try_from(index).unwrap_or(u32::MAX);
        job.progress.start_file(index, file);
        match job.transfer(file).await {
            Ok(done) => job.record(file, done),
            Err(err) if err.is_cancelled() => {
                job.outcome.cancelled = true;
                break;
            }
            Err(err) => {
                if matches!(err.kind, ErrorKind::Disconnected | ErrorKind::NotConnected) {
                    job.disconnected = true;
                }
                job.record_failure(file, &err);
            }
        }
        job.progress.finish_file();
    }

    let outcome = job.outcome;
    info!(
        job = %outcome.job_id,
        copied = outcome.copied,
        moved = outcome.moved,
        skipped = outcome.skipped,
        not_deleted = outcome.not_deleted,
        failed = outcome.failed,
        bytes = outcome.bytes_transferred,
        cancelled = outcome.cancelled,
        "transfer finished"
    );
    (job.emit)(TransferEvent::Finished {
        job_id: outcome.job_id.clone(),
        outcome: outcome.clone(),
    });
    outcome
}

/// Delete files from the camera one by one, collecting failures (protected, unsupported,
/// disconnected). Forgets cache entries of deleted files.
///
/// A file that is already gone from the camera counts as deleted. Once the camera says it
/// can't delete over USB, or is disconnected, the remaining files fail with that reason
/// without asking it again. A file listed twice is deleted once.
pub async fn delete_files(
    cam: &dyn Camera,
    media: &MediaService,
    files: &[CameraFile],
) -> DeleteOutcome {
    let key = cam.cache_key();
    let mut outcome = DeleteOutcome::default();
    let mut seen = HashSet::new();
    let mut stopped: Option<CoreError> = None;
    for file in files {
        if !seen.insert(file.handle) {
            continue;
        }
        if let Some(reason) = &stopped {
            outcome.failed.push(failure(file, reason));
            continue;
        }
        match cam.delete(file.handle).await {
            Ok(()) => {
                media.forget(&key, file).await;
                outcome.deleted.push(file.handle);
            }
            Err(err) if err.kind == ErrorKind::NotFound => {
                debug!(file = %file.filename, "already gone from the camera");
                media.forget(&key, file).await;
                outcome.deleted.push(file.handle);
            }
            Err(err) => {
                warn!(file = %file.filename, error = %err, detail = ?err.detail, "couldn't delete from the camera");
                match err.kind {
                    ErrorKind::Unsupported => stopped = Some(err.clone()),
                    ErrorKind::Disconnected | ErrorKind::NotConnected => {
                        stopped = Some(CoreError::new(ErrorKind::Disconnected, DISCONNECTED))
                    }
                    _ => {}
                }
                outcome.failed.push(failure(file, &err));
            }
        }
    }
    outcome
}

/// `file` failed with `err`: its kind, message and detail.
fn failure(file: &CameraFile, err: &CoreError) -> FileFailure {
    FileFailure {
        handle: file.handle,
        filename: file.filename.clone(),
        kind: err.kind,
        message: err.message.clone(),
        detail: err.detail.clone(),
    }
}

/// What a Move reports for a file it copied but couldn't delete from the camera.
fn not_deleted(reason: &CoreError) -> CoreError {
    CoreError {
        kind: reason.kind,
        message: format!(
            "Copied, but the camera didn't delete it: {}",
            reason.message
        ),
        detail: reason.detail.clone(),
    }
}

/// What happened to one file.
struct Done {
    status: FileStatus,
    path: Option<PathBuf>,
    message: Option<String>,
    /// Set for `Failed` and `CopiedNotDeleted` files: why, for the outcome's `failures`.
    problem: Option<CoreError>,
    /// Bytes written to a new file at the destination.
    written: u64,
    /// The file is no longer on the camera.
    removed: bool,
}

impl Done {
    fn skipped(path: PathBuf, message: Option<String>) -> Done {
        Done {
            status: FileStatus::Skipped,
            path: Some(path),
            message,
            problem: None,
            written: 0,
            removed: false,
        }
    }

    /// Copied but left on the camera, because of `problem`.
    fn not_deleted(path: PathBuf, problem: CoreError, written: u64) -> Done {
        Done {
            status: FileStatus::CopiedNotDeleted,
            path: Some(path),
            message: Some(problem.message.clone()),
            problem: Some(problem),
            written,
            removed: false,
        }
    }
}

enum Deletion {
    Deleted,
    /// Still on the camera, for this reason.
    Kept(CoreError),
}

/// Throttled progress reporting.
struct Progress {
    job_id: String,
    file_count: u32,
    bytes_total: u64,
    /// Sizes of the files dealt with so far, whatever happened to them.
    bytes_before: u64,
    file_index: u32,
    current_file: String,
    file_bytes_total: u64,
    last_sent: Option<Instant>,
}

impl Progress {
    fn start_file(&mut self, index: u32, file: &CameraFile) {
        self.file_index = index;
        self.current_file.clone_from(&file.filename);
        self.file_bytes_total = file.size;
    }

    fn report(&mut self, emit: &EmitFn, file_bytes_done: u64) {
        if self
            .last_sent
            .is_some_and(|sent| sent.elapsed() < PROGRESS_INTERVAL)
        {
            return;
        }
        self.last_sent = Some(Instant::now());
        let file_bytes_done = file_bytes_done.min(self.file_bytes_total);
        emit(TransferEvent::Progress {
            job_id: self.job_id.clone(),
            file_index: self.file_index,
            file_count: self.file_count,
            current_file: self.current_file.clone(),
            bytes_done: self.bytes_before + file_bytes_done,
            bytes_total: self.bytes_total,
            file_bytes_done,
            file_bytes_total: self.file_bytes_total,
        });
    }

    fn finish_file(&mut self) {
        self.bytes_before += self.file_bytes_total;
        self.file_bytes_total = 0;
    }
}

struct Job {
    cam: Arc<dyn Camera>,
    media: Arc<MediaService>,
    camera_key: String,
    mode: TransferMode,
    layout: FolderLayout,
    policy: ConflictPolicy,
    base: PathBuf,
    /// Why no file can be written at all (no destination chosen).
    base_problem: Option<CoreError>,
    /// The computer's date when the job started, for undated files.
    today: String,
    cancel: CancelToken,
    emit: EmitFn,
    progress: Progress,
    outcome: TransferOutcome,
    /// Set once deleting is known to be impossible (the camera can't delete over USB).
    no_deletes: Option<CoreError>,
    /// Set once the camera is gone: the remaining files fail without asking it.
    disconnected: bool,
}

impl Job {
    #[allow(clippy::too_many_arguments)]
    fn new(
        cam: Arc<dyn Camera>,
        media: Arc<MediaService>,
        req: &TransferRequest,
        job_id: String,
        cancel: CancelToken,
        emit: EmitFn,
        file_count: u32,
        bytes_total: u64,
    ) -> Job {
        Job {
            camera_key: cam.cache_key(),
            cam,
            media,
            mode: req.mode,
            layout: req.layout,
            policy: req.conflict,
            base: PathBuf::from(&req.destination_dir),
            base_problem: destination_problem(&req.destination_dir),
            today: chrono::Local::now().format("%Y-%m-%d").to_string(),
            cancel,
            emit,
            progress: Progress {
                job_id: job_id.clone(),
                file_count,
                bytes_total,
                bytes_before: 0,
                file_index: 0,
                current_file: String::new(),
                file_bytes_total: 0,
                last_sent: None,
            },
            outcome: TransferOutcome {
                job_id,
                mode: req.mode,
                copied: 0,
                moved: 0,
                skipped: 0,
                not_deleted: 0,
                failed: 0,
                bytes_transferred: 0,
                cancelled: false,
                destination_dir: req.destination_dir.clone(),
                failures: Vec::new(),
                removed_handles: Vec::new(),
                saved_paths: Vec::new(),
            },
            no_deletes: None,
            disconnected: false,
        }
    }

    /// A Move on a camera that can't delete over USB copies, and says why the files stay.
    async fn check_deletes(&mut self) {
        if self.mode != TransferMode::Move || self.base_problem.is_some() {
            return;
        }
        match self.cam.details().await {
            Ok(details) if !details.capabilities.can_delete => {
                info!("the camera can't delete over USB; moving becomes copying");
                self.no_deletes = Some(CoreError::unsupported(CANT_DELETE).with_detail(
                    "DeleteObject (0x100B) isn't among the camera's supported operations",
                ));
            }
            Ok(_) => {}
            Err(err) if err.is_disconnect() || err.kind == ErrorKind::NotConnected => {
                self.disconnected = true;
            }
            Err(err) => debug!(error = %err, "couldn't read the camera's capabilities"),
        }
    }

    async fn transfer(&mut self, file: &CameraFile) -> CoreResult<Done> {
        if self.disconnected {
            return Err(CoreError::new(ErrorKind::Disconnected, DISCONNECTED));
        }
        if let Some(problem) = &self.base_problem {
            return Err(problem.clone());
        }
        self.progress.report(&self.emit, 0);

        let dir = naming::destination_dir(&self.base, self.layout, file, &self.today);
        let name = naming::sanitise_filename(&file.filename);
        let created = {
            let dir = dir.clone();
            blocking(move || local::ensure_dir(&dir)).await?
        }
        .map_err(|err| fsutil::local_error(LocalOp::CreateFolder, &dir, &err))?;

        let resolution = {
            let (dir, name, size, policy) = (dir.clone(), name.clone(), file.size, self.policy);
            blocking(move || naming::resolve_conflict(&dir, &name, size, policy)).await?
        }
        .map_err(|err| fsutil::local_error(LocalOp::Write, &dir, &err))?;
        if let ConflictResolution::Identical(existing) = &resolution {
            if self.mode == TransferMode::Copy {
                return Ok(Done::skipped(existing.clone(), None));
            }
            if let Some(reason) = &self.no_deletes {
                // Nothing will be deleted, so there is no point downloading to compare.
                let message = format!("This file is already on the computer. {}", reason.message);
                return Ok(Done::skipped(existing.clone(), Some(message)));
            }
        }

        let part = self.fetch(file, &dir, &name).await?;
        let settled = {
            let part_path = part.path().to_path_buf();
            let (dir, name, size, policy) = (dir.clone(), name.clone(), file.size, self.policy);
            let compare_bytes = self.mode == TransferMode::Move;
            blocking(move || {
                local::settle(
                    &part_path,
                    &dir,
                    &name,
                    size,
                    policy,
                    compare_bytes,
                    &created,
                )
            })
            .await?
        }
        .map_err(|err| fsutil::local_error(LocalOp::Write, &dir, &err))?;

        match settled {
            Settled::Identical(existing) => {
                drop(part);
                match self.mode {
                    TransferMode::Copy => Ok(Done::skipped(existing, None)),
                    TransferMode::Move => Ok(self.delete_after_copy(file, existing, 0).await),
                }
            }
            Settled::Placed {
                path,
                passed_differing,
            } => {
                part.disarm();
                debug!(file = %file.filename, path = %path.display(), "saved");
                if self.mode == TransferMode::Copy {
                    return Ok(Done {
                        status: FileStatus::Copied,
                        path: Some(path),
                        message: None,
                        problem: None,
                        written: file.size,
                        removed: false,
                    });
                }
                if passed_differing {
                    let saved_as = path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    let problem = CoreError::new(
                        ErrorKind::Io,
                        format!(
                            "A different file with the same name and size is already there, so this one was saved as {saved_as} and kept on the camera."
                        ),
                    )
                    .with_detail(format!(
                        "{}: same name and size as the new file, different bytes",
                        dir.join(&name).display()
                    ));
                    return Ok(Done::not_deleted(path, problem, file.size));
                }
                Ok(self.delete_after_copy(file, path, file.size).await)
            }
        }
    }

    /// The file's bytes in a part file in `dir`, complete, flushed and size-checked, with
    /// the capture time as mtime: copied from the cached original when there is one, else
    /// downloaded.
    async fn fetch(&mut self, file: &CameraFile, dir: &Path, name: &str) -> CoreResult<TempPath> {
        let mtime = fsutil::capture_time(file);
        if let Some(part) = self.copy_cached(file, dir, name, mtime).await? {
            return Ok(part);
        }

        let (part, out) = create_part(dir, name).await?;
        let mut writer = ChunkWriter::start(out);
        let Job {
            cam,
            cancel,
            emit,
            progress,
            ..
        } = self;
        let mut received = 0u64;
        let mut sink = |chunk: &[u8]| -> CoreResult<()> {
            writer.write(chunk).map_err(|_| writer_stopped(dir))?;
            received += chunk.len() as u64;
            progress.report(emit, received);
            Ok(())
        };
        let downloaded = cam
            .download(file.handle, file.size, &mut sink, cancel)
            .await;
        let finished = writer.finish().await;
        let (out, written) = match (downloaded, finished) {
            (Err(err), _) if err.is_cancelled() => return Err(err),
            (_, Err(err)) => return Err(fsutil::local_error(LocalOp::Write, part.path(), &err)),
            (Err(err), Ok(_)) => return Err(err),
            (Ok(delivered), Ok((out, written))) => {
                media::check_download_size(file, delivered, written)?;
                (out, written)
            }
        };
        let part_path = part.path().to_path_buf();
        let on_disk = blocking(move || local::finish_part(&out, &part_path, mtime))
            .await?
            .map_err(|err| fsutil::local_error(LocalOp::Write, part.path(), &err))?;
        if on_disk != written {
            return Err(size_mismatch(file, on_disk));
        }
        Ok(part)
    }

    /// A part file made from the cached original, when the cache has the whole file.
    async fn copy_cached(
        &mut self,
        file: &CameraFile,
        dir: &Path,
        name: &str,
        mtime: Option<std::time::SystemTime>,
    ) -> CoreResult<Option<TempPath>> {
        let Some(cached) = self.media.cached_original(&self.camera_key, file).await else {
            return Ok(None);
        };
        let (part, out) = create_part(dir, name).await?;
        let part_path = part.path().to_path_buf();
        let from = cached.clone();
        match blocking(move || local::copy_into_part(&from, out, &part_path, mtime)).await? {
            Ok(len) if len == file.size => {
                debug!(file = %file.filename, "copied from the cache instead of the camera");
                self.progress.report(&self.emit, file.size);
                Ok(Some(part))
            }
            Ok(len) => {
                warn!(file = %file.filename, len, "the cached copy changed size; downloading instead");
                Ok(None)
            }
            Err(CopyError::Source(err)) => {
                warn!(file = %file.filename, cached = %cached.display(), %err, "couldn't read the cached copy; downloading instead");
                Ok(None)
            }
            Err(CopyError::Destination(err)) => {
                Err(fsutil::local_error(LocalOp::Write, part.path(), &err))
            }
        }
    }

    async fn delete_after_copy(&mut self, file: &CameraFile, path: PathBuf, written: u64) -> Done {
        match self.delete_from_camera(file).await {
            Deletion::Deleted => Done {
                status: FileStatus::Moved,
                path: Some(path),
                message: None,
                problem: None,
                written,
                removed: true,
            },
            Deletion::Kept(reason) => Done::not_deleted(path, not_deleted(&reason), written),
        }
    }

    /// Only called once the computer's copy is in place, complete and flushed.
    async fn delete_from_camera(&mut self, file: &CameraFile) -> Deletion {
        if let Some(reason) = &self.no_deletes {
            return Deletion::Kept(reason.clone());
        }
        match self.cam.delete(file.handle).await {
            Ok(()) => {
                self.media.forget(&self.camera_key, file).await;
                Deletion::Deleted
            }
            Err(err) if err.kind == ErrorKind::NotFound => {
                debug!(file = %file.filename, "already gone from the camera");
                self.media.forget(&self.camera_key, file).await;
                Deletion::Deleted
            }
            Err(err) => {
                warn!(file = %file.filename, error = %err, detail = ?err.detail, "copied but not deleted from the camera");
                match err.kind {
                    ErrorKind::Unsupported => self.no_deletes = Some(err.clone()),
                    ErrorKind::Disconnected | ErrorKind::NotConnected => self.disconnected = true,
                    _ => {}
                }
                Deletion::Kept(err)
            }
        }
    }

    fn record(&mut self, file: &CameraFile, done: Done) {
        let outcome = &mut self.outcome;
        match done.status {
            FileStatus::Copied => outcome.copied += 1,
            FileStatus::Moved => outcome.moved += 1,
            FileStatus::Skipped => outcome.skipped += 1,
            FileStatus::CopiedNotDeleted => outcome.not_deleted += 1,
            FileStatus::Failed => outcome.failed += 1,
        }
        outcome.bytes_transferred += done.written;
        if done.removed {
            outcome.removed_handles.push(file.handle);
        }
        let path = done.path.map(|p| p.to_string_lossy().into_owned());
        if let Some(path) = &path {
            outcome.saved_paths.push(path.clone());
        }
        if let Some(problem) = &done.problem {
            outcome.failures.push(failure(file, problem));
        }
        (self.emit)(TransferEvent::FileDone {
            job_id: outcome.job_id.clone(),
            handle: file.handle,
            filename: file.filename.clone(),
            status: done.status,
            path,
            message: done.message,
        });
    }

    fn record_failure(&mut self, file: &CameraFile, err: &CoreError) {
        warn!(file = %file.filename, error = %err, detail = ?err.detail, "transfer of a file failed");
        self.record(
            file,
            Done {
                status: FileStatus::Failed,
                path: None,
                message: Some(err.message.clone()),
                problem: Some(err.clone()),
                written: 0,
                removed: false,
            },
        );
    }
}

/// Why a destination can't be used at all, before touching the disk.
fn destination_problem(destination: &str) -> Option<CoreError> {
    if destination.trim().is_empty() {
        Some(fsutil::no_destination())
    } else if !Path::new(destination).is_absolute() {
        Some(fsutil::relative_destination(destination))
    } else {
        None
    }
}

async fn create_part(dir: &Path, name: &str) -> CoreResult<(TempPath, std::fs::File)> {
    let (in_dir, named) = (dir.to_path_buf(), name.to_owned());
    blocking(move || fsutil::create_part(&in_dir, &named))
        .await?
        .map_err(|err| fsutil::local_error(LocalOp::Write, dir, &err))
}

fn writer_stopped(dir: &Path) -> CoreError {
    CoreError::new(ErrorKind::Io, "Couldn't save the file on the computer.")
        .with_detail(format!("{}: the file writer stopped", dir.display()))
}

fn size_mismatch(file: &CameraFile, on_disk: u64) -> CoreError {
    CoreError::new(
        ErrorKind::Io,
        "The copy on the computer came out the wrong size, so it was discarded.",
    )
    .with_detail(format!(
        "{}: {on_disk} bytes on disk, expected {}",
        file.filename, file.size
    ))
}
