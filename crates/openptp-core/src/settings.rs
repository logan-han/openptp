//! User settings, stored as JSON in the app config dir.

use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use tracing::{debug, warn};

use crate::cache::fsutil;
use crate::error::{CoreError, CoreResult, ErrorKind};
use crate::model::{ConflictPolicy, FolderLayout};

/// Range of `Settings::crop_quality`.
pub const CROP_QUALITY_RANGE: std::ops::RangeInclusive<u8> = 1..=100;
/// Range of `Settings::thumbnail_size`, in CSS px.
pub const THUMBNAIL_SIZE_RANGE: std::ops::RangeInclusive<u32> = 96..=400;
/// Smallest `Settings::cache_limit_mb`.
pub const MIN_CACHE_LIMIT_MB: u64 = 256;
/// Longest `Settings::crop_suffix`, in characters.
const MAX_SUFFIX_CHARS: usize = 32;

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
    /// Where Copy/Move/Crop write. Default: ~/Pictures/OpenPTP.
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
    ///
    /// A field with a value of the wrong type or out of range falls back on its own (to the
    /// default, or clamped into range) instead of discarding the whole file, and unknown
    /// fields are ignored, so files from older and newer versions keep loading.
    pub fn load(path: &Path) -> Settings {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                debug!(path = %path.display(), "no settings file yet; using defaults");
                return Settings::default();
            }
            Err(err) => {
                warn!(path = %path.display(), %err, "couldn't read the settings; using defaults");
                return Settings::default();
            }
        };
        let fields = match serde_json::from_str::<Value>(&text) {
            Ok(Value::Object(fields)) => fields,
            Ok(_) => {
                warn!(path = %path.display(), "the settings file isn't a JSON object; using defaults");
                return Settings::default();
            }
            Err(err) => {
                warn!(path = %path.display(), %err, "the settings file is damaged; using defaults");
                return Settings::default();
            }
        };
        let mut settings = from_fields(fields).normalised();
        if !Path::new(&settings.destination_dir).is_absolute() {
            warn!(
                destination = %settings.destination_dir,
                "the saved destination isn't a full path; using the default"
            );
            settings.destination_dir = default_destination_dir();
        }
        settings
    }

    /// Validate/clamp (quality 1..=100, non-empty suffix and destination, thumbnail size
    /// 96..=400, cache limit >= 256) and write atomically.
    ///
    /// Also: a destination starting with `~` is expanded to the home folder, one that is
    /// still not a full path is refused with `InvalidInput`, and the suffix loses characters
    /// that can't be in a file name. The parent folder is created; the write is flushed to
    /// disk. Returns what was stored.
    pub fn save(&self, path: &Path) -> CoreResult<Settings> {
        let settings = self.normalised();
        if !Path::new(&settings.destination_dir).is_absolute() {
            return Err(fsutil::relative_destination(&self.destination_dir));
        }
        let json = serde_json::to_vec_pretty(&settings).map_err(|err| {
            CoreError::internal("Couldn't save the settings.").with_detail(err.to_string())
        })?;
        fsutil::write_atomic(path, &json, true).map_err(|err| {
            CoreError::new(ErrorKind::Io, "Couldn't save the settings.")
                .with_detail(format!("{}: {err}", path.display()))
        })?;
        Ok(settings)
    }

    /// The settings with every value in range and every string usable.
    fn normalised(&self) -> Settings {
        let mut s = self.clone();
        s.crop_quality = s
            .crop_quality
            .clamp(*CROP_QUALITY_RANGE.start(), *CROP_QUALITY_RANGE.end());
        s.thumbnail_size = s
            .thumbnail_size
            .clamp(*THUMBNAIL_SIZE_RANGE.start(), *THUMBNAIL_SIZE_RANGE.end());
        s.cache_limit_mb = s.cache_limit_mb.max(MIN_CACHE_LIMIT_MB);
        s.crop_suffix =
            clean_suffix(&s.crop_suffix).unwrap_or_else(|| Settings::default().crop_suffix);
        s.destination_dir = match s.destination_dir.trim() {
            "" => default_destination_dir(),
            dir => expand_home(dir),
        };
        s
    }
}

/// ~/Pictures/OpenPTP (falls back to ~/OpenPTP when there is no Pictures dir).
pub fn default_destination_dir() -> String {
    let base = dirs::picture_dir()
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| ".".into());
    base.join("OpenPTP").to_string_lossy().into_owned()
}

