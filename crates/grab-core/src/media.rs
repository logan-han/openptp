//! Thumbnails, previews, originals and metadata for camera files, cached.
//!
//! Thumbnail pipeline (cheapest first):
//! 1. Cache hit.
//! 2. If the camera can read ranges: read the first 128 KiB of the file once; take EXIF
//!    orientation + summary from it (store `Meta`), and the embedded EXIF/DNG thumbnail.
//! 3. Else / no embedded thumbnail: `Camera::camera_thumbnail` (PTP GetThumb).
//! 4. Else, for previewable formats: the full preview path, downscaled.
//! The result is oriented and re-encoded (`imaging::render_jpeg`, `THUMB_MAX_EDGE`).
//!
//! Preview: JPEG/PNG = original (downloaded into the cache as `Original`, reused by
//! transfers and crops) rendered oriented at `PREVIEW_MAX_EDGE`; DNG = largest embedded
//! preview with the DNG's orientation. Other formats: `Err(Unsupported)`.

use std::path::PathBuf;
use std::sync::Arc;

use crate::cache::Cache;
use crate::camera::Camera;
use crate::cancel::CancelToken;
use crate::error::CoreResult;
use crate::model::{CameraFile, ItemMetadata};

pub struct MediaService {
    cache: Arc<Cache>,
}

impl MediaService {
    pub fn new(cache: Arc<Cache>) -> MediaService {
        MediaService { cache }
    }

    pub fn cache(&self) -> &Arc<Cache> {
        &self.cache
    }

    /// Oriented JPEG thumbnail, or `None` when nothing can be produced (e.g. a video without
    /// a camera thumbnail).
    pub async fn thumbnail(
        &self,
        cam: &dyn Camera,
        file: &CameraFile,
    ) -> CoreResult<Option<Vec<u8>>> {
        let _ = (cam, file);
        todo!("media-transfer agent")
    }

    /// Oriented JPEG preview for the viewer / crop editor.
    pub async fn preview(&self, cam: &dyn Camera, file: &CameraFile) -> CoreResult<Vec<u8>> {
        let _ = (cam, file);
        todo!("media-transfer agent")
    }

    /// Path to the complete original in the cache, downloading it (verified against
    /// `file.size`) when missing. Concurrent callers share one download.
    pub async fn original(
        &self,
        cam: &dyn Camera,
        file: &CameraFile,
        cancel: &CancelToken,
    ) -> CoreResult<PathBuf> {
        let _ = (cam, file, cancel);
        todo!("media-transfer agent")
    }

    /// File info plus EXIF summary (from the cached head/original when possible).
    pub async fn metadata(&self, cam: &dyn Camera, file: &CameraFile) -> CoreResult<ItemMetadata> {
        let _ = (cam, file);
        todo!("media-transfer agent")
    }
}
