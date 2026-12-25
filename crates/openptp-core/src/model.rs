//! Data types shared by the core, the Tauri commands and (mirrored in `src/lib/types.ts`)
//! the frontend. Everything is serialised camelCase. Keep this file and `types.ts` in sync.
//!
//! Dates are strings: `YYYY-MM-DDTHH:MM:SS` in camera local time (PTP datetimes carry no
//! reliable zone), optionally followed by an offset such as `+10:00` when the camera gave one.

use serde::{Deserialize, Serialize};

use crate::error::ErrorKind;

/// The id the app uses for the built-in demo camera.
pub const DEMO_CAMERA_ID: &str = "demo";

// ---------------------------------------------------------------------------------------------
// Cameras & storages
// ---------------------------------------------------------------------------------------------

/// A camera that can be connected (from USB enumeration, no session needed).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CameraSummary {
    /// Stable for the life of the USB connection: `usb-<location id hex>` or `demo`.
    pub id: String,
    pub manufacturer: Option<String>,
    /// USB product string. Without one it is "Camera (vvvv:pppp)", the vendor and product ids
    /// in hex, until a connected session reads the model from DeviceInfo.
    pub model: String,
    pub serial: Option<String>,
    pub vendor_id: u16,
    pub product_id: u16,
    /// Human description of the negotiated link, e.g. "USB 2.0 (480 Mbit/s)".
    pub usb_speed: Option<String>,
    /// True when the link is USB 1.1 or slower (bad cable / port); UI shows a warning.
    pub slow_link: bool,
    pub is_demo: bool,
}

/// What the connected camera can do over USB, from its PTP DeviceInfo.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Capabilities {
    /// DeleteObject (0x100B). Without it "Move" degrades to "Copy" and "Delete" is disabled.
    pub can_delete: bool,
    /// GetPartialObject (0x101B) or GetPartialObject64 (0x95C1).
    pub can_partial_read: bool,
    /// GetThumb (0x100A).
    pub can_thumbnail: bool,
    /// SendObjectInfo + SendObject.
    pub can_upload: bool,
    /// Every supported operation code as "0x100B"-style hex, for the diagnostics view.
    pub supported_operations: Vec<String>,
    /// PTP vendor extension description, e.g. "microsoft.com: 1.0".
    pub vendor_extension: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StorageKind {
    Internal,
    Removable,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageSummary {
    /// PTP StorageID: the physical store in the high 16 bits and the logical one in the low
    /// 16 bits, e.g. 0x00010001.
    pub id: u32,
    /// Friendly label: "SD card", "Internal memory", or the camera's description.
    pub label: String,
    pub kind: StorageKind,
    pub capacity_bytes: u64,
    pub free_bytes: u64,
    /// The camera refuses to delete files on this store (PTP AccessCapability
    /// ReadOnlyWithoutDeletion). A store that only refuses new files (ReadOnlyWithDeletion,
    /// common on PTP cameras) is not read-only here, so Move and Delete stay available.
    pub read_only: bool,
    /// False for stores that hold no photos, such as the read-only "Software License" store
    /// on the Ricoh GR III. Hidden in the UI unless `Settings::show_hidden_storages`.
    pub is_media: bool,
}

/// Everything known about the connected camera.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CameraDetails {
    pub summary: CameraSummary,
    /// DeviceInfo.DeviceVersion, e.g. "1.11".
    pub firmware: Option<String>,
    pub battery_percent: Option<u8>,
    pub capabilities: Capabilities,
    pub storages: Vec<StorageSummary>,
    /// Bumps on every successful connect; part of every media URL so the webview never shows a
    /// stale image from a previous session.
    pub session: u64,
}

// ---------------------------------------------------------------------------------------------
// Files & catalogue
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FileFormat {
    Jpeg,
    Dng,
    /// Other RAW formats (PEF, CR3, NEF, ARW, RAF, ORF, RW2, ...).
    Raw,
    Heif,
    Tiff,
    Png,
    Video,
    Audio,
    Other,
}