/// Settings from a JSON object, field by field: each known field that deserialises is taken,
/// every other one keeps its default.
fn from_fields(fields: Map<String, Value>) -> Settings {
    let mut merged = match serde_json::to_value(Settings::default()) {
        Ok(Value::Object(defaults)) => defaults,
        _ => return Settings::default(),
    };
    for (name, value) in fields {
        if !merged.contains_key(&name) {
            debug!(field = %name, "ignoring an unknown setting");
            continue;
        }
        let mut candidate = merged.clone();
        candidate.insert(name.clone(), value.clone());
        if serde_json::from_value::<Settings>(Value::Object(candidate)).is_ok() {
            merged.insert(name, value);
        } else {
            warn!(field = %name, "ignoring a setting with an invalid value");
        }
    }
    serde_json::from_value(Value::Object(merged)).unwrap_or_default()
}

/// The suffix without characters a file name can't hold, trimmed and shortened; `None`
/// when nothing is left.
fn clean_suffix(raw: &str) -> Option<String> {
    let cleaned: String = raw
        .chars()
        .filter(|c| {
            !c.is_control() && !matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
        })
        .take(MAX_SUFFIX_CHARS)
        .collect();
    let trimmed = cleaned.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

/// "~" and "~/..." relative to the home folder; anything else unchanged.
fn expand_home(dir: &str) -> String {
    let rest = match dir.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => rest.trim_start_matches('/'),
        _ => return dir.to_owned(),
    };
    match dirs::home_dir() {
        Some(home) if rest.is_empty() => home.to_string_lossy().into_owned(),
        Some(home) => home.join(rest).to_string_lossy().into_owned(),
        None => dir.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    fn custom() -> Settings {
        Settings {
            destination_dir: "/Volumes/Photos/Imports".into(),
            folder_layout: FolderLayout::CameraFolders,
            conflict_policy: ConflictPolicy::Rename,
            pair_raw_jpeg: false,
            confirm_delete: false,
            crop_quality: 80,
            crop_suffix: "-square".into(),
            show_hidden_storages: true,
            thumbnail_size: 220,
            sort_order: SortOrder::Name,
            theme: Theme::Dark,
            auto_release_system_hold: true,
            cache_limit_mb: 4096,
        }
    }

    #[test]
    fn missing_file_gives_defaults() {
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(
            Settings::load(&tmp.path().join("nope.json")),
            Settings::default()
        );
    }

    #[test]
    fn corrupt_or_unexpected_files_give_defaults() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("settings.json");
        for text in ["{ not json", "", "[1, 2]", "null", "\"text\""] {
            std::fs::write(&path, text).unwrap();
            assert_eq!(Settings::load(&path), Settings::default(), "{text:?}");
        }
        // A directory where the file should be is unreadable, not fatal.
        let dir = tmp.path().join("dir.json");
        std::fs::create_dir(&dir).unwrap();
        assert_eq!(Settings::load(&dir), Settings::default());
    }

    #[test]
    fn save_then_load_round_trips() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp
            .path()
            .join("config")
            .join("nested")
            .join("settings.json");
        let saved = custom().save(&path).unwrap();
        assert_eq!(saved, custom());
        assert_eq!(Settings::load(&path), custom());
        // The file is camelCase JSON, as the frontend sees it.
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("\"destinationDir\""), "{text}");
        assert!(
            text.contains("\"folderLayout\": \"cameraFolders\""),
            "{text}"
        );
        // Nothing but the settings file is left in the folder.
        let names: Vec<_> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["settings.json"]);
    }

    #[test]
    fn unknown_and_missing_fields_are_tolerated() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("settings.json");
        std::fs::write(
            &path,
            r#"{"cropQuality": 75, "theme": "light", "fromTheFuture": {"x": 1}, "legacyFlag": true}"#,
        )
        .unwrap();
        let loaded = Settings::load(&path);
        assert_eq!(loaded.crop_quality, 75);
        assert_eq!(loaded.theme, Theme::Light);
        assert_eq!(
            loaded,
            Settings {
                crop_quality: 75,
                theme: Theme::Light,
                ..Settings::default()
            }
        );
    }

    #[test]
    fn one_bad_value_doesnt_discard_the_rest() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("settings.json");
        std::fs::write(
            &path,
            r#"{
                "destinationDir": "/srv/photos",
                "cropQuality": 500,
                "theme": "purple",
                "thumbnailSize": -3,
                "pairRawJpeg": "yes",
                "sortOrder": "oldestFirst",
                "cacheLimitMb": 10
            }"#,
        )
        .unwrap();
        let loaded = Settings::load(&path);
        assert_eq!(loaded.destination_dir, "/srv/photos");
        assert_eq!(loaded.sort_order, SortOrder::OldestFirst);
        assert_eq!(loaded.crop_quality, 92, "500 doesn't fit a u8: default");
        assert_eq!(loaded.theme, Theme::System);
        assert_eq!(loaded.thumbnail_size, 168);
        assert!(loaded.pair_raw_jpeg);
        assert_eq!(
            loaded.cache_limit_mb, MIN_CACHE_LIMIT_MB,
            "clamped on load too"
        );
    }

    #[test]
    fn save_clamps_and_fills_in() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("settings.json");
        let mut s = custom();
        s.crop_quality = 0;
        s.thumbnail_size = 5000;
        s.cache_limit_mb = 1;
        s.crop_suffix = "   ".into();
        s.destination_dir = "  ".into();
        let saved = s.save(&path).unwrap();
        assert_eq!(saved.crop_quality, 1);
        assert_eq!(saved.thumbnail_size, 400);
        assert_eq!(saved.cache_limit_mb, 256);
        assert_eq!(saved.crop_suffix, "_crop");
        assert_eq!(saved.destination_dir, default_destination_dir());
        assert_eq!(Settings::load(&path), saved);

        s.crop_quality = 101;
        s.thumbnail_size = 10;
        assert_eq!(s.save(&path).unwrap().crop_quality, 100);
        assert_eq!(Settings::load(&path).thumbnail_size, 96);
    }

    #[test]
    fn suffixes_lose_unsafe_characters() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("settings.json");
        let mut s = custom();
        s.crop_suffix = " /../x\n:y ".into();
        assert_eq!(s.save(&path).unwrap().crop_suffix, "..xy");
        s.crop_suffix = "a".repeat(100);
        assert_eq!(s.save(&path).unwrap().crop_suffix.len(), MAX_SUFFIX_CHARS);
        s.crop_suffix = "///".into();
        assert_eq!(s.save(&path).unwrap().crop_suffix, "_crop");
    }

    #[test]
    fn destinations_must_be_full_paths() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("settings.json");
        let mut s = custom();
        s.destination_dir = "Pictures/OpenPTP".into();
        let err = s.save(&path).unwrap_err();
        assert_eq!(err.kind, ErrorKind::InvalidInput);
        assert!(!path.exists(), "nothing is written for invalid settings");

        if let Some(home) = dirs::home_dir() {
            s.destination_dir = "~/Pictures/OpenPTP".into();
            let saved = s.save(&path).unwrap();
            assert_eq!(
                PathBuf::from(saved.destination_dir),
                home.join("Pictures").join("OpenPTP")
            );
            s.destination_dir = "~".into();
            assert_eq!(PathBuf::from(s.save(&path).unwrap().destination_dir), home);
        }
        // "~user" isn't this user's home: left alone, so refused as relative.
        s.destination_dir = "~other/x".into();
        assert!(s.save(&path).is_err());
    }

    #[test]
    fn relative_destinations_on_disk_fall_back_to_the_default() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("settings.json");
        std::fs::write(
            &path,
            r#"{"destinationDir": "relative/dir", "cropQuality": 70}"#,
        )
        .unwrap();
        let loaded = Settings::load(&path);
        assert_eq!(loaded.destination_dir, default_destination_dir());
        assert_eq!(loaded.crop_quality, 70);
    }

    #[cfg(unix)]
    #[test]
    fn save_reports_unwritable_folders() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let locked = tmp.path().join("locked");
        std::fs::create_dir(&locked).unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o555)).unwrap();
        let result = custom().save(&locked.join("settings.json"));
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
        // Running as root ignores permissions; only check the error when it happened.
        if let Err(err) = result {
            assert_eq!(err.kind, ErrorKind::Io);
            assert_eq!(err.message, "Couldn't save the settings.");
            assert!(err.detail.is_some());
        }
    }
}
