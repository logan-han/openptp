//! On-disk cache for thumbnails, previews, metadata and whole downloaded files, so the
//! camera is read once per file per kind, and again in later sessions.
//!
//! PTP object handles are only promised to mean the same object within one session: after a
//! card is formatted, or with another card in the same camera, a new photo can get the handle,
//! name and size an old one had. So an entry is named after everything ObjectInfo says that
//! tells two photos apart (camera, storage, handle, size, parent folder, capture and
//! modification times, filename), which keeps thumbnails, previews and metadata of one photo
//! from showing up for another. That still isn't proof for anything that ends in deleting
//! from the camera: a cached original is only trusted for that when it was downloaded during
//! the current connection (see `MediaService::begin_connection`).
//!
//! Layout: `root/<camera key>/<storage id hex>/<handle>-<size>-<identity>-<filename>.<kind
//! suffix>`, where `<identity>` is a hash of the parent folder and the times, with suffixes
//! `thumb.jpg`, `preview.jpg`, `meta.json` and `orig.<extension>` (originals keep their
//! extension last so they open in the right app). Camera keys and filenames are reduced to
//! ASCII letters, digits, `.`, `-` and `_`; when that loses anything, a hash of the real name
//! is appended so two names never share an entry. Entries are written to a hidden temp file
//! and renamed into place, so a reader never sees half an entry. Originals are flushed to
//! disk before the rename, because transfers may copy them instead of downloading again.
//!
//! Each storage's folder also keeps the listing saved for the next connection
//! (`listing.json`, see `listing`).

pub(crate) mod fsutil;
mod inflight;
mod listing;
mod prune;

use std::future::Future;
use std::io;
use std::path::{Path, PathBuf};

use tracing::warn;

use crate::error::{CoreError, CoreResult, ErrorKind};
use crate::model::CameraFile;

use self::fsutil::blocking;
pub(crate) use self::inflight::InFlight;
pub use self::listing::{Fingerprint, SavedListing};

/// Longest filename part of an entry name, in bytes (before the hash).
const MAX_NAME_PART: usize = 96;
/// Longest extension kept at the end of an original's entry name.
const MAX_ORIGINAL_EXTENSION: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CacheKind {
    /// Oriented grid thumbnail (JPEG).
    Thumb,
    /// Oriented viewer preview (JPEG).
    Preview,
    /// `ItemMetadata` as JSON.
    Meta,
    /// The original file, byte for byte.
    Original,
}

impl CacheKind {
    /// Every kind, for going through all of a file's entries.
    pub const ALL: [CacheKind; 4] = [
        CacheKind::Thumb,
        CacheKind::Preview,
        CacheKind::Meta,
        CacheKind::Original,
    ];
}

pub struct Cache {
    root: PathBuf,
    making: InFlight<Vec<u8>>,
}

