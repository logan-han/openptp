//! Thumbnails, previews, originals and metadata for camera files, cached.
//!
//! Thumbnail pipeline (cheapest first):
//! 1. Cache hit.
//! 2. If the camera can read ranges: read the head of the file once (128 KiB of a JPEG,
//!    256 KiB of a RAW file); take EXIF orientation + summary and the crop source size from it
//!    (store `Meta`), and the embedded thumbnail.
//! 3. Else / no embedded thumbnail: `Camera::camera_thumbnail` (PTP GetThumb).
//! 4. Else, for previewable formats: the full preview path, downscaled.
//!
//! The result is oriented and re-encoded (`imaging::render_jpeg`, `THUMB_MAX_EDGE`).
//!
//! Preview: JPEG/PNG = original (downloaded into the cache as `Original`, reused by
//! transfers and crops) rendered oriented at `PREVIEW_MAX_EDGE`; RAW = largest embedded
//! preview with the RAW file's orientation. Other formats: `Err(Unsupported)`.
//!
//! Full size (100% zoom): the same picture, not re-encoded, with its orientation.
//!
//! Details:
//! - The head is only read for formats that can carry EXIF (JPEG, RAW and TIFF), and for PNG
//!   metadata (its size). When the original is already cached, its head is read from disk
//!   instead.
//! - A RAW file's preview is found from its first 256 KiB, or its first 1 MiB when those don't
//!   say, and only the largest preview's bytes are fetched with ranged reads. The whole file is
//!   downloaded instead when the camera can't read ranges, nothing says where a preview is, or
//!   the located one doesn't decode.
//! - When nothing can produce a thumbnail (a video without a camera thumbnail), that is
//!   remembered for the rest of the run so the camera isn't asked again on every scroll.
//! - Image decoding and encoding runs on the blocking thread pool.
//!
//! Connections: cached originals outlive the session that downloaded them, but PTP object
//! handles don't, so the cache can't prove an entry is the camera's file now (see `cache`).
//! The service remembers which originals it downloaded and checked during the current
//! connection; transfers copy only those ([`MediaService::connection_original`]) and a crop
//! that deletes the originals uses [`MediaService::fresh_original`]. The app calls
//! [`MediaService::begin_connection`] whenever a camera connection opens. Until the first
//! call nothing counts as downloaded this connection, so a service the app never tells about
//! connections downloads again rather than trust an old copy.

use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use tracing::{debug, warn};

use crate::cache::fsutil::{self, blocking, Checksum, ChunkWriter, FileStamp, LocalOp, Written};
use crate::cache::{Cache, CacheKind, InFlight};
use crate::camera::Camera;
use crate::cancel::CancelToken;
use crate::error::{CoreError, CoreResult, ErrorKind};
use crate::imaging::{self, PreviewLocation, PREVIEW_MAX_EDGE, THUMB_MAX_EDGE};
use crate::model::{CameraFile, ExifSummary, FileFormat, ItemMetadata};

/// Bytes read from the start of a JPEG for its EXIF, orientation and embedded thumbnail, which
/// live in its first segments.
const JPEG_HEAD_LEN: u32 = 128 * 1024;
/// The same for RAW files, whose thumbnail can be large: the Ricoh GR's DNGs keep a 256x171 RGB
/// one of about 131 KB after their IFDs.
const RAW_HEAD_LEN: u32 = 256 * 1024;
/// A PNG's size is in its IHDR chunk, straight after the signature.
const PNG_HEAD_LEN: u32 = 64;
/// Bytes read from the start of a RAW file to find its previews. The first is enough for most;
/// some keep what points at their previews further in.
const PREVIEW_HEAD_LENS: [u32; 2] = [256 * 1024, 1024 * 1024];
const THUMB_QUALITY: u8 = 82;
const PREVIEW_QUALITY: u8 = 88;
const FULL_SIZE_QUALITY: u8 = 95;
/// An embedded preview larger than this is implausible: the tags are wrong, so the whole
/// file is read instead.
const MAX_PREVIEW_SPAN: u64 = 64 * 1024 * 1024;
/// Ranged reads are split into windows of this size, so other requests (thumbnails for the
/// grid) get the camera in between.
const RANGE_WINDOW: u32 = 4 * 1024 * 1024;
/// Times `original` looks again when a shared download ended without a usable file.
const ORIGINAL_ATTEMPTS: usize = 3;

