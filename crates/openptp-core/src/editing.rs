//! "Crop and save": fetch the original (cached), crop at full resolution, write a new file to
//! the computer, then optionally delete the camera originals.

use std::collections::HashSet;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use tracing::{debug, info};

use crate::cache::fsutil::{self, blocking, Checksum, LocalOp};
use crate::camera::Camera;
use crate::cancel::CancelToken;
use crate::error::{CoreError, CoreResult, ErrorKind};
use crate::imaging::{crop_image, CropParams};
use crate::media::MediaService;
use crate::model::{CameraFile, CropRequest, CropResult, FileFailure, FileFormat};
use crate::naming;

/// `source` is the catalogue entry for `req.handle`; `delete_files` are the entries for
/// `req.delete_handles`. Writes atomically (temp + rename), never overwrites (renames to
/// "-1", "-2"...), sets mtime to the capture time, and only deletes after the new file is
/// safely on disk. Default file name: `<stem><suffix>.jpg` where `suffix` comes from settings.
///
/// The file is written straight into `req.destination_dir` (no date folders): flushed to
/// disk and size-checked as `.<name>.openptp-part`, then linked into place under the first free
/// name. A requested `file_name` is sanitised and gets ".jpg" unless it already ends in
/// ".jpg" or ".jpeg". A DNG is downloaded whole: its largest preview is cropped and its
/// EXIF reused. Only entries of `delete_files` whose handle is in `req.delete_handles` are
/// deleted; a requested handle without an entry is reported as a failure, and a protected
/// one fails without the camera being asked. Delete failures are reported in the result, not
/// as an error: the crop is saved either way.
///
/// A crop that deletes the originals is cut from a copy downloaded during this connection
/// (`MediaService::fresh_original`), never from one cached in an earlier session, which can
/// be another photo that had the same handle. The saved crop is also read back from the disk
/// first, and is an error when the disk gives back something else.
pub async fn crop_and_save(
    cam: Arc<dyn Camera>,
    media: Arc<MediaService>,
    source: CameraFile,
    delete_files: Vec<CameraFile>,
    req: CropRequest,
    suffix: &str,
) -> CoreResult<CropResult> {
    if req.handle != source.handle {
        return Err(
            CoreError::invalid_input("The photo to crop doesn't match the request.").with_detail(
                format!(
                    "request handle {} but source {} is handle {}",
                    req.handle, source.filename, source.handle
                ),
            ),
        );
    }
    if !matches!(
        source.format,
        FileFormat::Jpeg | FileFormat::Dng | FileFormat::Png
    ) {
        return Err(
            CoreError::unsupported("Cropping isn't available for this file type.")
                .with_detail(format!("{} is {:?}", source.filename, source.format)),
        );
    }
    let dir = destination(&req.destination_dir)?;
    let name = output_name(&source, req.file_name.as_deref(), suffix);

    let cancel = CancelToken::new();
    let original = if req.delete_handles.is_empty() {
        media.original(cam.as_ref(), &source, &cancel).await?
    } else {
        media.fresh_original(cam.as_ref(), &source, &cancel).await?
    };
    let params = CropParams {
        rect: req.rect,
        rotate_quarter_turns: req.rotate_quarter_turns % 4,
        flip_horizontal: req.flip_horizontal,
        quality: req.quality.clamp(1, 100),
    };
    let format = source.format;
    let cropped = blocking(move || {
        let bytes = fs::read(&original)
            .map_err(|err| fsutil::local_error(LocalOp::Read, &original, &err))?;
        crop_image(&bytes, format, &params)
    })
    .await??;

    let mtime = fsutil::capture_time(&source);
    let (width, height) = (cropped.width, cropped.height);
    let path = {
        let (dir, name) = (dir.clone(), name.clone());
        let read_back = !req.delete_handles.is_empty();
        blocking(move || write_new_file(&dir, &name, &cropped.jpeg, mtime, read_back)).await?
    }
    .map_err(|(op, path, err)| fsutil::local_error(op, &path, &err))?;
    info!(source = %source.filename, path = %path.display(), width, height, "saved a crop");

    // The crop is complete and flushed under its final name: only now may originals go.
    let (deleted, delete_failures) =
        delete_originals(cam.as_ref(), &media, &delete_files, &req.delete_handles).await;
    Ok(CropResult {
        path: path.to_string_lossy().into_owned(),
        width,
        height,
        deleted,
        delete_failures,
    })
}

