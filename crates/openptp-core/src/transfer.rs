//! Copy and move jobs. Safety rules, in order of importance:
//! 1. Never delete from the camera unless the local copy is complete, flushed (fsync), its
//!    size equals the camera's size, and the disk gives back exactly the bytes the camera sent
//!    (their SHA-256 matches), under its final name.
//! 2. Never leave partial files under a final name: write `.<name>.openptp-part` in the target
//!    folder, fsync, then rename. Remove the temp file on any failure or cancel.
//! 3. Never overwrite unless the policy says so, and never a file this job (or another running
//!    one) just saved.
//! 4. One file failing doesn't stop the job; a disconnect does (remaining files fail fast).
//! 5. Never ask the camera to delete a file the catalogue lists as protected.
//! 6. Every delete hands the camera the catalogue entry (`Camera::delete`), which asks the
//!    camera about the file again first and leaves it alone when its name, size or capture
//!    time changed, or it is protected now.
//!
//! Copies a cached original instead of downloading again only when it was downloaded during
//! this connection (`MediaService::connection_original`): an entry from an earlier session can
//! hold another photo that had the same handle. Sets the local mtime to the capture time
//! (camera local time interpreted in the computer's time zone).
//!
//! `SkipIdentical`: a same-named, same-sized file that carries this file's capture time as its
//! mtime, and whose first and last 64 KiB are the camera file's (one or two ranged reads), is
//! one OpenPTP saved before, so Copy skips it without downloading (as does a Move on a camera
//! that can't delete). The name, size and time alone aren't enough: two bodies shooting in the
//! same second with the same file number and a fixed file size give two different photos that
//! share all three. A camera that can't read part of a file has its file downloaded instead.
//! Any other same-named, same-sized file is downloaded and compared byte for byte: the same
//! bytes are skipped, different ones are kept as well under a numbered name, and the file's
//! `FileDone` message says so. A Move always compares the bytes before deleting the camera
//! copy, and keeps the camera copy when they differ: the same name and size with different
//! content needs a person to look at it.
//!
//! Files the camera gave no exact size for (ObjectInfo's 0xFFFFFFFF, 4 GiB or more, on a
//! camera without GetObjectPropValue) are downloaded to the end of the camera's data phase
//! and kept at the length that arrived. Before such a copy is trusted, a ranged read just
//! past its end must come back empty; one that returns more data means the copy is short, and
//! it is discarded. A Copy whose end couldn't be confirmed that way keeps the copy and says so
//! in its `FileDone` message. A Move deletes the camera copy only when that read confirmed the
//! end; when the camera can't read there (no GetPartialObject64), the copy is kept on the
//! computer and the file stays on the camera, since rule 1 can't be met without a size.
//!
//! Checking a copy before a delete: the bytes are hashed as they come from the camera, and the
//! flushed part file is read back from the disk itself (`fsutil::read_back`) before it gets its
//! final name. One that differs is discarded, the file fails, and the camera keeps it. A Move
//! that finds the same file already in the folder reads that one back instead, since it is what
//! stays. Copies aren't read back: the camera still has the original.
//!
//! Room on the disk: `check_room` says before a job starts when the disk can't hold it. When the
//! disk fills up during a job, a later file that can't fit fails without being downloaded first.
//!
//! How a file is put in place: a hard link (atomic, never replaces) and removal of the temp
//! name, or on filesystems without hard links an exclusive placeholder that a rename then
//! replaces; `Overwrite` renames over the old file. The folder is synced afterwards.

mod local;
mod room;

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use tracing::{debug, info, warn};

use crate::cache::fsutil::{self, blocking, Checksum, ChunkWriter, LocalOp, TempPath};
use crate::camera::{Camera, CANT_DELETE, DISCONNECTED, WRITE_PROTECTED};
use crate::cancel::CancelToken;
use crate::error::{CoreError, CoreResult, ErrorKind};
use crate::media::{self, MediaService};
use crate::model::{
    CameraFile, ConflictPolicy, DeleteOutcome, FileFailure, FileStatus, FolderLayout,
    TransferEvent, TransferMode, TransferOutcome, TransferRequest,
};
use crate::naming;

