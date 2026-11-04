//! Global events emitted to the frontend (`app.emit`). Names are part of the frontend
//! contract (`src/lib/backend/tauri.ts`).

use serde::Serialize;

/// Payload: `Vec<CameraSummary>` — the full list after any USB arrival/departure.
pub const CAMERAS_CHANGED: &str = "cameras-changed";
/// Payload: [`CameraDisconnected`] — the connected camera went away.
pub const CAMERA_DISCONNECTED: &str = "camera-disconnected";

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CameraDisconnected {
    pub id: String,
    pub reason: String,
}
