//! "Crop and save": fetch the original (cached), crop at full resolution, write a new file to
//! the computer, then optionally delete the camera originals.

use std::sync::Arc;

use crate::camera::Camera;
use crate::error::CoreResult;
use crate::media::MediaService;
use crate::model::{CameraFile, CropRequest, CropResult};

/// `source` is the catalogue entry for `req.handle`; `delete_files` are the entries for
/// `req.delete_handles`. Writes atomically (temp + rename), never overwrites (renames to
/// "-1", "-2"...), sets mtime to the capture time, and only deletes after the new file is
/// safely on disk. Default file name: "<stem><suffix>.jpg" where `suffix` comes from settings.
pub async fn crop_and_save(
    cam: Arc<dyn Camera>,
    media: Arc<MediaService>,
    source: CameraFile,
    delete_files: Vec<CameraFile>,
    req: CropRequest,
    suffix: &str,
) -> CoreResult<CropResult> {
    let _ = (cam, media, source, delete_files, req, suffix);
    todo!("media-transfer agent")
}