impl FileFormat {
    /// Classify by extension (case-insensitive). PTP format codes are unreliable for RAW files,
    /// so the extension wins; callers may fall back to the PTP code when this returns `Other`.
    pub fn from_filename(name: &str) -> FileFormat {
        let ext = name
            .rsplit_once('.')
            .map(|(_, e)| e.to_ascii_lowercase())
            .unwrap_or_default();
        match ext.as_str() {
            "jpg" | "jpeg" | "jpe" => FileFormat::Jpeg,
            "dng" => FileFormat::Dng,
            "pef" | "cr2" | "cr3" | "crw" | "nef" | "nrw" | "arw" | "srf" | "sr2" | "raf"
            | "orf" | "rw2" | "rwl" | "srw" | "x3f" | "3fr" | "iiq" | "erf" | "mef" | "mos"
            | "kdc" => FileFormat::Raw,
            "heic" | "heif" | "hif" => FileFormat::Heif,
            "tif" | "tiff" => FileFormat::Tiff,
            "png" => FileFormat::Png,
            "mov" | "mp4" | "m4v" | "avi" | "mts" | "m2ts" | "3gp" | "mkv" => FileFormat::Video,
            "wav" | "mp3" | "m4a" | "aac" => FileFormat::Audio,
            _ => FileFormat::Other,
        }
    }

    pub fn is_raw(self) -> bool {
        matches!(self, FileFormat::Dng | FileFormat::Raw)
    }

    pub fn is_image(self) -> bool {
        matches!(
            self,
            FileFormat::Jpeg
                | FileFormat::Dng
                | FileFormat::Raw
                | FileFormat::Heif
                | FileFormat::Tiff
                | FileFormat::Png
        )
    }

    /// Whether OpenPTP can render a preview / crop for this format.
    pub fn is_previewable(self) -> bool {
        self.is_raw() || matches!(self, FileFormat::Jpeg | FileFormat::Png)
    }
}

/// One file (PTP object that is not a folder) on the camera.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CameraFile {
    pub handle: u32,
    pub storage_id: u32,
    /// Parent folder handle, normalised so the storage root is always 0 (some cameras, such as
    /// the Ricoh GR IV, report 0xFFFFFFFF for root objects). When the camera couldn't describe
    /// a parent folder, this keeps that folder's raw handle and `folder` holds only the part of
    /// the path that could be resolved (possibly empty).
    pub parent: u32,
    /// Folder path below the storage root, `/`-separated, no leading slash: "DCIM/100MEDIA".
    pub folder: String,
    /// "IMG_1234.JPG"
    pub filename: String,
    pub format: FileFormat,
    pub size: u64,
    pub captured_at: Option<String>,
    pub modified_at: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    /// PTP ProtectionStatus says read-only (the "protect" flag set in the camera).
    pub protected: bool,
    /// ObjectInfo advertises a thumbnail.
    pub has_thumbnail: bool,
}

/// What a 32-bit ObjectInfo says for an object of 4 GiB or more. Some devices also use it for
/// a size they don't know.
pub const SATURATED_SIZE: u64 = u32::MAX as u64;

impl CameraFile {
    /// Filename without extension: "IMG_1234".
    pub fn stem(&self) -> &str {
        self.filename
            .rsplit_once('.')
            .map(|(s, _)| s)
            .unwrap_or(&self.filename)
    }