/// The destination folder, which must be a full path.
fn destination(dir: &str) -> CoreResult<PathBuf> {
    if dir.trim().is_empty() {
        return Err(fsutil::no_destination());
    }
    let path = PathBuf::from(dir);
    if !path.is_absolute() {
        return Err(fsutil::relative_destination(dir));
    }
    Ok(path)
}

/// The requested name, or `<stem><suffix>.jpg`, made safe and ending in a JPEG extension.
fn output_name(source: &CameraFile, requested: Option<&str>, suffix: &str) -> String {
    let raw = match requested.map(str::trim).filter(|name| !name.is_empty()) {
        Some(name) => name.to_owned(),
        None => format!("{}{suffix}.jpg", source.stem()),
    };
    let mut name = naming::sanitise_filename(&raw);
    let is_jpeg = name.rsplit_once('.').is_some_and(|(_, ext)| {
        ext.eq_ignore_ascii_case("jpg") || ext.eq_ignore_ascii_case("jpeg")
    });
    if !is_jpeg {
        name.push_str(".jpg");
    }
    name
}

type WriteFailure = (LocalOp, PathBuf, io::Error);

/// Write `bytes` as a new file in `dir` named `name`, or "name-1", "name-2"... when taken.
/// Returns the final path once the file and its folder entry are on disk. With `read_back`, the
/// disk must also give back exactly `bytes` before the file gets its name.
fn write_new_file(
    dir: &Path,
    name: &str,
    bytes: &[u8],
    mtime: Option<SystemTime>,
    read_back: bool,
) -> Result<PathBuf, WriteFailure> {
    fs::create_dir_all(dir).map_err(|err| (LocalOp::CreateFolder, dir.to_path_buf(), err))?;
    let failed = |err| (LocalOp::Write, dir.to_path_buf(), err);
    let (part, mut out) = fsutil::create_part(dir, name).map_err(failed)?;
    out.write_all(bytes).map_err(failed)?;
    fsutil::set_mtime(&out, part.path(), mtime);
    out.sync_all().map_err(failed)?;
    let on_disk = out.metadata().map_err(failed)?.len();
    drop(out);
    if on_disk != bytes.len() as u64 {
        return Err(failed(io::Error::other(format!(
            "{on_disk} bytes on disk after writing {}",
            bytes.len()
        ))));
    }
    if read_back {
        let on_disk = fsutil::read_back(part.path(), &CancelToken::new()).map_err(failed)?;
        if on_disk != Some(Checksum::of(bytes)) {
            return Err(failed(io::Error::other(
                "the disk gave back something else than was written",
            )));
        }
    }
    for n in 0..naming::max_candidates() {
        let candidate = dir.join(naming::numbered_filename(name, n));
        if fs::symlink_metadata(&candidate).is_ok() {
            continue;
        }
        match fsutil::place_new(part.path(), &candidate) {
            Ok(()) => {
                part.disarm();
                fsutil::sync_dir(dir);
                return Ok(candidate);
            }
            // Taken since the check: try the next name.
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(failed(err)),
        }
    }
    Err(failed(io::Error::new(
        io::ErrorKind::AlreadyExists,
        format!("no free name like {name:?}"),
    )))
}

