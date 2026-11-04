//! Tauri commands. Names and argument names are the frontend contract (`src/lib/backend/tauri.ts`):
//! Tauri exposes snake_case arguments as camelCase to JavaScript (`release_system_hold` ->
//! `releaseSystemHold`, `on_progress` -> `onProgress`). Errors are `CoreError`, serialised as
//! `{ kind, message, detail }`.

use grab_core::model::{
    CameraDetails, CameraSummary, Catalog, CatalogProgress, CropRequest, CropResult, DeleteOutcome,
    Diagnostics, ItemMetadata, ReleaseReport, TransferEvent, TransferRequest,
};
use grab_core::settings::Settings;
use grab_core::CoreError;
use tauri::ipc::Channel;
use tauri::{AppHandle, State};

use crate::state::AppState;

type CmdResult<T> = Result<T, CoreError>;

/// Real cameras currently plugged in (the demo camera is not listed; the UI offers it apart).
#[tauri::command]
pub async fn list_cameras(state: State<'_, AppState>) -> CmdResult<Vec<CameraSummary>> {
    let _ = state;
    todo!("tauri-shell agent")
}

/// Connect (closing any current connection first). `id` is `CameraSummary::id` or "demo".
#[tauri::command]
pub async fn connect_camera(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    release_system_hold: bool,
) -> CmdResult<CameraDetails> {
    let _ = (app, state, id, release_system_hold);
    todo!("tauri-shell agent")
}

#[tauri::command]
pub async fn disconnect_camera(state: State<'_, AppState>) -> CmdResult<()> {
    let _ = state;
    todo!("tauri-shell agent")
}

/// Fresh details (free space, battery) of the connected camera; `None` when disconnected.
#[tauri::command]
pub async fn camera_details(state: State<'_, AppState>) -> CmdResult<Option<CameraDetails>> {
    let _ = state;
    todo!("tauri-shell agent")
}

/// Stop whatever system service holds cameras (macOS ptpcamerad, Linux gvfs).
#[tauri::command]
pub async fn release_system_hold() -> CmdResult<ReleaseReport> {
    todo!("tauri-shell agent")
}

/// Enumerate `storage_ids` (all media storages when empty), build items with the current
/// pairing setting, remember the file index for media URLs, and stream progress.
#[tauri::command]
pub async fn load_catalog(
    state: State<'_, AppState>,
    storage_ids: Vec<u32>,
    on_progress: Channel<CatalogProgress>,
) -> CmdResult<Catalog> {
    let _ = (state, storage_ids, on_progress);
    todo!("tauri-shell agent")
}

#[tauri::command]
pub async fn item_metadata(state: State<'_, AppState>, handle: u32) -> CmdResult<ItemMetadata> {
    let _ = (state, handle);
    todo!("tauri-shell agent")
}

/// Start a copy/move job in the background; returns its job id immediately. Events stream on
/// `on_event` and end with `Finished`.
#[tauri::command]
pub async fn start_transfer(
    state: State<'_, AppState>,
    request: TransferRequest,
    on_event: Channel<TransferEvent>,
) -> CmdResult<String> {
    let _ = (state, request, on_event);
    todo!("tauri-shell agent")
}

#[tauri::command]
pub async fn cancel_transfer(state: State<'_, AppState>, job_id: String) -> CmdResult<()> {
    let _ = (state, job_id);
    todo!("tauri-shell agent")
}

#[tauri::command]
pub async fn delete_files(
    state: State<'_, AppState>,
    handles: Vec<u32>,
) -> CmdResult<DeleteOutcome> {
    let _ = (state, handles);
    todo!("tauri-shell agent")
}

#[tauri::command]
pub async fn crop_and_save(
    state: State<'_, AppState>,
    request: CropRequest,
) -> CmdResult<CropResult> {
    let _ = (state, request);
    todo!("tauri-shell agent")
}

/// Download the original into the cache (if needed) and open it with the default app
/// (videos, RAW files). Returns the cached path.
#[tauri::command]
pub async fn open_original(
    app: AppHandle,
    state: State<'_, AppState>,
    handle: u32,
) -> CmdResult<String> {
    let _ = (app, state, handle);
    todo!("tauri-shell agent")
}

/// Show a local file or folder in Finder / the file manager.
#[tauri::command]
pub async fn reveal_path(app: AppHandle, path: String) -> CmdResult<()> {
    let _ = (app, path);
    todo!("tauri-shell agent")
}

#[tauri::command]
pub async fn get_settings(state: State<'_, AppState>) -> CmdResult<Settings> {
    let _ = state;
    todo!("tauri-shell agent")
}

/// Validate, persist and return the stored settings.
#[tauri::command]
pub async fn save_settings(state: State<'_, AppState>, settings: Settings) -> CmdResult<Settings> {
    let _ = (state, settings);
    todo!("tauri-shell agent")
}

#[tauri::command]
pub async fn diagnostics(app: AppHandle, state: State<'_, AppState>) -> CmdResult<Diagnostics> {
    let _ = (app, state);
    todo!("tauri-shell agent")
}
