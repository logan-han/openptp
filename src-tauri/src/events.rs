//! Global events emitted to the frontend (`app.emit`). Names are part of the frontend
//! contract (`src/lib/backend/tauri.ts`).
//!
//! The state layer never talks to Tauri directly: it hands [`AppEvent`]s to an [`EventSink`],
//! which the app forwards to the webview ([`tauri_sink`]) and tests simply record.

use std::sync::Arc;

use openptp_core::model::CameraSummary;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Runtime};
use tracing::warn;

/// Payload: `Vec<CameraSummary>`, the full list after any USB arrival or departure.
pub const CAMERAS_CHANGED: &str = "cameras-changed";
/// Payload: [`CameraDisconnected`], the connected camera went away.
pub const CAMERA_DISCONNECTED: &str = "camera-disconnected";

/// [`CameraDisconnected::reason`] when the camera vanished from the USB bus. Any other reason
/// is the user-facing message of the error that showed the camera was gone.
pub const REASON_UNPLUGGED: &str = "unplugged";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CameraDisconnected {
    pub id: String,
    pub reason: String,
}

/// Something the frontend should hear about without asking.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppEvent {
    CamerasChanged(Vec<CameraSummary>),
    CameraDisconnected(CameraDisconnected),
}

impl AppEvent {
    /// The event name the frontend listens for.
    pub fn name(&self) -> &'static str {
        match self {
            AppEvent::CamerasChanged(_) => CAMERAS_CHANGED,
            AppEvent::CameraDisconnected(_) => CAMERA_DISCONNECTED,
        }
    }
}

/// Where the state layer sends events. Called from background tasks; must not block.
pub type EventSink = Arc<dyn Fn(AppEvent) + Send + Sync>;

/// A sink that emits every event to all webviews of `app`. A failed emit is logged, never
/// fatal: the frontend refreshes its camera list on its own when it (re)loads.
pub fn tauri_sink<R: Runtime>(app: AppHandle<R>) -> EventSink {
    Arc::new(move |event: AppEvent| {
        let sent = match &event {
            AppEvent::CamerasChanged(cameras) => app.emit(CAMERAS_CHANGED, cameras),
            AppEvent::CameraDisconnected(payload) => app.emit(CAMERA_DISCONNECTED, payload),
        };
        if let Err(err) = sent {
            warn!(event = event.name(), error = %err, "couldn't send an event to the window");
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_match_the_frontend_contract() {
        assert_eq!(
            AppEvent::CamerasChanged(Vec::new()).name(),
            "cameras-changed"
        );
        let gone = AppEvent::CameraDisconnected(CameraDisconnected {
            id: "usb-1".into(),
            reason: REASON_UNPLUGGED.into(),
        });
        assert_eq!(gone.name(), "camera-disconnected");
    }

    #[test]
    fn disconnect_payload_is_camel_case() {
        let payload = CameraDisconnected {
            id: "usb-142000abcd".into(),
            reason: "unplugged".into(),
        };
        assert_eq!(
            serde_json::to_string(&payload).unwrap(),
            r#"{"id":"usb-142000abcd","reason":"unplugged"}"#
        );
    }
}