const PREVIEW_UNSUPPORTED: &str = "Preview isn't available for this file type.";

pub struct MediaService {
    cache: Arc<Cache>,
    /// Originals being downloaded into the cache, shared by concurrent callers.
    downloads: InFlight<Downloaded>,
    /// Thumbnail entries known to be impossible this run.
    no_thumbnail: Mutex<HashSet<PathBuf>>,
    /// Originals downloaded during the current connection.
    connection: Mutex<Connection>,
}

/// What the service knows about the current camera connection.
#[derive(Debug, Default)]
struct Connection {
    /// How many connections have begun; 0 before the first.
    epoch: u64,
    /// Cache entries downloaded and size-checked during this connection, with the file each
    /// was then and the checksum of what the camera sent. An entry replaced since (a newer
    /// download, another program) no longer matches its stamp.
    verified: HashMap<PathBuf, (FileStamp, Checksum)>,
}

/// A finished download into the cache: the connection it started in, the file it made and the
/// checksum of what the camera sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Downloaded {
    epoch: u64,
    stamp: Option<FileStamp>,
    checksum: Checksum,
}

impl MediaService {
    pub fn new(cache: Arc<Cache>) -> MediaService {
        MediaService {
            cache,
            downloads: InFlight::default(),
            no_thumbnail: Mutex::new(HashSet::new()),
            connection: Mutex::new(Connection::default()),
        }
    }

    pub fn cache(&self) -> &Arc<Cache> {
        &self.cache
    }

    /// A camera connection has opened: originals downloaded before now no longer count as
    /// this connection's, so transfers and crops that delete originals download them again
    /// instead of trusting the cached copy. Call it on every connect, before the new
    /// connection's first request. Downloads still running from the old connection don't
    /// count for the new one either.
    pub fn begin_connection(&self) {
        let mut connection = self.lock_connection();
        connection.epoch += 1;
        connection.verified.clear();
        debug!(
            connection = connection.epoch,
            "a new camera connection; cached originals need downloading again before a delete"
        );
    }

    /// Oriented JPEG thumbnail, or `None` when nothing can be produced (e.g. a video without
    /// a camera thumbnail).
    ///
    /// Files that don't decode also give `None` (the grid shows a placeholder). Errors mean
    /// the camera or the file is gone, or the camera failed in a way worth retrying.
    pub async fn thumbnail(
        &self,
        cam: &dyn Camera,
        file: &CameraFile,
    ) -> CoreResult<Option<Vec<u8>>> {
        let key = cam.cache_key();
        let marker = self.cache.path_for(CacheKind::Thumb, &key, file);
        if self.lock_no_thumbnail().contains(&marker) {
            return Ok(None);
        }
        let made = self
            .cache
            .get_or_make(CacheKind::Thumb, &key, file, || {
                self.make_thumbnail(cam, &key, file)
            })
            .await;
        match made {
            Ok(jpeg) => Ok(Some(jpeg)),
            Err(err) if matches!(err.kind, ErrorKind::Unsupported | ErrorKind::Image) => {
                debug!(
                    file = %file.filename,
                    error = %err,
                    detail = ?err.detail,
                    "no thumbnail for this file"
                );
                self.lock_no_thumbnail().insert(marker);
                Ok(None)
            }
            Err(err) => Err(err),
        }
    }

    /// Oriented JPEG preview for the viewer / crop editor.
    pub async fn preview(&self, cam: &dyn Camera, file: &CameraFile) -> CoreResult<Vec<u8>> {
        if !file.format.is_previewable() {
            return Err(CoreError::unsupported(PREVIEW_UNSUPPORTED)
                .with_detail(format!("{} is {:?}", file.filename, file.format)));
        }
        let key = cam.cache_key();
        self.cache
            .get_or_make(CacheKind::Preview, &key, file, || {
                self.make_preview(cam, &key, file)
            })
            .await
    }

