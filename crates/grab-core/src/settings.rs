//! User settings, stored as JSON in the app config dir.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::error::CoreResult;
use crate::model::{ConflictPolicy, FolderLayout};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SortOrder {
    #[default]
    NewestFirst,
    OldestFirst,
    Name,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Theme {
    #[default]
    System,
    Dark,
    Light,
}

/// Unknown fields are ignored and missing ones take defaults, so old files keep loading.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    /// Where Copy/Move/Crop write. Default: ~/Pictures/GRab.
    pub destination_dir: String,
    pub folder_layout: FolderLayout,
    pub conflict_policy: ConflictPolicy,
    pub pair_raw_jpeg: bool,
    /// Ask before deleting from the camera.
    pub confirm_delete: bool,
    pub crop_quality: u8,
    pub crop_suffix: String,
    pub show_hidden_storages: bool,
    /// Grid tile size in CSS px.
    pub thumbnail_size: u32,
    pub sort_order: SortOrder,
    pub theme: Theme,
    /// macOS: stop ptpcamerad automatically when it holds the camera, without asking.
    pub auto_release_system_hold: bool,
    /// Cap for cached originals, in MiB.
    pub cache_limit_mb: u64,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            destination_dir: default_destination_dir(),
            folder_layout: FolderLayout::ByDate,
            conflict_policy: ConflictPolicy::SkipIdentical,
            pair_raw_jpeg: true,
            confirm_delete: true,
            crop_quality: 92,
            crop_suffix: "_crop".into(),
            show_hidden_storages: false,
            thumbnail_size: 168,
            sort_order: SortOrder::NewestFirst,
            theme: Theme::System,
            auto_release_system_hold: false,
            cache_limit_mb: 2048,
        }
    }
}

impl Settings {
    /// Load from `path`; a missing or unreadable file gives defaults (and logs a warning).
    pub fn load(path: &Path) -> Settings {
        let _ = path;
        todo!("media-transfer agent")
    }

    /// Validate/clamp (quality 1..=100, non-empty suffix and destination, thumbnail size
    /// 96..=400, cache limit >= 256) and write atomically.
    pub fn save(&self, path: &Path) -> CoreResult<Settings> {
        let _ = path;
        todo!("media-transfer agent")
    }
}

/// ~/Pictures/GRab (falls back to ~/GRab when there is no Pictures dir).
pub fn default_destination_dir() -> String {
    let base = dirs::picture_dir()
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| ".".into());
    base.join("GRab").to_string_lossy().into_owned()
}