/// Delete the requested originals, reporting each failure (protected, unsupported,
/// disconnected) instead of stopping.
async fn delete_originals(
    cam: &dyn Camera,
    media: &MediaService,
    files: &[CameraFile],
    requested: &[u32],
) -> (Vec<u32>, Vec<FileFailure>) {
    if requested.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let wanted: HashSet<u32> = requested.iter().copied().collect();
    let to_delete: Vec<CameraFile> = files
        .iter()
        .filter(|f| wanted.contains(&f.handle))
        .cloned()
        .collect();
    let outcome = crate::transfer::delete_files(cam, media, &to_delete).await;
    let mut failures = outcome.failed;
    let known: HashSet<u32> = to_delete.iter().map(|f| f.handle).collect();
    let mut reported = HashSet::new();
    for &handle in requested {
        if !known.contains(&handle) && reported.insert(handle) {
            debug!(handle, "asked to delete a file that isn't in the catalogue");
            failures.push(FileFailure {
                handle,
                filename: String::new(),
                kind: ErrorKind::NotFound,
                message: "OpenPTP couldn't find this file on the camera, so it wasn't deleted."
                    .into(),
                detail: Some(format!("Handle {handle:#010x} isn't in the catalogue")),
            });
        }
    }
    if !failures.is_empty() {
        tracing::warn!(
            failed = failures.len(),
            "some originals weren't deleted after the crop"
        );
    }
    (outcome.deleted, failures)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(name: &str) -> CameraFile {
        CameraFile {
            handle: 5,
            storage_id: 1,
            parent: 0,
            folder: "DCIM/100MEDIA".into(),
            filename: name.into(),
            format: FileFormat::from_filename(name),
            size: 10,
            captured_at: None,
            modified_at: None,
            width: None,
            height: None,
            protected: false,
            has_thumbnail: false,
        }
    }

    #[test]
    fn default_names_use_the_suffix() {
        assert_eq!(
            output_name(&source("IMG_1234.JPG"), None, "_crop"),
            "IMG_1234_crop.jpg"
        );
        assert_eq!(
            output_name(&source("IMG_1234.DNG"), Some("  "), "-sq"),
            "IMG_1234-sq.jpg"
        );
        assert_eq!(
            output_name(&source("IMG_1234.JPG"), None, ""),
            "IMG_1234.jpg"
        );
    }

    #[test]
    fn requested_names_are_sanitised_and_end_in_jpg() {
        let src = source("IMG_1234.JPG");
        assert_eq!(output_name(&src, Some("Beach.JPEG"), "_crop"), "Beach.JPEG");
        assert_eq!(output_name(&src, Some("beach"), "_crop"), "beach.jpg");
        assert_eq!(
            output_name(&src, Some("beach.png"), "_crop"),
            "beach.png.jpg"
        );
        assert_eq!(
            output_name(&src, Some("../../etc/passwd"), "_crop"),
            "_.._etc_passwd.jpg"
        );
        assert_eq!(
            output_name(&src, Some(".hidden.jpg"), "_crop"),
            "hidden.jpg"
        );
    }

    #[test]
    fn new_files_never_replace_old_ones() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        fs::write(dir.join("A.jpg"), b"keep me").unwrap();
        let first = write_new_file(dir, "A.jpg", b"one", None, false).unwrap();
        let second = write_new_file(dir, "A.jpg", b"two", None, true).unwrap();
        assert_eq!(first, dir.join("A-1.jpg"));
        assert_eq!(second, dir.join("A-2.jpg"));
        assert_eq!(fs::read(dir.join("A.jpg")).unwrap(), b"keep me");
        assert_eq!(fs::read(&first).unwrap(), b"one");
        assert_eq!(fs::read(&second).unwrap(), b"two");
        let leftovers: Vec<_> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with('.'))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
    }

    #[test]
    fn destinations_must_be_full_paths() {
        assert_eq!(destination("").unwrap_err().kind, ErrorKind::InvalidInput);
        assert_eq!(
            destination("Pictures").unwrap_err().kind,
            ErrorKind::InvalidInput
        );
        assert_eq!(destination("/tmp/x").unwrap(), PathBuf::from("/tmp/x"));
    }
}