    /// The picture for showing at 100%, every pixel as the camera saved it: a JPEG file's own, or
    /// the largest JPEG inside a RAW file, with an EXIF orientation that says how to turn it. A
    /// PNG comes as a JPEG of the same size. It isn't cached: a JPEG's original already is, since
    /// its preview came from there, and the one in a RAW file is a few MB to read again.
    pub async fn full_size(&self, cam: &dyn Camera, file: &CameraFile) -> CoreResult<Vec<u8>> {
        if !file.format.is_previewable() {
            return Err(CoreError::unsupported(PREVIEW_UNSUPPORTED)
                .with_detail(format!("{} is {:?}", file.filename, file.format)));
        }
        let key = cam.cache_key();
        if file.format == FileFormat::Png {
            return self
                .with_picture(cam, &key, file, |bytes, orientation| {
                    imaging::render_jpeg(bytes, orientation, u32::MAX, FULL_SIZE_QUALITY)
                })
                .await;
        }
        self.with_picture(cam, &key, file, imaging::full_size_jpeg)
            .await
    }

    /// Path to the complete original in the cache, downloading it (verified against
    /// `file.size`) when missing. Concurrent callers share one download.
    ///
    /// The cached copy may come from an earlier connection; anything that deletes from the
    /// camera afterwards uses [`MediaService::fresh_original`] instead. The download goes to a
    /// temp file next to the entry and is renamed into place once it is complete and flushed
    /// to disk. A caller whose `cancel` fires while it waits on someone else's download
    /// returns `Cancelled`; the download itself stops only for the token of the caller that
    /// started it (between chunks, removing the temp file).
    pub async fn original(
        &self,
        cam: &dyn Camera,
        file: &CameraFile,
        cancel: &CancelToken,
    ) -> CoreResult<PathBuf> {
        let key = cam.cache_key();
        let path = self.cache.path_for(CacheKind::Original, &key, file);
        for _ in 0..ORIGINAL_ATTEMPTS {
            if let Some(found) = self.cache.complete_original(&key, file).await {
                return Ok(found);
            }
            cancel.check()?;
            self.download_shared(cam, file, &path, cancel).await?;
        }
        Err(vanished(&path))
    }

    /// Like [`MediaService::original`], but the copy is one downloaded during the current
    /// connection: the cached copy when this connection downloaded it, else a new download
    /// that replaces it. For crops that delete the originals afterwards.
    pub async fn fresh_original(
        &self,
        cam: &dyn Camera,
        file: &CameraFile,
        cancel: &CancelToken,
    ) -> CoreResult<PathBuf> {
        let key = cam.cache_key();
        let path = self.cache.path_for(CacheKind::Original, &key, file);
        for _ in 0..ORIGINAL_ATTEMPTS {
            if let Some(found) = self.connection_original(&key, file).await {
                return Ok(found);
            }
            cancel.check()?;
            let started = self.epoch();
            let Some(downloaded) = self.download_shared(cam, file, &path, cancel).await? else {
                continue;
            };
            // A download that began in this connection is the camera's file now, even before
            // the first connection began (when nothing is recorded); one that began earlier
            // isn't, so look again.
            if downloaded.epoch == started && started == self.epoch() {
                let at = path.clone();
                let now = blocking(move || fsutil::stamp_at(&at)).await?;
                if downloaded.stamp.is_none() || downloaded.stamp == now {
                    return Ok(path);
                }
            }
        }
        Err(vanished(&path))
    }

    /// The cached original, when it was downloaded and size-checked during the current
    /// connection and hasn't been replaced since; never downloads. Transfers copy only from
    /// these, since an entry from an earlier connection can hold another photo that had the
    /// same handle.
    pub async fn connection_original(
        &self,
        camera_key: &str,
        file: &CameraFile,
    ) -> Option<PathBuf> {
        self.checked_original(camera_key, file)
            .await
            .map(|(path, _)| path)
    }

    /// [`MediaService::connection_original`] with the checksum of what the camera sent, to
    /// check a copy made from it.
    pub(crate) async fn checked_original(
        &self,
        camera_key: &str,
        file: &CameraFile,
    ) -> Option<(PathBuf, Checksum)> {
        let path = self.cache.path_for(CacheKind::Original, camera_key, file);
        let (stamp, checksum) = self.lock_connection().verified.get(&path).copied()?;
        let found = self.cache.complete_original(camera_key, file).await?;
        let at = found.clone();
        let now = blocking(move || fsutil::stamp_at(&at)).await.ok()??;
        (now == stamp).then_some((found, checksum))
    }