    /// `size` when it is the file's real length. `None` when the camera only said
    /// 0xFFFFFFFF ([`SATURATED_SIZE`]) and had no 64-bit size to give: the file is 4 GiB or
    /// more, or the camera doesn't know.
    pub fn exact_size(&self) -> Option<u64> {
        (self.size != SATURATED_SIZE).then_some(self.size)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ItemKind {
    Photo,
    Video,
    Other,
}

/// One tile in the grid: a shot, possibly made of several files (RAW + JPEG pair).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PhotoItem {
    /// "<storage_id>:<primary handle>", unique within a session.
    pub id: String,
    pub storage_id: u32,
    pub folder: String,
    /// Shared stem, e.g. "IMG_1234".
    pub base_name: String,
    pub kind: ItemKind,
    pub captured_at: Option<String>,
    /// Handle used for thumbnail/preview/crop: the JPEG if present, else the RAW, else first file.
    pub primary: u32,
    /// All files of this shot, primary first.
    pub files: Vec<CameraFile>,
    pub total_size: u64,
    /// Any file is write-protected.
    pub protected: bool,
    pub has_raw: bool,
    pub has_jpeg: bool,
}

/// Streamed while a catalogue loads: how far the camera has been read, and the items found
/// since the previous message. The `Catalog` that `load_catalog` returns at the end is
/// authoritative and replaces the streamed items.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogProgress {
    pub storage_id: u32,
    /// Objects (files + folders) inspected so far on this storage.
    pub scanned: u32,
    pub folders_scanned: u32,
    pub current_folder: Option<String>,
    /// Objects (files + folders) the camera listed for this storage, once known. It can grow
    /// while the storage is read: a camera that lists one folder at a time is counted folder
    /// by folder.
    #[serde(default)]
    pub total: Option<u32>,
    /// Items completed since the previous message, newest first; empty when none. A RAW+JPEG
    /// pair is only sent once both files are known.
    #[serde(default)]
    pub new_items: Vec<PhotoItem>,
    /// These items come from the listing saved on an earlier connection: the camera listed
    /// exactly the same objects with the same free space, so they weren't read again.
    #[serde(default)]
    pub from_cache: bool,
    /// Handles of the files in `new_items` that OpenPTP copied to this computer before (see
    /// `history`).
    #[serde(default)]
    pub copied: Vec<u32>,
}

