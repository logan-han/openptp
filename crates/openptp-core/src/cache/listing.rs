//! Listings saved for the next connection, so a camera whose contents haven't changed is
//! catalogued without reading every file's ObjectInfo again.
//!
//! Each storage's listing is kept as `root/<camera key>/<storage id hex>/listing.json` with
//! a fingerprint of what the camera said about the storage when it was listed: every object
//! handle it returned (sorted, without repeats) and its free space. A saved listing is only
//! used when a new listing of the camera has exactly that fingerprint. Anything else, a
//! file that can't be read and one of another format version included, is a miss, and the
//! storage is read from the camera afresh: nothing is reused across a mismatch. Using a
//! listing touches it, so the cache's age limit only removes the listings of cameras that
//! haven't been connected for a while.

use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tracing::{debug, warn};

use super::fsutil::blocking;
use super::{camera_dir, store, Cache};
use crate::model::CameraFile;

/// File name of a saved listing in its storage's folder. Entry names start with a digit and
/// this one doesn't, so pruning only ages it out.
const LISTING_FILE: &str = "listing.json";
/// Bumped whenever what is saved, or what it means, changes; other versions are ignored.
const LISTING_VERSION: u32 = 1;

/// What shows that a storage hasn't changed since it was listed. The handles are kept in
/// full, not hashed, so two listings only ever match when they are the same.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Fingerprint {
    /// Every object handle the camera listed, sorted, without repeats.
    pub handles: Vec<u32>,
    /// The storage's free space in bytes.
    pub free_bytes: u64,
}

impl Fingerprint {
    /// The fingerprint of a listing of `handles` (in any order, repeats ignored) on a storage
    /// with `free_bytes` free.
    pub fn new(handles: &[u32], free_bytes: u64) -> Fingerprint {
        let mut sorted = handles.to_vec();
        sorted.sort_unstable();
        sorted.dedup();
        Fingerprint {
            handles: sorted,
            free_bytes,
        }
    }

    /// How many objects the camera listed.
    pub fn objects(&self) -> u32 {
        u32::try_from(self.handles.len()).unwrap_or(u32::MAX)
    }
}

/// One storage's listing as saved for the next connection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedListing {
    pub fingerprint: Fingerprint,
    /// Every file the listing found.
    pub files: Vec<CameraFile>,
    /// Handles of the folders it found, so a delete can refuse them without asking.
    pub folders: Vec<u32>,
}

/// The file's contents.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Stored {
    version: u32,
    storage_id: u32,
    listing: SavedListing,
}

impl Cache {
    /// Where the listing of `storage_id` on this camera is saved.
    pub fn listing_path(&self, camera_key: &str, storage_id: u32) -> PathBuf {
        self.root
            .join(camera_dir(camera_key))
            .join(format!("{storage_id:08x}"))
            .join(LISTING_FILE)
    }

    /// The listing saved for `storage_id` on this camera, when it was made with exactly
    /// `fingerprint`; `None` otherwise.
    pub async fn saved_listing(
        &self,
        camera_key: &str,
        storage_id: u32,
        fingerprint: &Fingerprint,
    ) -> Option<SavedListing> {
        let path = self.listing_path(camera_key, storage_id);
        let wanted = fingerprint.clone();
        blocking(move || read_listing(&path, storage_id, &wanted))
            .await
            .ok()
            .flatten()
    }

    /// Save `listing` as the one to use for `storage_id` on this camera next time. A listing
    /// that can't be saved only costs the next connection a full read.
    pub async fn save_listing(&self, camera_key: &str, storage_id: u32, listing: SavedListing) {
        let path = self.listing_path(camera_key, storage_id);
        let files = listing.files.len();
        let stored = Stored {
            version: LISTING_VERSION,
            storage_id,
            listing,
        };
        let bytes = match serde_json::to_vec(&stored) {
            Ok(bytes) => bytes,
            Err(err) => {
                warn!(%err, "couldn't save the listing for the next connection");
                return;
            }
        };
        match store(&path, bytes, false).await {
            Ok(()) => debug!(
                storage = format_args!("{storage_id:#010x}"),
                files, "saved the listing for the next connection"
            ),
            Err(err) => warn!(
                path = %path.display(),
                error = %err,
                detail = ?err.detail,
                "couldn't save the listing for the next connection"
            ),
        }
    }
}