    /// Download `file` into the cache entry at `path`, or wait for the download another
    /// caller started. `None` when the download that ran was someone else's and they
    /// cancelled it (this caller can try again).
    async fn download_shared(
        &self,
        cam: &dyn Camera,
        file: &CameraFile,
        path: &Path,
        cancel: &CancelToken,
    ) -> CoreResult<Option<Downloaded>> {
        let shared = self
            .downloads
            .run(path, Some(cancel), || async {
                let epoch = self.epoch();
                let (stamp, checksum) = download_into_cache(cam, file, path, cancel).await?;
                let downloaded = Downloaded {
                    epoch,
                    stamp,
                    checksum,
                };
                self.note_downloaded(path, downloaded);
                Ok(downloaded)
            })
            .await;
        match shared {
            Ok(downloaded) => Ok(Some(downloaded)),
            // Whoever started the shared download cancelled it; this caller didn't.
            Err(err) if err.is_cancelled() && !cancel.is_cancelled() => Ok(None),
            Err(err) => Err(err),
        }
    }

    /// Remember a download, if the connection it began in is still the current one.
    fn note_downloaded(&self, path: &Path, downloaded: Downloaded) {
        let mut connection = self.lock_connection();
        if downloaded.epoch == 0 || connection.epoch != downloaded.epoch {
            return;
        }
        match downloaded.stamp {
            Some(stamp) => {
                connection
                    .verified
                    .insert(path.to_path_buf(), (stamp, downloaded.checksum));
            }
            None => {
                connection.verified.remove(path);
            }
        }
    }

    fn epoch(&self) -> u64 {
        self.lock_connection().epoch
    }

    fn lock_connection(&self) -> MutexGuard<'_, Connection> {
        self.connection
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// File info plus EXIF summary and crop source size (from the cached head/original when
    /// possible).
    ///
    /// Order: the `Meta` entry the thumbnail pipeline stored, else the head of the cached
    /// original, else a ranged read of the head (stored as `Meta`). When none of that works
    /// (the camera can't read ranges, the format has no EXIF) the result has file info only.
    /// The file info is always `file` as given, so it reflects the current catalogue.
    pub async fn metadata(&self, cam: &dyn Camera, file: &CameraFile) -> CoreResult<ItemMetadata> {
        let key = cam.cache_key();
        if let Some(json) = self.cache.get(CacheKind::Meta, &key, file).await {
            match serde_json::from_slice::<ItemMetadata>(&json) {
                Ok(cached) => {
                    return Ok(ItemMetadata {
                        file: file.clone(),
                        ..cached
                    })
                }
                Err(err) => {
                    debug!(file = %file.filename, %err, "ignoring an unreadable metadata entry")
                }
            }
        }
        let file_only = || HeadFacts::default().metadata(file);
        if !carries_exif(file.format) && file.format != FileFormat::Png {
            return Ok(file_only());
        }
        let Some(head) = self.head(cam, &key, file, head_len(file.format)).await? else {
            return Ok(file_only());
        };
        let format = file.format;
        let facts = blocking(move || HeadFacts::read(&head, format)).await?;
        self.remember(&key, file, &facts).await;
        Ok(facts.metadata(file))
    }

    /// Forget everything cached for a file that is no longer on the camera.
    pub async fn forget(&self, camera_key: &str, file: &CameraFile) {
        let marker = self.cache.path_for(CacheKind::Thumb, camera_key, file);
        self.lock_no_thumbnail().remove(&marker);
        let original = self.cache.path_for(CacheKind::Original, camera_key, file);
        self.lock_connection().verified.remove(&original);
        self.cache.forget(camera_key, file).await;
    }

