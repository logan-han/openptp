//! Running one copy or move job to the end, whatever happens inside it.
//!
//! The UI waits for a `Finished` event, and the file index must lose every file that was moved
//! off the camera. Both must hold even if the transfer code panics, so the events are watched
//! on their way out and a panicked job ends with an outcome rebuilt from them.

use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex, PoisonError};

use openptp_core::camera::Camera;
use openptp_core::history::CopyHistory;
use openptp_core::media::MediaService;
use openptp_core::model::{
    CameraFile, FileFailure, FileStatus, TransferEvent, TransferMode, TransferOutcome,
    TransferRequest,
};
use openptp_core::transfer::{self, EmitFn};
use openptp_core::{CancelToken, ErrorKind};
use tracing::{error, info};

use crate::panic_guard::catch_panic;

/// Given to every file the job never got to after an internal error.
const NOT_TRANSFERRED: &str =
    "OpenPTP ran into an internal problem and stopped before getting to this file.";
/// Given to a failed file whose `FileDone` event carried no message.
const FAILED: &str = "This file couldn't be copied.";
/// Given to a file copied but left on the camera whose `FileDone` event carried no message.
const NOT_DELETED: &str = "Copied, but the camera didn't delete it.";

/// An emitter that adds each of `files` to the history of the camera `camera_key` once the
/// computer has it, before passing the event on. Every file is remembered as it is done, so a job
/// that never ends still leaves the ones it copied marked.
pub(super) fn remembering(
    history: Arc<CopyHistory>,
    camera_key: String,
    files: &[CameraFile],
    emit: EmitFn,
) -> EmitFn {
    let files: HashMap<u32, CameraFile> = files.iter().map(|f| (f.handle, f.clone())).collect();
    Arc::new(move |event: TransferEvent| {
        if let TransferEvent::FileDone {
            handle,
            on_computer: true,
            ..
        } = &event
        {
            if let Some(file) = files.get(handle) {
                history.add(&camera_key, file);
            }
        }
        emit(event);
    })
}

/// Run the transfer and return its outcome. `emit` sees every event, ending with exactly one
/// `Finished`.
pub(super) async fn run(
    camera: Arc<dyn Camera>,
    media: Arc<MediaService>,
    files: Vec<CameraFile>,
    request: TransferRequest,
    job_id: String,
    cancel: CancelToken,
    emit: EmitFn,
) -> TransferOutcome {
    let job = JobInfo {
        job_id: job_id.clone(),
        mode: request.mode,
        destination_dir: request.destination_dir.clone(),
        files: files.clone(),
    };
    supervise(job, emit, move |watched| {
        transfer::run_transfer(camera, media, files, request, job_id, cancel, watched)
    })
    .await
}

/// What a job was asked to do, for its log lines and for an outcome after a panic.
struct JobInfo {
    job_id: String,
    mode: TransferMode,
    destination_dir: String,
    files: Vec<CameraFile>,
}

/// Run the transfer `start` returns, given an emitter that records events on their way to
/// `emit`.
async fn supervise<F, Fut>(job: JobInfo, emit: EmitFn, start: F) -> TransferOutcome
where
    F: FnOnce(EmitFn) -> Fut,
    Fut: Future<Output = TransferOutcome>,
{
    let recorder = Arc::new(Recorder::default());
    let watched: EmitFn = {
        let recorder = Arc::clone(&recorder);
        let emit = Arc::clone(&emit);
        Arc::new(move |event: TransferEvent| {
            recorder.observe(&event);
            emit(event);
        })
    };
    info!(
        job = %job.job_id,
        mode = ?job.mode,
        files = job.files.len(),
        destination = %job.destination_dir,
        "transfer started"
    );
    match catch_panic(start(watched)).await {
        Ok(outcome) => {
            info!(
                job = %job.job_id,
                copied = outcome.copied,
                moved = outcome.moved,
                skipped = outcome.skipped,
                not_deleted = outcome.not_deleted,
                failed = outcome.failed,
                cancelled = outcome.cancelled,
                bytes = outcome.bytes_transferred,
                "transfer finished"
            );
            outcome
        }
        Err(message) => {
            error!(job = %job.job_id, %message, "the transfer stopped with an internal error");
            let seen = recorder.take();
            if let Some(outcome) = seen.finished {
                // The UI already has its Finished event.
                return outcome;
            }
            let outcome = outcome_after_panic(&job, &seen, &message);
            emit(TransferEvent::Finished {
                job_id: job.job_id,
                outcome: outcome.clone(),
            });
            outcome
        }
    }
}