use self::local::{CopyError, Placements, Settled};
pub use self::room::check_room;

pub type EmitFn = Arc<dyn Fn(TransferEvent) + Send + Sync>;

/// `Progress` events are at least this far apart (about ten a second).
const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);

const KEPT_PROTECTED: &str = "Copied, and kept on the camera because it's protected there.";
const KEPT_NO_SIZE: &str = "Copied, but kept on the camera: the camera didn't report this file's size, so OpenPTP couldn't check that the copy is complete.";
/// A Copy's note for a file whose end couldn't be confirmed. It names no file, so the summary
/// can put the files that share it on one line.
const COPY_NOT_CHECKED: &str =
    "The camera didn't report the file's size, so OpenPTP couldn't check that the copy is complete.";

/// Why a copy was thrown away: the disk gave back something else than the camera sent.
const COPY_DIFFERS: &str = "The copy didn't match the photo when OpenPTP read it back from the disk, so it was discarded. The photo is still on the camera. The destination disk may be failing.";
/// Why a Move kept the camera's file although the folder has one that looked the same.
const KEPT_EXISTING_DIFFERS: &str = "The same file is already on the computer, but it didn't match when OpenPTP read it back from the disk, so this one was kept on the camera. The destination disk may be failing.";

/// How much of each end of a camera file is compared with an earlier import before the file is
/// skipped without downloading: the head holds the EXIF block (camera serial, capture time,
/// embedded preview), the tail the end of the picture data.
const END_CHECK_BYTES: u64 = 64 * 1024;