    async fn make_thumbnail(
        &self,
        cam: &dyn Camera,
        key: &str,
        file: &CameraFile,
    ) -> CoreResult<Vec<u8>> {
        let mut orientation = None;
        if carries_exif(file.format) {
            if let Some(head) = self.head(cam, key, file, head_len(file.format)).await? {
                let format = file.format;
                let probe = blocking(move || probe_head(&head, format)).await?;
                self.remember(key, file, &probe.facts).await;
                orientation = probe.orientation;
                if let Some(thumb) = probe.thumbnail {
                    return Ok(thumb);
                }
            }
        }

        match cam.camera_thumbnail(file.handle).await {
            Ok(Some(stored)) => {
                // Camera thumbnails are stored unrotated; without a head, the thumbnail's
                // own EXIF (rarely present) is the only hint.
                let rendered = blocking(move || {
                    let turn = orientation
                        .or_else(|| imaging::orientation_of(&stored))
                        .unwrap_or(1);
                    imaging::render_jpeg(&stored, turn, THUMB_MAX_EDGE, THUMB_QUALITY)
                })
                .await?;
                match rendered {
                    Ok(thumb) => return Ok(thumb),
                    Err(err) => debug!(
                        file = %file.filename,
                        error = %err,
                        "the camera's thumbnail didn't decode"
                    ),
                }
            }
            Ok(None) => {}
            Err(err) if ends_pipeline(&err) => return Err(err),
            Err(err) => warn!(
                file = %file.filename,
                error = %err,
                detail = ?err.detail,
                "the camera couldn't send its thumbnail"
            ),
        }

        if file.format.is_previewable() {
            let preview = self.preview(cam, file).await?;
            return blocking(move || {
                imaging::render_jpeg(&preview, 1, THUMB_MAX_EDGE, THUMB_QUALITY)
            })
            .await?;
        }
        Err(
            CoreError::unsupported("There's no thumbnail for this file.").with_detail(format!(
                "{} ({:?}): no embedded or camera thumbnail",
                file.filename, file.format
            )),
        )
    }

    async fn make_preview(
        &self,
        cam: &dyn Camera,
        key: &str,
        file: &CameraFile,
    ) -> CoreResult<Vec<u8>> {
        self.with_picture(cam, key, file, |bytes, orientation| {
            imaging::render_jpeg(bytes, orientation, PREVIEW_MAX_EDGE, PREVIEW_QUALITY)
        })
        .await
    }

    /// What `make` makes of the picture OpenPTP shows for a file, given how to turn it: the
    /// file itself, or the largest preview inside a RAW file.
    async fn with_picture<F>(
        &self,
        cam: &dyn Camera,
        key: &str,
        file: &CameraFile,
        make: F,
    ) -> CoreResult<Vec<u8>>
    where
        F: Fn(&[u8], u16) -> CoreResult<Vec<u8>> + Copy + Send + 'static,
    {
        if file.format.is_raw() {
            if let Some(found) = self.raw_preview_by_range(cam, key, file).await? {
                match blocking(move || make(&found.jpeg, found.orientation)).await? {
                    Ok(jpeg) => return Ok(jpeg),
                    Err(err) => debug!(
                        file = %file.filename,
                        error = %err,
                        detail = ?err.detail,
                        "the located preview is no use; reading the whole file"
                    ),
                }
            }
        }
        let path = self.original(cam, file, &CancelToken::new()).await?;
        let format = file.format;
        blocking(move || {
            let bytes = std::fs::read(&path)
                .map_err(|err| fsutil::local_error(LocalOp::Read, &path, &err))?;
            if format.is_raw() {
                let found = imaging::raw_preview(&bytes).ok_or_else(|| {
                    CoreError::unsupported("This RAW file has no preview OpenPTP can show.")
                        .with_detail("no decodable JPEG preview in the RAW file")
                })?;
                return make(&found.jpeg, found.orientation);
            }
            let orientation = if format == FileFormat::Jpeg {
                imaging::orientation_of(&bytes).unwrap_or(1)
            } else {
                1
            };
            make(&bytes, orientation)
        })
        .await?
    }

