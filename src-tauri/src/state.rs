//! Application state shared by commands, the `grab://` protocol and background tasks.

use std::path::PathBuf;

/// Managed by Tauri (`app.manage`). The tauri-shell agent owns the fields.
pub struct AppState {
    pub config_dir: PathBuf,
}