/// Ranged reads stop at the 4 GiB mark, as download windows do: GetPartialObject's 32-bit
/// offset can't name what lies past it.
const OFFSET32_END: u64 = 1 << 32;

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
                match err.kind {
                    ErrorKind::Disconnected | ErrorKind::NotConnected => job.disconnected = true,
                    ErrorKind::DiskFull => job.disk_full = true,
                    _ => {}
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
/// changed since listed, disconnected). Forgets cache entries of deleted files.
///
/// A file the catalogue lists as protected fails with `WriteProtected` without the camera
/// being asked: not every device enforces its own protect flag over USB. A file whose name,
/// size or capture time on the camera no longer match its entry fails and stays
/// (`Camera::delete`). A file that is already gone from the camera counts as deleted. Once
/// the camera says it can't delete over
/// USB, or is disconnected, the remaining files fail with that reason without asking it
/// again. A file listed twice is deleted once.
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
        if file.protected {
            debug!(file = %file.filename, "protected; not asking the camera to delete it");
            outcome.failed.push(failure(file, &protected(file)));
            continue;
        }
        match cam.delete(file).await {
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

/// Why nothing is deleted from a camera that can't delete over USB: a Delete fails with it,
/// and a Move copies each file and keeps it on the camera with it as the reason.
pub fn camera_cant_delete() -> CoreError {
    CoreError::unsupported(CANT_DELETE)
        .with_detail("DeleteObject (0x100B) isn't among the camera's supported operations")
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

/// What a Move on a camera that can't delete says about a file the computer already has.
fn already_here(reason: &CoreError) -> String {
    format!("This file is already on the computer. {}", reason.message)
}

/// How much the ranged read at `at` asks for when `left` bytes are still wanted: never past the
/// 4 GiB mark ([`OFFSET32_END`]), and no more than one read can ask for.
fn read_len(at: u64, left: u64) -> u32 {
    let left = match OFFSET32_END.checked_sub(at) {
        Some(to_mark) if to_mark > 0 => left.min(to_mark),
        _ => left,
    };
    u32::try_from(left).unwrap_or(u32::MAX)
}

/// What a Copy says about a file it saved as `saved_as`: that its end couldn't be checked,
/// which matters most, else that it has a numbered name because a different file with its
/// name and size was already there. The numbered name shows in the saved path either way.
fn copy_note(end: &EndCheck, passed_differing: bool, saved_as: &str) -> Option<String> {
    if matches!(end, EndCheck::Unconfirmed(_)) {
        return Some(COPY_NOT_CHECKED.to_string());
    }
    passed_differing.then(|| {
        format!(
            "A different file with the same name and size is already there, so this one was saved as {saved_as}."
        )
    })
}

/// Why a protected file isn't deleted: the catalogue says so, so the camera isn't asked.
fn protected(file: &CameraFile) -> CoreError {
    CoreError::new(ErrorKind::WriteProtected, WRITE_PROTECTED).with_detail(format!(
        "{} is protected on the camera (ProtectionStatus), so OpenPTP didn't ask the camera to delete it",
        file.filename
    ))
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
    /// The computer has a complete copy of the file, as far as the job can tell.
    on_computer: bool,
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
            on_computer: true,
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
            on_computer: true,
        }
    }

    /// The copy on the computer can't be vouched for.
    fn unsure(self) -> Done {
        Done {
            on_computer: false,
            ..self
        }
    }
}

enum Deletion {
    Deleted,
    /// Still on the camera; what the job reports for the file.
    Kept(CoreError),
}

/// A camera file on the computer's disk, not yet under its final name.
struct Fetched {
    part: TempPath,
    len: u64,
    /// Of the bytes the camera sent.
    checksum: Checksum,
}

/// How sure the job is that a copy has all of the camera's file.
#[derive(Debug, Clone, PartialEq, Eq)]
enum EndCheck {
    /// The camera reported the file's size and the copy has exactly that many bytes.
    Sized,
    /// The camera reported no size, but a ranged read just past the copy's end came back
    /// empty.
    Confirmed,
    /// The camera reported no size and the end couldn't be confirmed; why, for the detail.
    Unconfirmed(String),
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
    /// Set once a file didn't fit on the disk: from then on the room left is checked first.
    disk_full: bool,
    /// The files this job saved, which `Overwrite` must never replace.
    placements: Placements,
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
            disk_full: false,
            placements: Placements::new(),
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
                self.no_deletes = Some(camera_cant_delete());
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

        // Nothing to download for a file saved here before: Copy has nothing to add, and a Move
        // that can't delete has nothing to compare for.
        if self.mode == TransferMode::Copy || self.no_deletes.is_some() {
            if let Some(existing) = self.imported_before(file, &dir, &name).await? {
                return Ok(match &self.no_deletes {
                    Some(reason) if self.mode == TransferMode::Move => {
                        Done::skipped(existing, Some(already_here(reason)))
                    }
                    _ => Done::skipped(existing, None),
                });
            }
        }

        self.check_room_left(file, &dir).await?;
        let Fetched {
            part,
            len,
            checksum,
        } = self.fetch(file, &dir, &name).await?;
        let end = self.check_end(file, len).await?;
        let settled = {
            let part_path = part.path().to_path_buf();
            let (dir, name, policy) = (dir.clone(), name.clone(), self.policy);
            let job = self.placements.job();
            blocking(move || local::settle(&part_path, &dir, &name, len, policy, &created, job))
                .await?
        }
        .map_err(|err| fsutil::local_error(LocalOp::Write, &dir, &err))?;

        match settled {
            Settled::Identical(existing) => {
                drop(part);
                match (self.mode, &self.no_deletes) {
                    (TransferMode::Copy, _) => Ok(Done::skipped(existing, None)),
                    (TransferMode::Move, Some(reason)) => {
                        Ok(Done::skipped(existing, Some(already_here(reason))))
                    }
                    (TransferMode::Move, None) => {
                        // This file is the one that stays, so it is the one to check.
                        if let Some(problem) =
                            self.existing_differs(file, &existing, checksum).await?
                        {
                            return Ok(Done::not_deleted(existing, problem, 0).unsure());
                        }
                        Ok(self.delete_after_copy(file, existing, 0, &end).await)
                    }
                }
            }
            Settled::Placed {
                path,
                passed_differing,
            } => {
                part.disarm();
                debug!(file = %file.filename, path = %path.display(), "saved");
                let saved_as = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                if self.mode == TransferMode::Copy {
                    if let EndCheck::Unconfirmed(why) = &end {
                        warn!(file = %file.filename, why = %why, "copied, but the end couldn't be checked");
                    }
                    let message = copy_note(&end, passed_differing, &saved_as);
                    return Ok(Done {
                        status: FileStatus::Copied,
                        path: Some(path),
                        message,
                        problem: None,
                        written: len,
                        removed: false,
                        on_computer: !matches!(end, EndCheck::Unconfirmed(_)),
                    });
                }
                if passed_differing {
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
                    return Ok(Done::not_deleted(path, problem, len));
                }
                Ok(self.delete_after_copy(file, path, len, &end).await)
            }
        }
    }

    /// The copy of `file` an earlier import saved in `dir`, for `SkipIdentical` and a camera
    /// that reported the file's exact size: a same-named file of that size with the capture
    /// time as its mtime (`local::earlier_imports`) that also starts and ends with the camera
    /// file's bytes (`camera_ends`). `None` has the file downloaded and compared whole, which
    /// is also what a camera that can't read part of a file gets.
    async fn imported_before(
        &self,
        file: &CameraFile,
        dir: &Path,
        name: &str,
    ) -> CoreResult<Option<PathBuf>> {
        if self.policy != ConflictPolicy::SkipIdentical {
            return Ok(None);
        }
        let Some(size) = file.exact_size() else {
            return Ok(None);
        };
        let capture = fsutil::capture_time(file);
        let candidates = {
            let (in_dir, named) = (dir.to_path_buf(), name.to_owned());
            blocking(move || local::earlier_imports(&in_dir, &named, size, capture))
                .await?
                .map_err(|err| fsutil::local_error(LocalOp::Write, dir, &err))?
        };
        if candidates.is_empty() {
            return Ok(None);
        }
        let Some(ends) = self.camera_ends(file, size).await? else {
            return Ok(None);
        };
        let found = blocking(move || local::matching_import(&candidates, &ends))
            .await?
            .map_err(|err| fsutil::local_error(LocalOp::Read, dir, &err))?;
        if found.is_none() {
            debug!(file = %file.filename, "an earlier import with this name, size and time holds another photo");
        }
        Ok(found)
    }

    /// The first and last `END_CHECK_BYTES` of `file` (all of it, when it is that short), read
    /// from the camera. `None` when the camera can't read part of a file or doesn't give those
    /// bytes, so the file is downloaded and compared whole.
    async fn camera_ends(&self, file: &CameraFile, size: u64) -> CoreResult<Option<local::Ends>> {
        let head_len = size.min(END_CHECK_BYTES);
        let tail_len = (size - head_len).min(END_CHECK_BYTES);
        let Some(head) = self.read_exactly(file, 0, head_len).await? else {
            return Ok(None);
        };
        let Some(tail) = self.read_exactly(file, size - tail_len, tail_len).await? else {
            return Ok(None);
        };
        Ok(Some(local::Ends { size, head, tail }))
    }

    /// `len` bytes of `file` from `offset`, in as many ranged reads as the camera needs, since
    /// it may answer with less than was asked. `None` when it has fewer bytes there or fails a
    /// read (it can't read part of a file, say); a disconnect is an error.
    async fn read_exactly(
        &self,
        file: &CameraFile,
        offset: u64,
        len: u64,
    ) -> CoreResult<Option<Vec<u8>>> {
        let mut bytes = Vec::with_capacity(usize::try_from(len).unwrap_or(0));
        while (bytes.len() as u64) < len {
            let at = offset + bytes.len() as u64;
            let want = read_len(at, len - bytes.len() as u64);
            match self.cam.read_range(file.handle, at, want).await {
                Ok(chunk) if chunk.is_empty() => return Ok(None),
                Ok(chunk) => bytes.extend_from_slice(&chunk[..chunk.len().min(want as usize)]),
                Err(err)
                    if matches!(err.kind, ErrorKind::Disconnected | ErrorKind::NotConnected) =>
                {
                    return Err(err)
                }
                Err(err) => {
                    debug!(file = %file.filename, error = %err, detail = ?err.detail, "couldn't read part of the file to compare it; downloading it");
                    return Ok(None);
                }
            }
        }
        Ok(Some(bytes))
    }

    /// For a file the camera gave no size for, whether the `len` bytes that arrived are all of
    /// it: a ranged read just past them must come back empty. A read that returns more means
    /// the copy is short, which fails the file.
    async fn check_end(&self, file: &CameraFile, len: u64) -> CoreResult<EndCheck> {
        if file.exact_size().is_some() {
            return Ok(EndCheck::Sized);
        }
        match self.cam.read_range(file.handle, len, 1).await {
            Ok(more) if more.is_empty() => {
                debug!(file = %file.filename, len, "the camera confirmed the end of the file");
                Ok(EndCheck::Confirmed)
            }
            Ok(_) => Err(CoreError::new(
                ErrorKind::Protocol,
                "The camera stopped sending the file before the end.",
            )
            .with_detail(format!(
                "{}: {len} bytes arrived, but the camera has more after them",
                file.filename
            ))),
            Err(err) if matches!(err.kind, ErrorKind::Disconnected | ErrorKind::NotConnected) => {
                Err(err)
            }
            Err(err) => {
                debug!(file = %file.filename, error = %err, "couldn't confirm the end of the file");
                let why = err.detail.unwrap_or(err.message);
                Ok(EndCheck::Unconfirmed(format!(
                    "{}: ObjectInfo gave no exact size and reading past the {len} bytes that arrived failed ({why})",
                    file.filename
                )))
            }
        }
    }

    /// Whether the job goes on to delete `file` from the camera, so its copy has to be right.
    fn will_delete(&self, file: &CameraFile) -> bool {
        self.mode == TransferMode::Move && self.no_deletes.is_none() && !file.protected
    }

    /// Whether the disk gives back at `path` exactly what the camera sent.
    async fn reads_back(&self, path: &Path, sent: Checksum) -> CoreResult<bool> {
        let (at, cancel) = (path.to_path_buf(), self.cancel.clone());
        let on_disk = blocking(move || fsutil::read_back(&at, &cancel))
            .await?
            .map_err(|err| fsutil::local_error(LocalOp::Read, path, &err))?
            .ok_or_else(CoreError::cancelled)?;
        if on_disk != sent {
            warn!(path = %path.display(), %sent, %on_disk, "the disk gave back something else than the camera sent");
        }
        Ok(on_disk == sent)
    }

    /// Why the file already at `existing`, whose bytes looked the same as `file`'s, can't stand
    /// in for the camera's: the disk doesn't give it back intact. `None` when it does, or when
    /// the camera's file stays anyway.
    async fn existing_differs(
        &self,
        file: &CameraFile,
        existing: &Path,
        sent: Checksum,
    ) -> CoreResult<Option<CoreError>> {
        if !self.will_delete(file) {
            return Ok(None);
        }
        match self.reads_back(existing, sent).await {
            Ok(true) => Ok(None),
            Ok(false) => Ok(Some(
                CoreError::new(ErrorKind::Io, KEPT_EXISTING_DIFFERS)
                    .with_detail(format!("{}: checksum mismatch", existing.display())),
            )),
            Err(err) if err.is_cancelled() => Err(err),
            Err(err) => Ok(Some(
                CoreError::new(ErrorKind::Io, KEPT_EXISTING_DIFFERS)
                    .with_detail(err.detail.unwrap_or(err.message)),
            )),
        }
    }

    /// After the disk has filled up once: whether it has room for `file`, before the camera is
    /// asked to send it.
    async fn check_room_left(&self, file: &CameraFile, dir: &Path) -> CoreResult<()> {
        if !self.disk_full {
            return Ok(());
        }
        let at = dir.to_path_buf();
        match blocking(move || fsutil::free_space(&at)).await? {
            Some(free) if free < file.size => Err(room::disk_full(dir, file.size, free)),
            _ => Ok(()),
        }
    }

    /// The file's bytes in a part file in `dir`, complete, flushed and size-checked, with
    /// the capture time as mtime: copied from the cached original when this connection
    /// downloaded it, else downloaded. When the camera's file is deleted afterwards, the part
    /// file has also been read back from the disk and matches what the camera sent.
    async fn fetch(&mut self, file: &CameraFile, dir: &Path, name: &str) -> CoreResult<Fetched> {
        let mtime = fsutil::capture_time(file);
        if let Some(cached) = self.copy_cached(file, dir, name, mtime).await? {
            if !self.will_delete(file)
                || self.reads_back(cached.part.path(), cached.checksum).await?
            {
                return Ok(cached);
            }
            warn!(file = %file.filename, "the cached copy isn't what the camera sent; downloading again");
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
        let written = match (downloaded, finished) {
            (Err(err), _) if err.is_cancelled() => return Err(err),
            (_, Err(err)) => return Err(fsutil::local_error(LocalOp::Write, part.path(), &err)),
            (Err(err), Ok(_)) => return Err(err),
            (Ok(delivered), Ok(written)) => {
                media::check_download_size(file, delivered, written.len)?;
                written
            }
        };
        let (len, checksum) = (written.len, written.checksum);
        let part_path = part.path().to_path_buf();
        let on_disk = blocking(move || local::finish_part(&written.file, &part_path, mtime))
            .await?
            .map_err(|err| fsutil::local_error(LocalOp::Write, part.path(), &err))?;
        if on_disk != len {
            return Err(size_mismatch(file, on_disk, len));
        }
        if self.will_delete(file) && !self.reads_back(part.path(), checksum).await? {
            return Err(CoreError::new(ErrorKind::Io, COPY_DIFFERS)
                .with_detail(format!("{}: checksum mismatch", file.filename)));
        }
        Ok(Fetched {
            part,
            len,
            checksum,
        })
    }

    /// A part file made from the cached original, when this connection downloaded the whole
    /// file into the cache. A copy cached in an earlier session is never used: it can be
    /// another photo that had the same handle, name and size.
    async fn copy_cached(
        &mut self,
        file: &CameraFile,
        dir: &Path,
        name: &str,
        mtime: Option<std::time::SystemTime>,
    ) -> CoreResult<Option<Fetched>> {
        let Some(size) = file.exact_size() else {
            return Ok(None);
        };
        let Some((cached, checksum)) = self.media.checked_original(&self.camera_key, file).await
        else {
            return Ok(None);
        };
        let (part, out) = create_part(dir, name).await?;
        let part_path = part.path().to_path_buf();
        let from = cached.clone();
        match blocking(move || local::copy_into_part(&from, out, &part_path, mtime)).await? {
            Ok(len) if len == size => {
                debug!(file = %file.filename, "copied from the cache instead of the camera");
                self.progress.report(&self.emit, size);
                Ok(Some(Fetched {
                    part,
                    len,
                    checksum,
                }))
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

    async fn delete_after_copy(
        &mut self,
        file: &CameraFile,
        path: PathBuf,
        written: u64,
        end: &EndCheck,
    ) -> Done {
        match self.delete_from_camera(file, end).await {
            Deletion::Deleted => Done {
                status: FileStatus::Moved,
                path: Some(path),
                message: None,
                problem: None,
                written,
                removed: true,
                on_computer: true,
            },
            Deletion::Kept(problem) => {
                let kept = Done::not_deleted(path, problem, written);
                match end {
                    EndCheck::Unconfirmed(_) => kept.unsure(),
                    EndCheck::Sized | EndCheck::Confirmed => kept,
                }
            }
        }
    }

    /// Only called once the computer's copy is in place, complete and flushed. Keeps the
    /// camera copy without asking the camera when it can't delete, when the file is
    /// protected, or when the copy couldn't be checked against a size (`end`).
    async fn delete_from_camera(&mut self, file: &CameraFile, end: &EndCheck) -> Deletion {
        if let Some(reason) = &self.no_deletes {
            return Deletion::Kept(not_deleted(reason));
        }
        if file.protected {
            debug!(file = %file.filename, "protected; keeping it on the camera");
            let reason = protected(file);
            let mut kept = CoreError::new(ErrorKind::WriteProtected, KEPT_PROTECTED);
            kept.detail = reason.detail;
            return Deletion::Kept(kept);
        }
        if let EndCheck::Unconfirmed(why) = end {
            warn!(file = %file.filename, why = %why, "copied, but the end couldn't be checked; keeping it on the camera");
            return Deletion::Kept(
                CoreError::new(ErrorKind::Protocol, KEPT_NO_SIZE).with_detail(why.clone()),
            );
        }
        match self.cam.delete(file).await {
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
                Deletion::Kept(not_deleted(&err))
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
            on_computer: done.on_computer,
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
                on_computer: false,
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

fn size_mismatch(file: &CameraFile, on_disk: u64, expected: u64) -> CoreError {
    CoreError::new(
        ErrorKind::Io,
        "The copy on the computer came out the wrong size, so it was discarded.",
    )
    .with_detail(format!(
        "{}: {on_disk} bytes on disk, expected {expected}",
        file.filename
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranged_reads_never_cross_the_4_gib_mark() {
        let mark = OFFSET32_END;
        assert_eq!(read_len(0, 65_536), 65_536);
        // A file just over 4 GiB: its last 64 KiB are read up to the mark, then past it.
        assert_eq!(read_len(mark - 100, 65_536), 100);
        assert_eq!(read_len(mark, 65_436), 65_436);
        assert_eq!(read_len(mark + 1, 10), 10);
        assert_eq!(read_len(mark - 65_536, 65_536), 65_536);
        assert_eq!(read_len(5 * mark, u64::MAX), u32::MAX);
    }

    #[test]
    fn a_copys_note() {
        let unconfirmed = EndCheck::Unconfirmed("MVI_0001.MOV: no size".into());
        assert_eq!(copy_note(&EndCheck::Sized, false, "A.JPG"), None);
        assert_eq!(copy_note(&EndCheck::Confirmed, false, "A.JPG"), None);
        let renamed = copy_note(&EndCheck::Sized, true, "A-1.JPG").unwrap();
        assert!(renamed.ends_with("saved as A-1.JPG."), "{renamed}");
        // An unchecked end matters more; the numbered name shows in the path.
        for passed_differing in [false, true] {
            assert_eq!(
                copy_note(&unconfirmed, passed_differing, "A-1.JPG").as_deref(),
                Some(COPY_NOT_CHECKED)
            );
        }
        for note in [COPY_NOT_CHECKED, KEPT_NO_SIZE, renamed.as_str()] {
            assert!(!note.contains('\u{2014}'), "{note}");
        }
    }

    #[test]
    fn the_error_for_a_camera_that_cant_delete() {
        assert_eq!(
            camera_cant_delete(),
            CoreError {
                kind: ErrorKind::Unsupported,
                message: "This camera doesn't allow deleting files over USB.".into(),
                detail: Some(
                    "DeleteObject (0x100B) isn't among the camera's supported operations".into()
                ),
            }
        );
    }
}