    /// The largest preview inside a RAW file, located from the head of the file and fetched on
    /// its own, so a 40 MB file shows after reading a few hundred KB. `None` when the whole file
    /// is needed instead, or is in the cache already.
    async fn raw_preview_by_range(
        &self,
        cam: &dyn Camera,
        key: &str,
        file: &CameraFile,
    ) -> CoreResult<Option<StoredPreview>> {
        if self.cache.complete_original(key, file).await.is_some() {
            return Ok(None);
        }
        for len in PREVIEW_HEAD_LENS {
            let Some(head) = read_range_or_none(cam, file, 0, len).await? else {
                return Ok(None);
            };
            let whole = (head.len() as u64) < u64::from(len);
            let (head, located) = blocking(move || {
                let (locations, orientation) = imaging::locate_previews(&head);
                let largest = locations.first().copied();
                (head, largest.map(|location| (location, orientation)))
            })
            .await?;
            if let Some((location, orientation)) = located {
                let jpeg = self.fetch_preview(cam, file, head, location).await?;
                return Ok(jpeg.map(|jpeg| StoredPreview {
                    orientation: orientation
                        .or_else(|| imaging::orientation_of(&jpeg))
                        .unwrap_or(1),
                    jpeg,
                }));
            }
            if whole {
                break;
            }
        }
        debug!(file = %file.filename, "the start of the RAW file doesn't say where its preview is");
        Ok(None)
    }

    /// The bytes of a preview at `location`, from the `head` already read or the camera. `None`
    /// when the location can't be right.
    async fn fetch_preview(
        &self,
        cam: &dyn Camera,
        file: &CameraFile,
        head: Vec<u8>,
        location: PreviewLocation,
    ) -> CoreResult<Option<Vec<u8>>> {
        let end = location.offset.saturating_add(location.length);
        if location.length > MAX_PREVIEW_SPAN || (file.size > 0 && end > file.size) {
            debug!(
                file = %file.filename,
                offset = location.offset,
                length = location.length,
                "the RAW file's preview tags don't fit the file"
            );
            return Ok(None);
        }
        if end <= head.len() as u64 {
            // Both ends are within the head, which is far below usize::MAX.
            return Ok(Some(head[location.offset as usize..end as usize].to_vec()));
        }
        read_span(cam, file, location.offset, location.length).await
    }

    /// The first `len` bytes of the file: from the cached original when there is one, else a
    /// ranged read. `None` when the camera can't read ranges or the read failed in a way the
    /// caller can work around.
    async fn head(
        &self,
        cam: &dyn Camera,
        key: &str,
        file: &CameraFile,
        len: u32,
    ) -> CoreResult<Option<Vec<u8>>> {
        if let Some(path) = self.cache.complete_original(key, file).await {
            let from = path.clone();
            match blocking(move || fsutil::read_head(&from, len as usize)).await? {
                Ok(head) => return Ok(Some(head)),
                Err(err) => {
                    debug!(path = %path.display(), %err, "couldn't read the cached original")
                }
            }
        }
        read_range_or_none(cam, file, 0, len).await
    }

    /// Store what a head says about a file as its `Meta` entry.
    async fn remember(&self, key: &str, file: &CameraFile, facts: &HeadFacts) {
        let meta = facts.clone().metadata(file);
        let stored = match serde_json::to_vec(&meta) {
            Ok(json) => self
                .cache
                .put(CacheKind::Meta, key, file, &json)
                .await
                .map(drop),
            Err(err) => {
                Err(CoreError::internal("Couldn't encode metadata.").with_detail(err.to_string()))
            }
        };
        if let Err(err) = stored {
            warn!(file = %file.filename, error = %err, detail = ?err.detail, "couldn't cache metadata");
        }
    }