fn read_listing(path: &Path, storage_id: u32, wanted: &Fingerprint) -> Option<SavedListing> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return None,
        Err(err) => {
            debug!(path = %path.display(), %err, "couldn't read a saved listing");
            return None;
        }
    };
    let stored: Stored = match serde_json::from_slice(&bytes) {
        Ok(stored) => stored,
        Err(err) => {
            debug!(path = %path.display(), %err, "a saved listing doesn't parse; reading the camera");
            return None;
        }
    };
    if stored.version != LISTING_VERSION || stored.storage_id != storage_id {
        debug!(path = %path.display(), version = stored.version, "ignoring a saved listing of another version");
        return None;
    }
    if stored.listing.fingerprint != *wanted {
        let saved = &stored.listing.fingerprint;
        debug!(
            storage = format_args!("{storage_id:#010x}"),
            saved_objects = saved.objects(),
            saved_free = saved.free_bytes,
            objects = wanted.objects(),
            free = wanted.free_bytes,
            "the storage changed since its listing was saved"
        );
        return None;
    }
    // In use: keep it from ageing out of the cache.
    if let Err(err) = filetime::set_file_mtime(path, filetime::FileTime::now()) {
        debug!(path = %path.display(), %err, "couldn't refresh a saved listing's time");
    }
    Some(stored.listing)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::FileFormat;

    fn file(handle: u32, name: &str) -> CameraFile {
        CameraFile {
            handle,
            storage_id: 0x0008_0001,
            parent: 2,
            folder: "DCIM/100MEDIA".into(),
            filename: name.into(),
            format: FileFormat::from_filename(name),
            size: 1_000 + u64::from(handle),
            captured_at: Some("2026-11-05T12:13:28".into()),
            modified_at: None,
            width: Some(6_000),
            height: Some(4_000),
            protected: handle == 12,
            has_thumbnail: true,
        }
    }

    #[test]
    fn fingerprints_cover_every_handle_and_the_free_space() {
        let base = Fingerprint::new(&[3, 1, 2], 500);
        assert_eq!(
            base,
            Fingerprint::new(&[1, 2, 3, 3, 2], 500),
            "order and repeats"
        );
        assert_eq!(base.objects(), 3);
        assert_eq!(base.handles, [1, 2, 3]);
        assert_ne!(base, Fingerprint::new(&[1, 2, 4], 500), "another handle");
        assert_ne!(base, Fingerprint::new(&[1, 2], 500), "one fewer");
        assert_ne!(base, Fingerprint::new(&[1, 2, 3], 501), "free space");
    }

    #[tokio::test]
    async fn a_listing_is_reused_only_with_the_same_fingerprint() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = Cache::new(tmp.path().join("media")).unwrap();
        let fingerprint = Fingerprint::new(&[1, 2, 11, 12], 64_000);
        let listing = SavedListing {
            fingerprint: fingerprint.clone(),
            files: vec![file(11, "R0000011.JPG"), file(12, "R0000012.DNG")],
            folders: vec![1, 2],
        };
        let key = "25fb-2123-0001234";
        assert_eq!(
            cache.saved_listing(key, 0x0008_0001, &fingerprint).await,
            None
        );
        cache.save_listing(key, 0x0008_0001, listing.clone()).await;

        assert_eq!(
            cache.saved_listing(key, 0x0008_0001, &fingerprint).await,
            Some(listing)
        );
        let path = cache.listing_path(key, 0x0008_0001);
        assert!(
            path.ends_with("25fb-2123-0001234/00080001/listing.json"),
            "{path:?}"
        );

        // A new handle, a different free space, another storage or camera: not reused.
        for (key, storage, fingerprint) in [
            (
                key,
                0x0008_0001,
                Fingerprint::new(&[1, 2, 11, 12, 13], 64_000),
            ),
            (key, 0x0008_0001, Fingerprint::new(&[1, 2, 11, 12], 63_000)),
            (key, 0x0001_0001, fingerprint.clone()),
            ("25fb-2123-other", 0x0008_0001, fingerprint.clone()),
        ] {
            assert_eq!(cache.saved_listing(key, storage, &fingerprint).await, None);
        }

        // A broken file or another version is a miss, not an error.
        std::fs::write(&path, b"{ not json").unwrap();
        assert_eq!(
            cache.saved_listing(key, 0x0008_0001, &fingerprint).await,
            None
        );
        let other_version = serde_json::json!({
            "version": LISTING_VERSION + 1,
            "storageId": 0x0008_0001,
            "listing": { "fingerprint": fingerprint, "files": [], "folders": [] },
        });
        std::fs::write(&path, other_version.to_string()).unwrap();
        assert_eq!(
            cache.saved_listing(key, 0x0008_0001, &fingerprint).await,
            None
        );
    }

    #[tokio::test]
    async fn using_a_listing_keeps_it_from_ageing_out() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = Cache::new(tmp.path().join("media")).unwrap();
        let fingerprint = Fingerprint::new(&[7], 1);
        cache
            .save_listing(
                "cam",
                1,
                SavedListing {
                    fingerprint: fingerprint.clone(),
                    files: vec![file(7, "IMG_0007.JPG")],
                    folders: Vec::new(),
                },
            )
            .await;
        let path = cache.listing_path("cam", 1);
        let old = filetime::FileTime::from_unix_time(1_000_000, 0);
        filetime::set_file_mtime(&path, old).unwrap();
        assert!(cache.saved_listing("cam", 1, &fingerprint).await.is_some());
        let touched =
            filetime::FileTime::from_last_modification_time(&std::fs::metadata(&path).unwrap());
        assert!(touched > old);
    }
}