/// What the job reported before it stopped.
#[derive(Debug, Default)]
struct Seen {
    done: HashMap<u32, Done>,
    bytes_done: u64,
    finished: Option<TransferOutcome>,
}

#[derive(Debug, Clone)]
struct Done {
    status: FileStatus,
    path: Option<String>,
    message: Option<String>,
}

#[derive(Debug, Default)]
struct Recorder {
    seen: Mutex<Seen>,
}

impl Recorder {
    fn observe(&self, event: &TransferEvent) {
        let mut seen = self.seen.lock().unwrap_or_else(PoisonError::into_inner);
        match event {
            TransferEvent::Started { .. } => {}
            TransferEvent::Progress { bytes_done, .. } => {
                seen.bytes_done = seen.bytes_done.max(*bytes_done);
            }
            TransferEvent::FileDone {
                handle,
                status,
                path,
                message,
                ..
            } => {
                seen.done.insert(
                    *handle,
                    Done {
                        status: *status,
                        path: path.clone(),
                        message: message.clone(),
                    },
                );
            }
            TransferEvent::Finished { outcome, .. } => seen.finished = Some(outcome.clone()),
        }
    }

    fn take(&self) -> Seen {
        std::mem::take(&mut *self.seen.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

/// The outcome of a job that died with `panic`: files it reported keep their status (moved
/// files are gone from the camera whatever happened next), the rest count as failed. Events
/// carry no error kind, so the failures rebuilt from them are `Internal`.
fn outcome_after_panic(job: &JobInfo, seen: &Seen, panic: &str) -> TransferOutcome {
    let mut outcome = TransferOutcome {
        job_id: job.job_id.clone(),
        mode: job.mode,
        copied: 0,
        moved: 0,
        skipped: 0,
        not_deleted: 0,
        failed: 0,
        bytes_transferred: seen.bytes_done,
        cancelled: false,
        destination_dir: job.destination_dir.clone(),
        failures: Vec::new(),
        removed_handles: Vec::new(),
        saved_paths: Vec::new(),
    };
    let failure = |file: &CameraFile, message: String, detail: Option<String>| FileFailure {
        handle: file.handle,
        filename: file.filename.clone(),
        kind: ErrorKind::Internal,
        message,
        detail,
    };
    for file in &job.files {
        let Some(done) = seen.done.get(&file.handle) else {
            outcome.failed += 1;
            outcome.failures.push(failure(
                file,
                NOT_TRANSFERRED.to_string(),
                Some(format!("The transfer panicked: {panic}")),
            ));
            continue;
        };
        let message = |fallback: &str| done.message.clone().unwrap_or_else(|| fallback.into());
        match done.status {
            FileStatus::Copied => outcome.copied += 1,
            FileStatus::Moved => {
                outcome.moved += 1;
                outcome.removed_handles.push(file.handle);
            }
            FileStatus::Skipped => outcome.skipped += 1,
            FileStatus::CopiedNotDeleted => {
                outcome.not_deleted += 1;
                outcome
                    .failures
                    .push(failure(file, message(NOT_DELETED), None));
            }
            FileStatus::Failed => {
                outcome.failed += 1;
                outcome.failures.push(failure(file, message(FAILED), None));
            }
        }
        if done.status != FileStatus::Failed {
            if let Some(path) = &done.path {
                outcome.saved_paths.push(path.clone());
            }
        }
    }
    outcome
}

#[cfg(test)]
mod tests {
    use openptp_core::model::FileFormat;

    use super::*;

    fn file(handle: u32) -> CameraFile {
        let filename = format!("IMG_{handle:04}.JPG");
        CameraFile {
            handle,
            storage_id: 0x0001_0001,
            parent: 0,
            folder: "DCIM/100MEDIA".into(),
            format: FileFormat::from_filename(&filename),
            filename,
            size: 1000,
            captured_at: None,
            modified_at: None,
            width: None,
            height: None,
            protected: false,
            has_thumbnail: false,
        }
    }

    fn job(mode: TransferMode, handles: impl IntoIterator<Item = u32>) -> JobInfo {
        JobInfo {
            job_id: "job-1".into(),
            mode,
            destination_dir: "/out".into(),
            files: handles.into_iter().map(file).collect(),
        }
    }

    fn file_done(
        handle: u32,
        status: FileStatus,
        saved: bool,
        message: Option<&str>,
    ) -> TransferEvent {
        TransferEvent::FileDone {
            job_id: "job-1".into(),
            handle,
            filename: format!("IMG_{handle:04}.JPG"),
            status,
            path: saved.then(|| format!("/out/IMG_{handle:04}.JPG")),
            message: message.map(str::to_string),
            on_computer: saved,
        }
    }

    fn progress(bytes_done: u64) -> TransferEvent {
        TransferEvent::Progress {
            job_id: "job-1".into(),
            file_index: 5,
            file_count: 6,
            current_file: "IMG_0006.JPG".into(),
            bytes_done,
            bytes_total: 6000,
            file_bytes_done: 500,
            file_bytes_total: 1000,
        }
    }

    fn collector() -> (EmitFn, Arc<Mutex<Vec<TransferEvent>>>) {
        let events = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&events);
        let emit: EmitFn = Arc::new(move |event| sink.lock().unwrap().push(event));
        (emit, events)
    }

    fn finished_outcomes(events: &[TransferEvent]) -> Vec<TransferOutcome> {
        events
            .iter()
            .filter_map(|event| match event {
                TransferEvent::Finished { outcome, .. } => Some(outcome.clone()),
                _ => None,
            })
            .collect()
    }

    #[tokio::test]
    async fn remembers_each_file_the_computer_has_as_it_is_done() {
        let tmp = tempfile::tempdir().unwrap();
        let history = Arc::new(CopyHistory::new(tmp.path().into()));
        let files: Vec<CameraFile> = (1..=3)
            .map(|handle| CameraFile {
                captured_at: Some("2026-11-04T10:15:30".into()),
                ..file(handle)
            })
            .collect();
        let (emit, events) = collector();
        let emit = remembering(Arc::clone(&history), "camera".into(), &files, emit);
        emit(progress(500));
        emit(file_done(1, FileStatus::Copied, true, None));
        emit(file_done(2, FileStatus::Failed, false, None));
        assert_eq!(history.copied("camera", &files), [1]);
        emit(file_done(3, FileStatus::Skipped, true, None));
        assert_eq!(history.copied("camera", &files), [1, 3]);
        assert_eq!(events.lock().unwrap().len(), 4, "every event goes on");
    }

    #[test]
    fn rebuilds_the_outcome_from_the_events_seen() {
        let recorder = Recorder::default();
        recorder.observe(&TransferEvent::Started {
            job_id: "job-1".into(),
            file_count: 6,
            bytes_total: 6000,
        });
        recorder.observe(&file_done(1, FileStatus::Moved, true, None));
        recorder.observe(&file_done(2, FileStatus::Copied, true, None));
        recorder.observe(&file_done(3, FileStatus::Skipped, true, None));
        recorder.observe(&file_done(
            4,
            FileStatus::CopiedNotDeleted,
            true,
            Some("This file is protected on the camera."),
        ));
        recorder.observe(&file_done(5, FileStatus::Failed, false, None));
        recorder.observe(&progress(4500));
        recorder.observe(&progress(4000));
        let seen = recorder.take();
        assert!(seen.finished.is_none());

        let outcome = outcome_after_panic(&job(TransferMode::Move, 1..=6), &seen, "a bug");
        assert_eq!(
            (
                outcome.copied,
                outcome.moved,
                outcome.skipped,
                outcome.not_deleted,
                outcome.failed
            ),
            (1, 1, 1, 1, 2)
        );
        assert_eq!(outcome.removed_handles, [1]);
        assert_eq!(
            outcome.saved_paths,
            [
                "/out/IMG_0001.JPG",
                "/out/IMG_0002.JPG",
                "/out/IMG_0003.JPG",
                "/out/IMG_0004.JPG"
            ]
        );
        assert_eq!(outcome.bytes_transferred, 4500, "the most reported");
        assert!(!outcome.cancelled);
        assert_eq!(outcome.destination_dir, "/out");
        assert_eq!(outcome.mode, TransferMode::Move);
        let failures: Vec<(u32, &str, &str)> = outcome
            .failures
            .iter()
            .map(|f| (f.handle, f.filename.as_str(), f.message.as_str()))
            .collect();
        assert_eq!(
            failures,
            [
                (4, "IMG_0004.JPG", "This file is protected on the camera."),
                (5, "IMG_0005.JPG", FAILED),
                (6, "IMG_0006.JPG", NOT_TRANSFERRED)
            ]
        );
        assert!(outcome
            .failures
            .iter()
            .all(|f| f.kind == ErrorKind::Internal));
        assert_eq!(
            outcome.failures[2].detail.as_deref(),
            Some("The transfer panicked: a bug")
        );
    }

    #[tokio::test]
    async fn a_normal_outcome_passes_through() {
        let (emit, events) = collector();
        let expected = outcome_after_panic(&job(TransferMode::Copy, []), &Seen::default(), "");
        let returned = expected.clone();
        let outcome = supervise(job(TransferMode::Copy, []), emit, |watched| async move {
            watched(TransferEvent::Finished {
                job_id: "job-1".into(),
                outcome: returned.clone(),
            });
            returned
        })
        .await;
        assert_eq!(outcome, expected);
        assert_eq!(finished_outcomes(&events.lock().unwrap()), [expected]);
    }

    #[tokio::test]
    async fn a_panicking_transfer_still_finishes() {
        let (emit, events) = collector();
        let outcome = supervise(
            job(TransferMode::Move, [7, 8, 9]),
            emit,
            |watched| async move {
                watched(file_done(7, FileStatus::Moved, true, None));
                watched(progress(1000));
                panic!("bug in the transfer");
            },
        )
        .await;
        assert_eq!((outcome.moved, outcome.failed), (1, 2));
        assert_eq!(outcome.removed_handles, [7]);
        let events = events.lock().unwrap();
        assert_eq!(
            events.len(),
            3,
            "FileDone, Progress, then the rebuilt Finished"
        );
        assert_eq!(finished_outcomes(&events), [outcome]);
    }

    #[tokio::test]
    async fn a_panic_after_finished_sends_nothing_more() {
        let (emit, events) = collector();
        let reported = outcome_after_panic(&job(TransferMode::Copy, [1]), &Seen::default(), "");
        let sent = reported.clone();
        let outcome = supervise(job(TransferMode::Copy, [1]), emit, |watched| async move {
            watched(TransferEvent::Finished {
                job_id: "job-1".into(),
                outcome: sent,
            });
            panic!("bug after finishing");
        })
        .await;
        assert_eq!(outcome, reported);
        assert_eq!(finished_outcomes(&events.lock().unwrap()).len(), 1);
    }
}