    fn lock_no_thumbnail(&self) -> MutexGuard<'_, HashSet<PathBuf>> {
        self.no_thumbnail
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

/// Check a finished download against the catalogue: what the camera delivered and what
/// reached the disk must both be exactly `file.size`. When the camera reported no exact size
/// (0xFFFFFFFF), the delivered length is all there is to go by, and the disk must have all
/// of it; callers that delete from the camera check the end of the file another way.
pub(crate) fn check_download_size(
    file: &CameraFile,
    delivered: u64,
    written: u64,
) -> CoreResult<()> {
    let Some(size) = file.exact_size() else {
        if written == delivered {
            debug!(
                file = %file.filename,
                delivered,
                "the camera reported no exact size; keeping what it sent"
            );
            return Ok(());
        }
        return Err(CoreError::new(
            ErrorKind::Io,
            "Not all of the file reached the disk, so the copy was discarded.",
        )
        .with_detail(format!(
            "{}: received {delivered} bytes, wrote {written}",
            file.filename
        )));
    };
    if delivered == size && written == size {
        return Ok(());
    }
    Err(CoreError::new(
        ErrorKind::Protocol,
        "The camera sent a different amount of data than the file's size. Reload the photos and try again.",
    )
    .with_detail(format!(
        "{}: expected {size} bytes, received {delivered}, wrote {written}",
        file.filename
    )))
}

fn vanished(path: &Path) -> CoreError {
    CoreError::internal("Couldn't keep the downloaded file in OpenPTP's cache.").with_detail(
        format!(
            "{} vanished from the cache after downloading",
            path.display()
        ),
    )
}

/// Errors after which nothing else in a pipeline can work: the camera or the file is gone,
/// the camera stopped answering (trying another way would only wait for another timeout),
/// or the caller gave up.
pub(crate) fn ends_pipeline(err: &CoreError) -> bool {
    matches!(
        err.kind,
        ErrorKind::Disconnected
            | ErrorKind::NotConnected
            | ErrorKind::NotFound
            | ErrorKind::Timeout
            | ErrorKind::Cancelled
    )
}

/// Formats whose first bytes hold EXIF (JPEG APP1) or TIFF IFDs.
fn carries_exif(format: FileFormat) -> bool {
    matches!(
        format,
        FileFormat::Jpeg | FileFormat::Dng | FileFormat::Raw | FileFormat::Tiff
    )
}

/// How much of the start of a file to read for its metadata and embedded thumbnail.
fn head_len(format: FileFormat) -> u32 {
    match format {
        FileFormat::Jpeg => JPEG_HEAD_LEN,
        FileFormat::Png => PNG_HEAD_LEN,
        _ => RAW_HEAD_LEN,
    }
}

/// A preview as a RAW file stores it, and how to turn it upright.
struct StoredPreview {
    jpeg: Vec<u8>,
    orientation: u16,
}

/// What the head of a file says for the info panel and the crop editor.
#[derive(Debug, Clone, Default)]
struct HeadFacts {
    exif: Option<ExifSummary>,
    crop_source: Option<(u32, u32)>,
}

impl HeadFacts {
    fn read(head: &[u8], format: FileFormat) -> HeadFacts {
        HeadFacts {
            exif: imaging::exif_summary(head),
            crop_source: imaging::crop_source_size(head, format),
        }
    }

