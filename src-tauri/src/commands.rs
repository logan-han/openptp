//! Tauri commands. Names and argument names are the frontend contract (`src/lib/backend/tauri.ts`):
//! Tauri exposes snake_case arguments as camelCase to JavaScript (`release_system_hold` ->
//! `releaseSystemHold`, `on_progress` -> `onProgress`). Errors are `CoreError`, serialised as
//! `{ kind, message, detail }`.
//!
//! Each command only adapts Tauri types (channels, the app handle) and calls into
//! [`AppState`]. A panic inside a command becomes an `internal` error instead of a promise
//! that never settles.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use openptp_core::model::{
    CameraDetails, CameraSummary, Catalog, CatalogProgress, CropRequest, CropResult, DeleteOutcome,
    Diagnostics, FileFormat, ItemMetadata, ReleaseReport, TransferEvent, TransferRequest,
};
use openptp_core::settings::Settings;
use openptp_core::transfer::EmitFn;
use openptp_core::{CoreError, ErrorKind};
use serde::Serialize;
use tauri::ipc::Channel;
use tauri::{AppHandle, State};
use tauri_plugin_opener::OpenerExt;
use tracing::{error, info};

use crate::panic_guard::catch_panic;
use crate::state::{self, run_blocking, AppState};
use crate::throttle::{ProgressThrottle, PROGRESS_INTERVAL};

type CmdResult<T> = Result<T, CoreError>;

/// Real cameras currently plugged in (the demo camera is not listed; the UI offers it apart).
#[tauri::command]
pub async fn list_cameras(state: State<'_, AppState>) -> CmdResult<Vec<CameraSummary>> {
    guarded("list_cameras", state.list_cameras()).await
}

/// Connect (closing any current connection first). `id` is `CameraSummary::id` or "demo".
/// `release_system_hold` (or the auto-release setting) lets OpenPTP stop whatever system service
/// holds the camera.
#[tauri::command]
pub async fn connect_camera(
    state: State<'_, AppState>,
    id: String,
    release_system_hold: bool,
) -> CmdResult<CameraDetails> {
    guarded("connect_camera", state.connect(&id, release_system_hold)).await
}

/// Stop running transfers (at a chunk boundary) and close the camera. Fine to call when
/// nothing is connected.
#[tauri::command]
pub async fn disconnect_camera(state: State<'_, AppState>) -> CmdResult<()> {
    guarded("disconnect_camera", async {
        state.disconnect().await;
        Ok(())
    })
    .await
}

/// Fresh details (free space, battery) of the connected camera; `None` when disconnected.
#[tauri::command]
pub async fn camera_details(state: State<'_, AppState>) -> CmdResult<Option<CameraDetails>> {
    guarded("camera_details", state.camera_details()).await
}

/// Stop whatever system service holds cameras (macOS ptpcamerad, Linux gvfs).
#[tauri::command]
pub async fn release_system_hold() -> CmdResult<ReleaseReport> {
    guarded("release_system_hold", state::release_system_hold()).await
}

/// Enumerate `storage_ids` (all media storages when empty), build items with the current
/// pairing setting, remember the files for media URLs, and stream progress (at most ten
/// updates a second). `Catalog::storages` lists every storage on the camera.
#[tauri::command]
pub async fn load_catalog(
    state: State<'_, AppState>,
    storage_ids: Vec<u32>,
    on_progress: Channel<CatalogProgress>,
) -> CmdResult<Catalog> {
    let throttle = ProgressThrottle::new(PROGRESS_INTERVAL);
    let progress = move |update: CatalogProgress| {
        if throttle.admit(&update) {
            // The window may have reloaded meanwhile; the catalogue still loads.
            let _ = on_progress.send(update);
        }
    };
    guarded("load_catalog", state.load_catalog(&storage_ids, &progress)).await
}

#[tauri::command]
pub async fn item_metadata(state: State<'_, AppState>, handle: u32) -> CmdResult<ItemMetadata> {
    guarded("item_metadata", state.item_metadata(handle)).await
}

/// Start a copy/move job in the background; returns its job id immediately. Events stream on
/// `on_event` and end with `Finished`.
#[tauri::command]
pub async fn start_transfer(
    state: State<'_, AppState>,
    request: TransferRequest,
    on_event: Channel<TransferEvent>,
) -> CmdResult<String> {
    let emit: EmitFn = Arc::new(move |event: TransferEvent| {
        // A closed window doesn't stop the job; it just stops hearing about it.
        let _ = on_event.send(event);
    });
    guarded("start_transfer", state.start_transfer(request, emit)).await
}

/// Ask a transfer to stop after its current chunk. Unknown (finished) jobs are ignored.
#[tauri::command]
pub async fn cancel_transfer(state: State<'_, AppState>, job_id: String) -> CmdResult<()> {
    state.cancel_transfer(&job_id);
    Ok(())
}