impl CatalogProgress {
    /// Progress through `storage_id`, without items.
    pub fn scanning(
        storage_id: u32,
        scanned: u32,
        folders_scanned: u32,
        current_folder: Option<String>,
        total: Option<u32>,
    ) -> CatalogProgress {
        CatalogProgress {
            storage_id,
            scanned,
            folders_scanned,
            current_folder,
            total,
            new_items: Vec::new(),
            from_cache: false,
            copied: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Catalog {
    pub session: u64,
    /// The files of the storages that were listed, grouped into shots.
    pub items: Vec<PhotoItem>,
    pub file_count: u32,
    /// Every storage on the camera with fresh free space, not only the ones listed. The UI
    /// replaces `CameraDetails::storages` with it after each load.
    pub storages: Vec<StorageSummary>,
    /// Handles of the files in `items` that OpenPTP copied to this computer before.
    pub copied: Vec<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogOptions {
    /// Group RAW + JPEG files that share a stem in the same folder into one item.
    pub pair_raw_jpeg: bool,
}

// ---------------------------------------------------------------------------------------------
// Metadata
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExifSummary {
    pub make: Option<String>,
    pub model: Option<String>,
    pub lens: Option<String>,
    pub focal_length_mm: Option<f32>,
    pub focal_length_35mm: Option<u32>,
    pub f_number: Option<f32>,
    /// Formatted, e.g. "1/250" or "2.5\"".
    pub exposure_time: Option<String>,
    pub iso: Option<u32>,
    pub exposure_bias: Option<f32>,
    pub captured_at: Option<String>,
    /// Stored pixel size, before EXIF orientation: swap width and height for orientations 5
    /// to 8. For a JPEG this is the frame size when the head of the file reaches it, else
    /// PixelXDimension/PixelYDimension.
    pub width: Option<u32>,
    pub height: Option<u32>,
    /// EXIF orientation 1..=8.
    pub orientation: Option<u16>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ItemMetadata {
    pub file: CameraFile,
    pub exif: Option<ExifSummary>,
    /// Size of the picture `crop_and_save` cuts from, as displayed (after EXIF orientation):
    /// the image itself for JPEG and PNG, the largest embedded preview for a RAW file, which can
    /// be smaller than the RAW picture. `None` when unknown.
    #[serde(default)]
    pub crop_source_width: Option<u32>,
    #[serde(default)]
    pub crop_source_height: Option<u32>,
}

// ---------------------------------------------------------------------------------------------
// Transfers, deletes, edits
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TransferMode {
    Copy,
    /// Copy, verify, then delete from the camera.
    Move,
}

/// Sub-folder layout under the destination folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FolderLayout {
    /// Everything straight into the destination folder.
    Flat,
    /// `2026-11-04/` from the capture date (falls back to modified date, then today).
    #[default]
    ByDate,
    /// `2026/2026-11-04/`
    ByYearThenDate,
    /// Keep the camera folder name: `102MEDIA/`
    CameraFolders,
}

/// What to do when the destination file already exists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ConflictPolicy {
    /// Skip a file that is already there: one OpenPTP imported before (same name, size and
    /// capture time, and the same first and last 64 KiB), or one with the same name and the
    /// same bytes. Move checks the bytes match before deleting the camera copy. A different
    /// file with the same name is kept as well, under a numbered name.
    #[default]
    SkipIdentical,
    /// Always keep both: "IMG_1234-1.JPG".
    Rename,
    /// Replace the existing file.
    Overwrite,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferRequest {
    /// File handles (not item ids). The frontend expands items to all their files.
    pub handles: Vec<u32>,
    pub mode: TransferMode,
    pub destination_dir: String,
    pub layout: FolderLayout,
    pub conflict: ConflictPolicy,
    /// Start even when the disk doesn't seem to have room for everything (see
    /// `transfer::check_room`). The system may be able to free some up as it goes.
    #[serde(default)]
    pub ignore_free_space: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FileStatus {
    Copied,
    /// Copied, verified and deleted from the camera.
    Moved,
    /// Already at the destination (SkipIdentical) and left alone.
    Skipped,
    /// Copied but the camera refused the delete (protected / unsupported).
    CopiedNotDeleted,
    Failed,
}

/// A file that a transfer, delete or crop couldn't deal with completely.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileFailure {
    pub handle: u32,
    pub filename: String,
    /// What went wrong, like `CoreError::kind`.
    pub kind: ErrorKind,
    /// Plain sentence saying what happened, e.g. "Copied, but the camera didn't delete it:
    /// This file is protected on the camera."
    pub message: String,
    /// Technical detail (PTP response code, OS error), like `CoreError::detail`.
    pub detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferOutcome {
    pub job_id: String,
    pub mode: TransferMode,
    pub copied: u32,
    pub moved: u32,
    pub skipped: u32,
    pub not_deleted: u32,
    pub failed: u32,
    pub bytes_transferred: u64,
    pub cancelled: bool,
    pub destination_dir: String,
    /// One entry for every `Failed` and every `CopiedNotDeleted` file, in request order,
    /// saying what happened.
    pub failures: Vec<FileFailure>,
    /// Handles that no longer exist on the camera (moved). The UI drops them from the grid.
    pub removed_handles: Vec<u32>,
    /// Local paths written (or found identical), in request order.
    pub saved_paths: Vec<String>,
}

/// Streamed to the frontend over a Tauri channel while a transfer runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum TransferEvent {
    Started {
        job_id: String,
        file_count: u32,
        bytes_total: u64,
    },
    Progress {
        job_id: String,
        /// 0-based index of the file being transferred.
        file_index: u32,
        file_count: u32,
        current_file: String,
        bytes_done: u64,
        bytes_total: u64,
        file_bytes_done: u64,
        file_bytes_total: u64,
    },
    FileDone {
        job_id: String,
        handle: u32,
        filename: String,
        status: FileStatus,
        /// Where the file was saved, or the identical file that was already there.
        path: Option<String>,
        /// A plain sentence about the file, when there is something to say: why it failed or
        /// stayed on the camera (as its entry in the outcome's `failures` says), why a Move
        /// skipped it, or a note on a copy: that it has a numbered name because a different
        /// file with its name and size was already there, or that the camera gave no size to
        /// check it against.
        message: Option<String>,
        /// The computer has a complete copy of the file now: one this job saved, or the same file
        /// it already had. False for a copy that couldn't be checked.
        on_computer: bool,
    },
    Finished {
        job_id: String,
        outcome: TransferOutcome,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteOutcome {
    pub deleted: Vec<u32>,
    pub failed: Vec<FileFailure>,
}

/// Rectangle in normalised coordinates (0..=1) of the image *as displayed*: after EXIF
/// orientation, then `rotate_quarter_turns`, then `flip_horizontal`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NormRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl NormRect {
    pub const FULL: NormRect = NormRect {
        x: 0.0,
        y: 0.0,
        width: 1.0,
        height: 1.0,
    };
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CropRequest {
    /// Source file handle: a JPEG, a PNG, or a RAW file (its embedded preview is used).
    pub handle: u32,
    pub rect: NormRect,
    /// Clockwise quarter turns 0..=3 applied after EXIF orientation.
    pub rotate_quarter_turns: u8,
    /// Mirror left-right, applied after the rotation.
    pub flip_horizontal: bool,
    /// JPEG quality 1..=100.
    pub quality: u8,
    pub destination_dir: String,
    /// Output file name; default "<stem><crop suffix>.jpg". Never overwrites: renames on clash.
    pub file_name: Option<String>,
    /// Files to delete from the camera after the crop is safely written (usually all files of
    /// the item for "Save crop & delete original"). Empty keeps the originals.
    pub delete_handles: Vec<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CropResult {
    pub path: String,
    pub width: u32,
    pub height: u32,
    pub deleted: Vec<u32>,
    pub delete_failures: Vec<FileFailure>,
}

// ---------------------------------------------------------------------------------------------
// System helpers & diagnostics
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseReport {
    /// Plain-English list of what was done, e.g. "Stopped ptpcamerad (pid 523)".
    pub actions: Vec<String>,
    /// Something was found holding the camera and was stopped/unmounted.
    pub released: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Diagnostics {
    pub app_version: String,
    pub os: String,
    pub arch: String,
    pub log_path: Option<String>,
    pub cache_dir: Option<String>,
    pub camera: Option<CameraDetails>,
    /// Last lines of the log file, oldest first.
    pub recent_log: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_from_extension() {
        assert_eq!(FileFormat::from_filename("IMG_1234.JPG"), FileFormat::Jpeg);
        assert_eq!(FileFormat::from_filename("IMG_1234.DNG"), FileFormat::Dng);
        assert_eq!(FileFormat::from_filename("IMGP0001.PEF"), FileFormat::Raw);
        assert_eq!(FileFormat::from_filename("IMG_1235.MOV"), FileFormat::Video);
        assert_eq!(FileFormat::from_filename("README"), FileFormat::Other);
        assert!(FileFormat::Dng.is_raw());
        for name in ["A.JPG", "A.DNG", "A.CR3", "A.NEF", "A.PNG"] {
            assert!(FileFormat::from_filename(name).is_previewable(), "{name}");
        }
        for name in ["A.HEIC", "A.TIF", "A.MOV", "A.WAV", "A.TXT"] {
            assert!(!FileFormat::from_filename(name).is_previewable(), "{name}");
        }
    }

    #[test]
    fn transfer_event_serialises_tagged_camel_case() {
        let ev = TransferEvent::Started {
            job_id: "j1".into(),
            file_count: 2,
            bytes_total: 10,
        };
        let json = serde_json::to_string(&ev).unwrap();
        assert_eq!(
            json,
            r#"{"type":"started","jobId":"j1","fileCount":2,"bytesTotal":10}"#
        );
    }

    #[test]
    fn catalog_progress_serialises_camel_case() {
        let progress = CatalogProgress::scanning(1, 2, 1, Some("DCIM".into()), Some(9));
        assert_eq!(
            serde_json::to_string(&progress).unwrap(),
            r#"{"storageId":1,"scanned":2,"foldersScanned":1,"currentFolder":"DCIM","total":9,"newItems":[],"fromCache":false,"copied":[]}"#
        );
    }

    #[test]
    fn stem_strips_extension() {
        let f = CameraFile {
            handle: 1,
            storage_id: 1,
            parent: 0,
            folder: "DCIM/100MEDIA".into(),
            filename: "IMG_1234.JPG".into(),
            format: FileFormat::Jpeg,
            size: 1,
            captured_at: None,
            modified_at: None,
            width: None,
            height: None,
            protected: false,
            has_thumbnail: true,
        };
        assert_eq!(f.stem(), "IMG_1234");
    }
}