    fn metadata(self, file: &CameraFile) -> ItemMetadata {
        ItemMetadata {
            file: file.clone(),
            exif: self.exif,
            crop_source_width: self.crop_source.map(|(width, _)| width),
            crop_source_height: self.crop_source.map(|(_, height)| height),
        }
    }
}

/// What the head of a file gives: metadata, the orientation, and the embedded thumbnail
/// rendered for the grid.
struct HeadProbe {
    facts: HeadFacts,
    orientation: Option<u16>,
    thumbnail: Option<Vec<u8>>,
}

fn probe_head(head: &[u8], format: FileFormat) -> HeadProbe {
    let facts = HeadFacts::read(head, format);
    let orientation = imaging::orientation_of(head);
    let thumbnail =
        imaging::embedded_thumbnail(head).and_then(|stored| {
            match imaging::render_jpeg(
                &stored,
                orientation.unwrap_or(1),
                THUMB_MAX_EDGE,
                THUMB_QUALITY,
            ) {
                Ok(thumb) => Some(thumb),
                Err(err) => {
                    debug!(error = %err, "the embedded thumbnail didn't decode");
                    None
                }
            }
        });
    HeadProbe {
        facts,
        orientation,
        thumbnail,
    }
}

/// A ranged read, or `None` when the camera can't read ranges or the read failed in a way
/// the caller can work around (by asking for the thumbnail, or downloading the whole file).
async fn read_range_or_none(
    cam: &dyn Camera,
    file: &CameraFile,
    offset: u64,
    len: u32,
) -> CoreResult<Option<Vec<u8>>> {
    match cam.read_range(file.handle, offset, len).await {
        Ok(bytes) => Ok(Some(bytes)),
        Err(err) if err.kind == ErrorKind::Unsupported => Ok(None),
        Err(err) if ends_pipeline(&err) => Err(err),
        Err(err) => {
            warn!(
                file = %file.filename,
                offset,
                len,
                error = %err,
                detail = ?err.detail,
                "a ranged read failed; trying another way"
            );
            Ok(None)
        }
    }
}

/// `len` bytes at `offset`, read in windows. Stops early at the end of the file.
async fn read_span(
    cam: &dyn Camera,
    file: &CameraFile,
    offset: u64,
    len: u64,
) -> CoreResult<Option<Vec<u8>>> {
    let mut out = Vec::with_capacity(usize::try_from(len).unwrap_or(0));
    while (out.len() as u64) < len {
        let at = offset + out.len() as u64;
        let want = u32::try_from(len - out.len() as u64)
            .map_or(RANGE_WINDOW, |left| left.min(RANGE_WINDOW));
        match read_range_or_none(cam, file, at, want).await? {
            Some(chunk) if chunk.is_empty() => break,
            Some(chunk) => out.extend_from_slice(&chunk),
            None => return Ok(None),
        }
    }
    out.truncate(usize::try_from(len).unwrap_or(usize::MAX));
    Ok(Some(out))
}

/// Download `file` into the cache entry at `path` through a temp file: size-checked against
/// the catalogue, flushed to disk, then renamed into place. The temp file is removed on any
/// failure or cancel. Returns the stamp of the entry it made (`None` where the platform has
/// no file identities) and the checksum of what the camera sent.
async fn download_into_cache(
    cam: &dyn Camera,
    file: &CameraFile,
    path: &Path,
    cancel: &CancelToken,
) -> CoreResult<(Option<FileStamp>, Checksum)> {
    let target = path.to_path_buf();
    let (temp, out) = blocking(move || {
        if let Some(dir) = target.parent() {
            std::fs::create_dir_all(dir)?;
        }
        fsutil::create_temp_beside(&target)
    })
    .await?
    .map_err(|err| cache_error(path, &err))?;

    let mut writer = ChunkWriter::start(out);
    let mut sink = |chunk: &[u8]| writer.write(chunk).map_err(|_| writer_stopped(path));
    let downloaded = cam
        .download(file.handle, file.size, &mut sink, cancel)
        .await;
    let finished = writer.finish().await;
    let Written {
        file: out,
        len: written,
        checksum,
    } = match (downloaded, finished) {
        (Err(err), _) if err.is_cancelled() => return Err(err),
        (_, Err(err)) => return Err(cache_error(path, &err)),
        (Err(err), Ok(_)) => return Err(err),
        (Ok(delivered), Ok(written)) => {
            check_download_size(file, delivered, written.len)?;
            written
        }
    };

    let temp_path = temp.path().to_path_buf();
    let target = path.to_path_buf();
    let stamp = blocking(move || -> io::Result<Option<FileStamp>> {
        out.sync_all()?;
        let meta = out.metadata()?;
        if meta.len() != written {
            return Err(io::Error::other(format!(
                "{} bytes on disk after writing {written}",
                meta.len()
            )));
        }
        drop(out);
        // The rename keeps the file, so its stamp is the entry's.
        std::fs::rename(&temp_path, &target)?;
        Ok(fsutil::stamp_of(&meta))
    })
    .await?
    .map_err(|err| cache_error(path, &err))?;
    temp.disarm();
    debug!(file = %file.filename, bytes = written, "cached the original");
    Ok((stamp, checksum))
}

fn cache_error(path: &Path, err: &io::Error) -> CoreError {
    let message = match err.kind() {
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => {
            "There isn't enough free space on this computer for OpenPTP's cache."
        }
        _ => "Couldn't save the file to OpenPTP's cache.",
    };
    CoreError::new(ErrorKind::Io, message).with_detail(format!("{}: {err}", path.display()))
}

fn writer_stopped(path: &Path) -> CoreError {
    CoreError::new(ErrorKind::Io, "Couldn't save the file to OpenPTP's cache.")
        .with_detail(format!("{}: the file writer stopped", path.display()))
}