#[tauri::command]
pub async fn delete_files(
    state: State<'_, AppState>,
    handles: Vec<u32>,
) -> CmdResult<DeleteOutcome> {
    guarded("delete_files", state.delete_files(&handles)).await
}

#[tauri::command]
pub async fn crop_and_save(
    state: State<'_, AppState>,
    request: CropRequest,
) -> CmdResult<CropResult> {
    guarded("crop_and_save", state.crop_and_save(request)).await
}

/// What [`open_original`] did with the file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OriginalOpened {
    /// The original in OpenPTP's cache.
    pub path: String,
    /// Shown in Finder or the file manager instead of opened.
    pub revealed: bool,
}

/// Download the original into the cache (if needed), then open it with the default app
/// (videos, RAW files). With `reveal`, or when it isn't a photo, RAW file or video
/// ([`opens_in_default_app`]), show it in Finder or the file manager instead.
#[tauri::command]
pub async fn open_original(
    app: AppHandle,
    state: State<'_, AppState>,
    handle: u32,
    reveal: bool,
) -> CmdResult<OriginalOpened> {
    guarded("open_original", async {
        let (file, path) = state.original(handle).await?;
        let shown = path.to_string_lossy().into_owned();
        if reveal || !opens_in_default_app(&file.filename, &path) {
            if !reveal {
                info!(file = %file.filename, "showing a file that isn't a photo or video instead of opening it");
            }
            let target = path.clone();
            let revealed = run_blocking(move || app.opener().reveal_item_in_dir(&target)).await?;
            revealed.map_err(|err| reveal_failed(&path, &err))?;
            return Ok(OriginalOpened {
                path: shown,
                revealed: true,
            });
        }
        let target = shown.clone();
        let opened = run_blocking(move || app.opener().open_path(target, None::<&str>)).await?;
        opened.map_err(|err| {
            CoreError::new(
                ErrorKind::Io,
                "Couldn't open the file with its default app.",
            )
            .with_detail(format!("{}: {err}", path.display()))
        })?;
        Ok(OriginalOpened {
            path: shown,
            revealed: false,
        })
    })
    .await
}

/// Whether the default app may open a camera file: a photo, RAW file or video by the extension
/// of its own name (never the format a PTP code claims), kept by the copy in the cache, whose
/// extension is what the system goes by. A device names its files, and anything else, such as
/// a Terminal settings file or a Java archive, could run code when opened.
fn opens_in_default_app(camera_name: &str, cached: &Path) -> bool {
    let media = |name: &str| {
        let format = FileFormat::from_filename(name);
        format.is_image() || format == FileFormat::Video
    };
    let cached_name = cached
        .file_name()
        .map(|name| name.to_string_lossy())
        .unwrap_or_default();
    media(camera_name)
        && media(&cached_name)
        && FileFormat::from_filename(camera_name) == FileFormat::from_filename(&cached_name)
}

/// Show a local file or folder in Finder / the file manager.
#[tauri::command]
pub async fn reveal_path(app: AppHandle, path: String) -> CmdResult<()> {
    guarded("reveal_path", async move {
        let target = existing_path(&path)?;
        let shown = target.clone();
        let revealed = run_blocking(move || app.opener().reveal_item_in_dir(&target)).await?;
        revealed.map_err(|err| reveal_failed(&shown, &err))
    })
    .await
}

#[tauri::command]
pub async fn get_settings(state: State<'_, AppState>) -> CmdResult<Settings> {
    Ok(state.settings())
}

/// Validate, persist and return the stored settings.
#[tauri::command]
pub async fn save_settings(state: State<'_, AppState>, settings: Settings) -> CmdResult<Settings> {
    guarded("save_settings", state.save_settings(settings)).await
}

#[tauri::command]
pub async fn diagnostics(app: AppHandle, state: State<'_, AppState>) -> CmdResult<Diagnostics> {
    let version = app.package_info().version.to_string();
    guarded("diagnostics", state.diagnostics(version)).await
}

/// Run a command body, turning a panic into an `internal` error.
async fn guarded<T>(
    command: &'static str,
    work: impl Future<Output = CmdResult<T>>,
) -> CmdResult<T> {
    catch_panic(work).await.unwrap_or_else(|message| {
        error!(command, %message, "a command panicked");
        Err(CoreError::internal(
            "Something went wrong inside OpenPTP. Try again, and restart OpenPTP if it keeps happening.",
        )
        .with_detail(format!("{command}: {message}")))
    })
}

/// A path from the UI that must exist on this computer.
fn existing_path(path: &str) -> CmdResult<PathBuf> {
    if path.trim().is_empty() {
        return Err(
            CoreError::invalid_input("There's nothing to show.").with_detail("The path is empty")
        );
    }
    let target = PathBuf::from(path);
    if !target.exists() {
        return Err(CoreError::new(
            ErrorKind::NotFound,
            "That file or folder isn't there any more.",
        )
        .with_detail(format!("{} doesn't exist", target.display())));
    }
    Ok(target)
}

