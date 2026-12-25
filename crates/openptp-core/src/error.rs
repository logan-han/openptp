//! Error type shared by every layer. It is serialised as-is to the frontend, so `message`
//! must be plain, user-facing Australian English and `detail` carries the technical bits.

use serde::{Deserialize, Serialize};

/// Broad category of a failure. The frontend switches on this to pick remediation UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ErrorKind {
    /// No camera is connected in the app.
    NotConnected,
    /// Camera, storage, object or local path not found.
    NotFound,
    /// Another process holds the USB interface (macOS `ptpcamerad`, Linux gvfs/KIO).
    ExclusiveAccess,
    /// The OS refuses USB access (Linux udev permissions).
    PermissionDenied,
    /// The camera went away mid-operation (unplugged, switched off, cable).
    Disconnected,
    /// The camera does not support the operation (e.g. deleting over USB).
    Unsupported,
    /// The file or storage is write-protected on the camera.
    WriteProtected,
    /// The camera reported it is busy; retrying later may work.
    Busy,
    /// The user cancelled.
    Cancelled,
    /// The camera did not answer in time.
    Timeout,
    /// The camera answered with a PTP error response.
    Protocol,
    /// Local filesystem error (permissions, a folder that's gone, ...).
    Io,
    /// The disk a file should go to has no room for it.
    DiskFull,
    /// Bad arguments from the caller.
    InvalidInput,
    /// Image decode/encode failure.
    Image,
    /// Bug or unexpected state.
    Internal,
}

/// The one error type used across `openptp-core` and the Tauri layer.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[error("{message}")]
pub struct CoreError {
    pub kind: ErrorKind,
    /// User-facing sentence.
    pub message: String,
    /// Technical detail (error chain, PTP response code, OS error). Shown under "Details".
    pub detail: Option<String>,
}

pub type CoreResult<T> = Result<T, CoreError>;

impl CoreError {
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            detail: None,
        }
    }

    pub fn with_detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    pub fn not_connected() -> Self {
        Self::new(ErrorKind::NotConnected, "No camera is connected.")
    }

    pub fn cancelled() -> Self {
        Self::new(ErrorKind::Cancelled, "Cancelled.")
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Internal, message)
    }

    pub fn invalid_input(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::InvalidInput, message)
    }

    pub fn unsupported(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Unsupported, message)
    }

    pub fn image(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Image, message)
    }

    /// Local filesystem error with context, e.g. `CoreError::io("Couldn't write IMG_1234.JPG", err)`.
    pub fn io(context: impl Into<String>, err: std::io::Error) -> Self {
        Self::new(ErrorKind::Io, context).with_detail(err.to_string())
    }

    pub fn is_cancelled(&self) -> bool {
        self.kind == ErrorKind::Cancelled
    }

    /// True when the camera connection is gone and the app should drop back to the connect screen.
    pub fn is_disconnect(&self) -> bool {
        self.kind == ErrorKind::Disconnected
    }
}

impl From<std::io::Error> for CoreError {
    fn from(err: std::io::Error) -> Self {
        CoreError::io("A file operation failed.", err)
    }
}

impl From<image::ImageError> for CoreError {
    fn from(err: image::ImageError) -> Self {
        CoreError::image("Couldn't process the image.").with_detail(err.to_string())
    }
}