impl Cache {
    /// Create (if needed) and use `root`, e.g. `<app cache dir>/media`.
    pub fn new(root: PathBuf) -> CoreResult<Cache> {
        std::fs::create_dir_all(&root).map_err(|err| {
            CoreError::new(ErrorKind::Io, "Couldn't create OpenPTP's cache folder.")
                .with_detail(format!("{}: {err}", root.display()))
        })?;
        Ok(Cache {
            root,
            making: InFlight::default(),
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Deterministic path for an entry; safe characters only.
    pub fn path_for(&self, kind: CacheKind, camera_key: &str, file: &CameraFile) -> PathBuf {
        self.root
            .join(camera_dir(camera_key))
            .join(format!("{:08x}", file.storage_id))
            .join(entry_name(kind, file))
    }

    /// Read an entry if present.
    ///
    /// Empty files are misses (a crash can leave one), and an `Original` only counts when its
    /// size matches `file.size` (any size when the camera didn't report an exact one).
    pub async fn get(
        &self,
        kind: CacheKind,
        camera_key: &str,
        file: &CameraFile,
    ) -> Option<Vec<u8>> {
        let path = self.path_for(kind, camera_key, file);
        read_entry(&path, expected_len(kind, file)).await
    }

    /// Write atomically (temp file + rename).
    ///
    /// An `Original` must be exactly `file.size` bytes (when that is an exact size) and is
    /// flushed to disk before the rename.
    pub async fn put(
        &self,
        kind: CacheKind,
        camera_key: &str,
        file: &CameraFile,
        bytes: &[u8],
    ) -> CoreResult<PathBuf> {
        if let Some(expected) = expected_len(kind, file) {
            if bytes.len() as u64 != expected {
                return Err(
                    CoreError::internal("The downloaded file doesn't match its size.").with_detail(
                        format!(
                            "refusing to cache {} bytes as {} ({expected} bytes)",
                            bytes.len(),
                            file.filename
                        ),
                    ),
                );
            }
        }
        let path = self.path_for(kind, camera_key, file);
        store(&path, bytes.to_vec(), kind == CacheKind::Original).await?;
        Ok(path)
    }

    /// Return the cached bytes or run `make` exactly once even if many callers ask for the
    /// same entry concurrently (in-flight de-duplication); the result is stored on success.
    ///
    /// Callers waiting on someone else's `make` get its result, errors included; the next
    /// caller after a failure tries again. A result that can't be stored is still returned.
    pub async fn get_or_make<F, Fut>(
        &self,
        kind: CacheKind,
        camera_key: &str,
        file: &CameraFile,
        make: F,
    ) -> CoreResult<Vec<u8>>
    where
        F: FnOnce() -> Fut + Send,
        Fut: Future<Output = CoreResult<Vec<u8>>> + Send,
    {
        let path = self.path_for(kind, camera_key, file);
        let expected = expected_len(kind, file);
        if let Some(bytes) = read_entry(&path, expected).await {
            return Ok(bytes);
        }
        self.making
            .run(&path, None, || async {
                // Another leader may have finished between the miss above and now.
                if let Some(bytes) = read_entry(&path, expected).await {
                    return Ok(bytes);
                }
                let bytes = make().await?;
                if expected.is_none_or(|len| bytes.len() as u64 == len) {
                    if let Err(err) = store(&path, bytes.clone(), kind == CacheKind::Original).await
                    {
                        warn!(
                            path = %path.display(),
                            error = %err,
                            detail = ?err.detail,
                            "couldn't store a cache entry"
                        );
                    }
                }
                Ok(bytes)
            })
            .await
    }

    /// Delete everything cached for one file (after it is deleted from the camera).
    pub async fn forget(&self, camera_key: &str, file: &CameraFile) {
        let paths: Vec<PathBuf> = CacheKind::ALL
            .iter()
            .map(|&kind| self.path_for(kind, camera_key, file))
            .collect();
        let removed = blocking(move || {
            for path in paths {
                match std::fs::remove_file(&path) {
                    Ok(()) => {}
                    Err(err) if err.kind() == io::ErrorKind::NotFound => {}
                    Err(err) => {
                        warn!(path = %path.display(), %err, "couldn't forget a cache entry")
                    }
                }
            }
        })
        .await;
        if let Err(err) = removed {
            warn!(error = %err, "couldn't forget cache entries");
        }
    }

    /// Evict least-recently-modified `Original` entries until those total at most
    /// `max_original_bytes`, and drop anything older than `max_age_days`.
    ///
    /// Originals have their modification time refreshed whenever they are reused, so this is
    /// least recently used. Temp files go once untouched for an hour, never sooner (a
    /// download writes to its temp file continuously), and folders left empty are removed.
    /// Files the cache doesn't recognise only age out.
    pub async fn prune(&self, max_original_bytes: u64, max_age_days: u64) -> CoreResult<()> {
        let root = self.root.clone();
        let stats = blocking(move || {
            prune::prune(
                &root,
                max_original_bytes,
                max_age_days,
                std::time::SystemTime::now(),
            )
        })
        .await?
        .map_err(|err| {
            CoreError::new(ErrorKind::Io, "Couldn't tidy up OpenPTP's cache folder.")
                .with_detail(format!("{}: {err}", self.root.display()))
        })?;
        tracing::debug!(
            removed = stats.removed,
            freed_bytes = stats.freed_bytes,
            originals_kept_bytes = stats.originals_kept_bytes,
            "pruned the cache"
        );
        Ok(())
    }

    /// The cached original when it is complete (its size matches the catalogue; when the
    /// camera reported no exact size, any entry that isn't empty, since one is only renamed
    /// into place after its download finished). Touches its modification time, which `prune`
    /// uses as the last-used time.
    pub(crate) async fn complete_original(
        &self,
        camera_key: &str,
        file: &CameraFile,
    ) -> Option<PathBuf> {
        let path = self.path_for(CacheKind::Original, camera_key, file);
        let size = file.exact_size();
        let found = path.clone();
        let complete = blocking(move || {
            let complete = std::fs::metadata(&found).is_ok_and(|m| {
                m.is_file()
                    && match size {
                        Some(size) => m.len() == size,
                        None => m.len() > 0,
                    }
            });
            if complete {
                if let Err(err) = filetime::set_file_mtime(&found, filetime::FileTime::now()) {
                    tracing::debug!(path = %found.display(), %err, "couldn't refresh a cache entry's time");
                }
            }
            complete
        })
        .await
        .unwrap_or(false);
        complete.then_some(path)
    }
}

/// What an entry's length must be, when that is known.
fn expected_len(kind: CacheKind, file: &CameraFile) -> Option<u64> {
    if kind == CacheKind::Original {
        file.exact_size()
    } else {
        None
    }
}

async fn read_entry(path: &Path, expected: Option<u64>) -> Option<Vec<u8>> {
    match tokio::fs::read(path).await {
        Ok(bytes) => {
            let usable = match expected {
                Some(len) => bytes.len() as u64 == len,
                None => !bytes.is_empty(),
            };
            usable.then_some(bytes)
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => None,
        Err(err) => {
            warn!(path = %path.display(), %err, "couldn't read a cache entry");
            None
        }
    }
}

async fn store(path: &Path, bytes: Vec<u8>, durable: bool) -> CoreResult<()> {
    let target = path.to_path_buf();
    blocking(move || fsutil::write_atomic(&target, &bytes, durable))
        .await?
        .map_err(|err| {
            CoreError::new(ErrorKind::Io, "Couldn't save to OpenPTP's cache folder.")
                .with_detail(format!("{}: {err}", path.display()))
        })
}

/// The name of a camera's folder, or file, in what OpenPTP keeps on disk.
pub(crate) fn camera_dir(camera_key: &str) -> String {
    let name = safe_name(camera_key);
    if name.is_empty() {
        "camera".to_owned()
    } else {
        name
    }
}

fn entry_name(kind: CacheKind, file: &CameraFile) -> String {
    let name = safe_name(&file.filename);
    let name = if name.is_empty() { "file" } else { &name };
    let suffix = match kind {
        CacheKind::Thumb => "thumb.jpg".to_owned(),
        CacheKind::Preview => "preview.jpg".to_owned(),
        CacheKind::Meta => "meta.json".to_owned(),
        CacheKind::Original => match original_extension(&file.filename) {
            Some(ext) => format!("orig.{ext}"),
            None => "orig".to_owned(),
        },
    };
    format!(
        "{}-{}-{:016x}-{name}.{suffix}",
        file.handle,
        file.size,
        identity(file)
    )
}

/// A hash of what tells two objects with the same handle, size and name apart: the parent
/// folder (handle and path) and the capture and modification times from ObjectInfo. A photo
/// taken after the card was formatted, or on another card, gets a different one even when
/// the camera hands it the old photo's handle.
fn identity(file: &CameraFile) -> u64 {
    let mut bytes = file.parent.to_le_bytes().to_vec();
    for part in [
        Some(file.folder.as_str()),
        file.captured_at.as_deref(),
        file.modified_at.as_deref(),
    ] {
        // 0xFF never occurs in UTF-8, so the parts can't run into each other; the marker after
        // it keeps a missing time apart from an empty one.
        bytes.push(0xFF);
        match part {
            Some(text) => {
                bytes.push(1);
                bytes.extend_from_slice(text.as_bytes());
            }
            None => bytes.push(0),
        }
    }
    fnv1a(&bytes)
}

/// ASCII letters, digits, `.`, `-` and `_` from `raw`, other characters as `_`, at most
/// `MAX_NAME_PART` bytes; when anything was changed, `~` and a hash of `raw` follow so
/// different names stay different.
fn safe_name(raw: &str) -> String {
    let mut out: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    // A leading dot would hide the entry; dots alone would be "." or "..".
    if out.starts_with('.') {
        out.replace_range(..1, "_");
    }
    let lossy = out != raw || out.len() > MAX_NAME_PART;
    out.truncate(MAX_NAME_PART);
    if lossy && !raw.is_empty() {
        out.push_str(&format!("~{:016x}", fnv1a(raw.as_bytes())));
    }
    out
}

/// A short alphanumeric extension of the camera's filename, kept so the cached original
/// opens with the right app.
fn original_extension(filename: &str) -> Option<&str> {
    let (stem, ext) = filename.rsplit_once('.')?;
    (!stem.is_empty()
        && !ext.is_empty()
        && ext.len() <= MAX_ORIGINAL_EXTENSION
        && ext.chars().all(|c| c.is_ascii_alphanumeric()))
    .then_some(ext)
}

/// FNV-1a: stable across Rust versions and platforms (unlike `DefaultHasher`), which matters
/// for names that must be the same on every run.
fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, &b| {
        (hash ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

/// Which kind of entry a file in the cache is, from its name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EntryKind {
    Entry(CacheKind),
    /// A temp file being written (or left by a crash).
    Temp,
    /// Not something the cache wrote.
    Unknown,
}

fn entry_kind(name: &str) -> EntryKind {
    if name.starts_with('.') {
        return if name.ends_with(fsutil::TEMP_SUFFIX) {
            EntryKind::Temp
        } else {
            EntryKind::Unknown
        };
    }
    if !name.starts_with(|c: char| c.is_ascii_digit()) {
        return EntryKind::Unknown;
    }
    let mut parts = name.rsplit('.');
    let last = parts.next().unwrap_or_default();
    let second = parts.next().unwrap_or_default();
    match (second, last) {
        ("thumb", "jpg") => EntryKind::Entry(CacheKind::Thumb),
        ("preview", "jpg") => EntryKind::Entry(CacheKind::Preview),
        ("meta", "json") => EntryKind::Entry(CacheKind::Meta),
        ("orig", _) | (_, "orig") => EntryKind::Entry(CacheKind::Original),
        _ => EntryKind::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::FileFormat;

    fn file(handle: u32, size: u64, name: &str) -> CameraFile {
        CameraFile {
            handle,
            storage_id: 0x0008_0001,
            parent: 0,
            folder: "DCIM/100MEDIA".into(),
            filename: name.into(),
            format: FileFormat::from_filename(name),
            size,
            captured_at: None,
            modified_at: None,
            width: None,
            height: None,
            protected: false,
            has_thumbnail: false,
        }
    }

    #[test]
    fn entry_names_follow_the_layout() {
        let f = file(42, 1234, "IMG_1234.JPG");
        let id = format!("{:016x}", identity(&f));
        assert_eq!(
            entry_name(CacheKind::Thumb, &f),
            format!("42-1234-{id}-IMG_1234.JPG.thumb.jpg")
        );
        assert_eq!(
            entry_name(CacheKind::Preview, &f),
            format!("42-1234-{id}-IMG_1234.JPG.preview.jpg")
        );
        assert_eq!(
            entry_name(CacheKind::Meta, &f),
            format!("42-1234-{id}-IMG_1234.JPG.meta.json")
        );
        assert_eq!(
            entry_name(CacheKind::Original, &f),
            format!("42-1234-{id}-IMG_1234.JPG.orig.JPG")
        );
        let readme = file(1, 2, "README");
        assert_eq!(
            entry_name(CacheKind::Original, &readme),
            format!("1-2-{:016x}-README.orig", identity(&readme))
        );
    }

    #[test]
    fn another_photo_with_the_same_handle_size_and_name_gets_its_own_entries() {
        let mut old = file(3, 50_000, "DSC00001.ARW");
        old.captured_at = Some("2026-10-01T09:00:00".into());
        old.modified_at = old.captured_at.clone();
        let later = |change: &dyn Fn(&mut CameraFile)| {
            let mut new = old.clone();
            change(&mut new);
            new
        };
        let others = [
            later(&|f| f.captured_at = Some("2026-11-03T10:00:00".into())),
            later(&|f| f.modified_at = Some("2026-11-03T10:00:00".into())),
            later(&|f| f.captured_at = None),
            later(&|f| f.modified_at = Some(String::new())),
            later(&|f| f.parent = 7),
            later(&|f| f.folder = "DCIM/101MEDIA".into()),
        ];
        for new in &others {
            for kind in CacheKind::ALL {
                assert_ne!(entry_name(kind, &old), entry_name(kind, new), "{new:?}");
            }
        }
        // The same photo keeps its entries from one session to the next.
        assert_eq!(
            entry_name(CacheKind::Thumb, &old),
            entry_name(CacheKind::Thumb, &old.clone())
        );
        // A time in one field never reads as the same time in the other.
        let captured_only = later(&|f| f.modified_at = None);
        let modified_only = later(&|f| f.captured_at = None);
        assert_ne!(identity(&captured_only), identity(&modified_only));
    }

    #[test]
    fn unsafe_names_get_a_hash() {
        let a = safe_name("写真.JPG");
        let b = safe_name("寫真.JPG");
        assert_ne!(a, b, "different names never share an entry");
        assert!(a.starts_with("__.JPG~"), "{a}");
        assert!(a
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-~".contains(c)));
        assert_eq!(safe_name("IMG_1234.JPG"), "IMG_1234.JPG");
        assert!(safe_name("../x").starts_with("_._x~"));
        let long = safe_name(&"x".repeat(500));
        assert!(long.len() <= MAX_NAME_PART + 17);
        assert_ne!(long, safe_name(&"x".repeat(501)));
        assert!(!safe_name(".hidden").starts_with('.'));
    }

    #[test]
    fn path_separators_never_survive() {
        for raw in ["../../etc", "a/b", "a\\b", "..", ".", ""] {
            let name = safe_name(raw);
            assert!(
                !name.contains('/') && !name.contains('\\'),
                "{raw:?} -> {name}"
            );
            assert_ne!(name, "..");
            assert_ne!(name, ".");
        }
        assert_eq!(camera_dir(""), "camera");
        assert_eq!(camera_dir("demo-DEMO0001"), "demo-DEMO0001");
        assert!(!camera_dir("../usb").contains('/'));
    }

    #[test]
    fn entry_kinds_are_recognised_from_names() {
        let f = file(42, 1234, "IMG_1234.JPG");
        for kind in CacheKind::ALL {
            assert_eq!(entry_kind(&entry_name(kind, &f)), EntryKind::Entry(kind));
        }
        // Camera names that look like suffixes don't confuse the classification.
        for name in ["X.thumb.jpg", "Y.orig", "Z.meta.json", "W.thumb"] {
            assert_eq!(
                entry_kind(&entry_name(CacheKind::Original, &file(1, 1, name))),
                EntryKind::Entry(CacheKind::Original),
                "{name}"
            );
            assert_eq!(
                entry_kind(&entry_name(CacheKind::Thumb, &file(1, 1, name))),
                EntryKind::Entry(CacheKind::Thumb),
                "{name}"
            );
        }
        assert_eq!(
            entry_kind(".42-1-0123456789abcdef-R.JPG.thumb.jpg.123-0.tmp"),
            EntryKind::Temp
        );
        // Entries named before the identity hash existed are still recognised (and age out).
        assert_eq!(
            entry_kind("42-1234-IMG_1234.JPG.orig.JPG"),
            EntryKind::Entry(CacheKind::Original)
        );
        assert_eq!(entry_kind(".DS_Store"), EntryKind::Unknown);
        assert_eq!(entry_kind("notes.txt"), EntryKind::Unknown);
    }

    #[test]
    fn hashes_are_stable() {
        // Pinned so cache names stay the same across releases.
        assert_eq!(fnv1a(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv1a(b"a"), 0xaf63_dc4c_8601_ec8c);
    }
}