fn reveal_failed(path: &Path, err: &tauri_plugin_opener::Error) -> CoreError {
    let detail = format!("{}: {err}", path.display());
    if let tauri_plugin_opener::Error::Io(io) = err {
        if io.kind() == std::io::ErrorKind::NotFound {
            return CoreError::new(
                ErrorKind::NotFound,
                "That file or folder isn't there any more.",
            )
            .with_detail(detail);
        }
    }
    let message = if cfg!(target_os = "macos") {
        "Couldn't show it in Finder."
    } else {
        "Couldn't show it in the file manager."
    };
    CoreError::new(ErrorKind::Io, message).with_detail(detail)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn guarded_passes_results_through() {
        assert_eq!(guarded("test", async { Ok(5) }).await, Ok(5));
        let err = CoreError::invalid_input("Nope.");
        assert_eq!(
            guarded::<()>("test", async { Err(err.clone()) }).await,
            Err(err)
        );
    }

    #[tokio::test]
    async fn guarded_turns_a_panic_into_an_internal_error() {
        let err = guarded::<u32>("load_catalog", async { panic!("index out of bounds") })
            .await
            .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Internal);
        assert!(err
            .message
            .starts_with("Something went wrong inside OpenPTP."));
        assert_eq!(
            err.detail.as_deref(),
            Some("load_catalog: index out of bounds")
        );
    }

    #[test]
    fn paths_to_reveal_must_exist() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            existing_path(&dir.path().to_string_lossy()).unwrap(),
            dir.path()
        );

        let empty = existing_path(" ").unwrap_err();
        assert_eq!(empty.kind, ErrorKind::InvalidInput);

        let missing = dir.path().join("gone.jpg");
        let err = existing_path(&missing.to_string_lossy()).unwrap_err();
        assert_eq!(err.kind, ErrorKind::NotFound);
        assert_eq!(err.message, "That file or folder isn't there any more.");
    }

    #[test]
    fn only_photos_raw_files_and_videos_open_in_the_default_app() {
        let cached = |name: &str| PathBuf::from(format!("/cache/media/cam/00010001/{name}"));
        for (name, copy) in [
            ("IMG_0001.JPG", "12-345-IMG_0001.JPG.orig.JPG"),
            ("IMG_0001.DNG", "13-345-IMG_0001.DNG.orig.DNG"),
            ("DSC00001.ARW", "13-345-DSC00001.ARW.orig.ARW"),
            ("IMG_0001.HEIC", "13-345-IMG_0001.HEIC.orig.HEIC"),
            ("MVI_0001.MOV", "14-345-MVI_0001.MOV.orig.MOV"),
            ("clip.mp4", "15-345-clip.mp4.orig.mp4"),
        ] {
            assert!(opens_in_default_app(name, &cached(copy)), "{name}");
        }
        for (name, copy) in [
            // Whatever format the camera's PTP code claims for them.
            ("notes.terminal", "16-345-notes.terminal.orig.terminal"),
            ("setup.jar", "17-345-setup.jar.orig.jar"),
            ("link.fileloc", "18-345-link.fileloc.orig.fileloc"),
            ("site.webloc", "19-345-site.webloc.orig.webloc"),
            ("run.command", "20-345-run.command.orig.command"),
            ("MEMO.WAV", "21-345-MEMO.WAV.orig.WAV"),
            ("README", "22-345-README.orig"),
            ("Photo.JPG.app", "23-345-Photo.JPG.app.orig.app"),
            // The cached copy is what gets opened, so its extension must agree.
            ("IMG_0001.JPG", "24-345-IMG_0001.JPG.orig"),
            ("IMG_0001.JPG", "25-345-IMG_0001.JPG.orig.terminal"),
            ("IMG_0001.JPG", "26-345-IMG_0001.JPG.orig.MOV"),
        ] {
            assert!(
                !opens_in_default_app(name, &cached(copy)),
                "{name} as {copy}"
            );
        }
    }

    #[test]
    fn the_open_result_is_camel_case() {
        let opened = OriginalOpened {
            path: "/cache/x.MOV".into(),
            revealed: true,
        };
        assert_eq!(
            serde_json::to_string(&opened).unwrap(),
            r#"{"path":"/cache/x.MOV","revealed":true}"#
        );
    }

    #[test]
    fn reveal_errors() {
        let path = Path::new("/tmp/x.jpg");
        let gone =
            tauri_plugin_opener::Error::Io(std::io::Error::from(std::io::ErrorKind::NotFound));
        assert_eq!(reveal_failed(path, &gone).kind, ErrorKind::NotFound);

        let other = tauri_plugin_opener::Error::UnsupportedPlatform;
        let err = reveal_failed(path, &other);
        assert_eq!(err.kind, ErrorKind::Io);
        assert!(err.message.starts_with("Couldn't show it in"));
        assert!(err.detail.unwrap().starts_with("/tmp/x.jpg: "));
    }
}
