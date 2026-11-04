//! Crop and save against a MockCamera: rotation, naming, mtimes, never overwriting, and
//! deleting originals only once the crop is on disk.

mod imaging_support;
mod media_support;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use openptp_core::camera::mock::MockOptions;
use openptp_core::editing::crop_and_save;
use openptp_core::imaging::exif_summary;
use openptp_core::imaging::fixtures::{synthetic_dng, synthetic_jpeg, FixtureExif};
use openptp_core::media::MediaService;
use openptp_core::model::{CameraFile, CropRequest, NormRect};
use openptp_core::{CancelToken, ErrorKind};

use imaging_support::{decode_rgb, expected_markers, markers};
use media_support::{
    about_the_same, assert_no_temp_files, bytes, dated_camera, files_under, local, media, mtime_of,
    Probe,
};

const JPEG: &str = "Internal memory/DCIM/100MEDIA/IMG_0001.JPG";
const RAW: &str = "Internal memory/DCIM/100MEDIA/IMG_0001.DNG";
const MOVIE: &str = "Internal memory/DCIM/100MEDIA/IMG_0002.MOV";
const SUFFIX: &str = "_crop";

fn exif(orientation: u16) -> FixtureExif {
    FixtureExif {
        orientation,
        ..FixtureExif::default()
    }
}

/// Generated once per test binary: a portrait JPEG (stored 640x480, orientation 6) and a DNG
/// with an 800x600 preview.
fn images() -> &'static (Vec<u8>, Vec<u8>) {
    static IMAGES: OnceLock<(Vec<u8>, Vec<u8>)> = OnceLock::new();
    IMAGES.get_or_init(|| {
        let jpeg = synthetic_jpeg(640, 480, 11, &exif(6));
        let preview = synthetic_jpeg(
            800,
            600,
            12,
            &FixtureExif {
                with_thumbnail: false,
                ..exif(1)
            },
        );
        (jpeg, synthetic_dng(&preview, 800, 600, &exif(1)))
    })
}

struct Setup {
    tmp: tempfile::TempDir,
    cam: Arc<Probe>,
    media: Arc<MediaService>,
    dest: PathBuf,
}

fn setup(opts: MockOptions) -> Setup {
    let tmp = tempfile::tempdir().unwrap();
    let (jpeg, dng) = images();
    let taken = local(2026, 11, 1, 9, 30, 0);
    let cam = dated_camera(
        &tmp.path().join("camera"),
        vec![
            (JPEG.into(), jpeg.clone(), taken),
            (RAW.into(), dng.clone(), taken),
            (MOVIE.into(), bytes(4000, 5), taken),
        ],
        opts,
    );
    Setup {
        media: media(&tmp.path().join("cache")),
        dest: tmp.path().join("Crops"),
        cam,
        tmp,
    }
}

impl Setup {
    fn request(&self, source: &CameraFile, rect: NormRect, turns: u8) -> CropRequest {
        CropRequest {
            handle: source.handle,
            rect,
            rotate_quarter_turns: turns,
            flip_horizontal: false,
            quality: 90,
            destination_dir: self.dest.to_string_lossy().into_owned(),
            file_name: None,
            delete_handles: Vec::new(),
        }
    }

    async fn crop(
        &self,
        source: &CameraFile,
        deletes: Vec<CameraFile>,
        req: CropRequest,
    ) -> openptp_core::CoreResult<openptp_core::model::CropResult> {
        crop_and_save(
            self.cam.clone(),
            self.media.clone(),
            source.clone(),
            deletes,
            req,
            SUFFIX,
        )
        .await
    }
}

const MIDDLE: NormRect = NormRect {
    x: 0.25,
    y: 0.25,
    width: 0.5,
    height: 0.5,
};

#[tokio::test]
async fn crops_a_rotated_jpeg_into_a_new_file() {
    let s = setup(MockOptions::default());
    let source = s.cam.file(JPEG);
    let result = s
        .crop(&source, Vec::new(), s.request(&source, MIDDLE, 1))
        .await
        .unwrap();
    // Orientation 6 shows 480x640; one more quarter turn makes it 640x480 again.
    assert_eq!((result.width, result.height), (320, 240));
    assert_eq!(
        PathBuf::from(&result.path),
        s.dest.join("IMG_0001_crop.jpg")
    );
    let saved = fs::read(&result.path).unwrap();
    assert_eq!(decode_rgb(&saved).dimensions(), (320, 240));
    let exif = exif_summary(&saved).expect("EXIF carried over");
    assert_eq!(exif.orientation.unwrap_or(1), 1, "the pixels are upright");
    assert_eq!(exif.model.as_deref(), Some("Fixture Camera"));
    assert!(about_the_same(
        mtime_of(Path::new(&result.path)),
        local(2026, 11, 1, 9, 30, 0)
    ));
    assert!(result.deleted.is_empty() && result.delete_failures.is_empty());
    assert!(s.cam.has(JPEG), "the original is untouched");
    assert_eq!(s.cam.calls.deletes(), 0);
    assert_no_temp_files(&s.dest);
}

#[tokio::test]
async fn the_whole_frame_keeps_every_corner_where_it_belongs() {
    let s = setup(MockOptions::default());
    let source = s.cam.file(JPEG);
    for turns in 0..4u8 {
        let mut req = s.request(&source, NormRect::FULL, turns);
        req.flip_horizontal = turns == 2;
        let result = s.crop(&source, Vec::new(), req).await.unwrap();
        let img = decode_rgb(&fs::read(&result.path).unwrap());
        assert_eq!(
            markers(&img),
            expected_markers(6, turns, turns == 2),
            "{turns} quarter turns"
        );
    }
}

#[tokio::test]
async fn crops_never_overwrite() {
    let s = setup(MockOptions::default());
    let source = s.cam.file(JPEG);
    fs::create_dir_all(&s.dest).unwrap();
    fs::write(s.dest.join("IMG_0001_crop.jpg"), b"an earlier crop").unwrap();
    let first = s
        .crop(&source, Vec::new(), s.request(&source, MIDDLE, 0))
        .await
        .unwrap();
    let second = s
        .crop(&source, Vec::new(), s.request(&source, MIDDLE, 0))
        .await
        .unwrap();
    assert_eq!(
        PathBuf::from(first.path),
        s.dest.join("IMG_0001_crop-1.jpg")
    );
    assert_eq!(
        PathBuf::from(second.path),
        s.dest.join("IMG_0001_crop-2.jpg")
    );
    assert_eq!(
        fs::read(s.dest.join("IMG_0001_crop.jpg")).unwrap(),
        b"an earlier crop"
    );
    // The original was downloaded once and reused from the cache.
    assert_eq!(s.cam.calls.downloads(), 1);
}

#[tokio::test]
async fn requested_names_are_cleaned_up() {
    let s = setup(MockOptions::default());
    let source = s.cam.file(JPEG);
    for (asked, expected) in [
        ("holiday", "holiday.jpg"),
        ("Beach.JPEG", "Beach.JPEG"),
        ("a/b:c", "a_b_c.jpg"),
        ("../../escape.jpg", "_.._escape.jpg"),
    ] {
        let mut req = s.request(&source, MIDDLE, 0);
        req.file_name = Some(asked.into());
        let result = s.crop(&source, Vec::new(), req).await.unwrap();
        assert_eq!(PathBuf::from(result.path), s.dest.join(expected), "{asked}");
    }
    assert_eq!(
        files_under(&s.dest).len(),
        4,
        "everything stayed in the folder"
    );
}

#[tokio::test]
async fn originals_are_deleted_only_after_the_crop_is_saved() {
    let s = setup(MockOptions::default());
    let source = s.cam.file(JPEG);
    let raw = s.cam.file(RAW);
    let crop_path = s.dest.join("IMG_0001_crop.jpg");
    let seen = Arc::new(Mutex::new(Vec::new()));
    {
        let (seen, crop_path) = (seen.clone(), crop_path.clone());
        s.cam.before_delete(move |handle| {
            let decodes = fs::read(&crop_path)
                .ok()
                .is_some_and(|b| image::load_from_memory(&b).is_ok());
            seen.lock().unwrap().push((handle, decodes));
        });
    }
    let mut req = s.request(&source, MIDDLE, 0);
    req.delete_handles = vec![source.handle, raw.handle];
    let result = s
        .crop(&source, vec![source.clone(), raw.clone()], req)
        .await
        .unwrap();
    assert_eq!(result.deleted, [source.handle, raw.handle]);
    assert!(result.delete_failures.is_empty());
    assert!(!s.cam.has(JPEG) && !s.cam.has(RAW));
    assert!(crop_path.exists());
    let seen = seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 2);
    assert!(
        seen.iter().all(|(_, decodes)| *decodes),
        "the crop was complete before each delete: {seen:?}"
    );
}

#[tokio::test]
async fn delete_failures_are_reported_and_the_crop_kept() {
    let s = setup(MockOptions::default());
    let source = s.cam.file(JPEG);
    let raw = s.cam.file(RAW);
    s.cam.mock.set_protected(raw.handle, true).unwrap();
    let mut req = s.request(&source, MIDDLE, 0);
    req.delete_handles = vec![source.handle, raw.handle];
    let result = s
        .crop(&source, vec![source.clone(), raw.clone()], req)
        .await
        .unwrap();
    assert_eq!(result.deleted, [source.handle]);
    assert_eq!(result.delete_failures.len(), 1);
    let failure = &result.delete_failures[0];
    assert_eq!(
        (failure.handle, failure.filename.as_str()),
        (raw.handle, "IMG_0001.DNG")
    );
    assert_eq!(failure.message, "This file is protected on the camera.");
    assert_eq!(failure.kind, openptp_core::ErrorKind::WriteProtected);
    assert!(Path::new(&result.path).exists());
    assert!(s.cam.has(RAW));
}

#[tokio::test]
async fn cameras_that_cant_delete_keep_the_originals() {
    let s = setup(MockOptions {
        can_delete: false,
        ..MockOptions::default()
    });
    let source = s.cam.file(JPEG);
    let mut req = s.request(&source, MIDDLE, 0);
    req.delete_handles = vec![source.handle];
    let result = s.crop(&source, vec![source.clone()], req).await.unwrap();
    assert!(result.deleted.is_empty());
    assert_eq!(
        result.delete_failures[0].message,
        "This camera doesn't allow deleting files over USB."
    );
    assert!(s.cam.has(JPEG));
    assert!(Path::new(&result.path).exists());
}

#[tokio::test]
async fn only_requested_files_are_deleted() {
    let s = setup(MockOptions::default());
    let source = s.cam.file(JPEG);
    let raw = s.cam.file(RAW);
    let mut req = s.request(&source, MIDDLE, 0);
    // The RAW file is passed along but not requested; 999 is requested but unknown.
    req.delete_handles = vec![source.handle, 999];
    let result = s
        .crop(&source, vec![source.clone(), raw.clone()], req)
        .await
        .unwrap();
    assert_eq!(result.deleted, [source.handle]);
    assert!(s.cam.has(RAW));
    assert_eq!(result.delete_failures.len(), 1);
    assert_eq!(result.delete_failures[0].handle, 999);
    assert_eq!(
        result.delete_failures[0].kind,
        openptp_core::ErrorKind::NotFound
    );
}

#[tokio::test]
async fn dng_crops_use_the_embedded_preview() {
    let s = setup(MockOptions::default());
    let raw = s.cam.file(RAW);
    let result = s
        .crop(&raw, Vec::new(), s.request(&raw, NormRect::FULL, 0))
        .await
        .unwrap();
    assert_eq!((result.width, result.height), (800, 600));
    assert_eq!(
        PathBuf::from(&result.path),
        s.dest.join("IMG_0001_crop.jpg")
    );
    let saved = fs::read(&result.path).unwrap();
    assert_eq!(
        exif_summary(&saved).and_then(|e| e.model).as_deref(),
        Some("Fixture Camera")
    );
    assert_eq!(markers(&decode_rgb(&saved)), expected_markers(1, 0, false));
}

#[tokio::test]
async fn bad_requests_write_nothing() {
    let s = setup(MockOptions::default());
    let source = s.cam.file(JPEG);
    let movie = s.cam.file(MOVIE);

    let err = s
        .crop(&movie, Vec::new(), s.request(&movie, MIDDLE, 0))
        .await
        .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Unsupported);
    assert_eq!(err.message, "Cropping isn't available for this file type.");

    let mut mismatched = s.request(&source, MIDDLE, 0);
    mismatched.handle = movie.handle;
    let err = s.crop(&source, Vec::new(), mismatched).await.unwrap_err();
    assert_eq!(err.kind, ErrorKind::InvalidInput);

    let mut relative = s.request(&source, MIDDLE, 0);
    relative.destination_dir = "Crops".into();
    let err = s.crop(&source, Vec::new(), relative).await.unwrap_err();
    assert_eq!(err.kind, ErrorKind::InvalidInput);

    let mut nan = s.request(&source, MIDDLE, 0);
    nan.rect.width = f64::NAN;
    nan.delete_handles = vec![source.handle];
    let err = s
        .crop(&source, vec![source.clone()], nan)
        .await
        .unwrap_err();
    assert_eq!(err.kind, ErrorKind::InvalidInput);
    assert!(s.cam.has(JPEG), "a failed crop never deletes");

    assert!(files_under(&s.dest).is_empty());
    assert_eq!(s.cam.calls.deletes(), 0);
}

#[tokio::test]
async fn a_disconnected_camera_fails_before_writing() {
    let s = setup(MockOptions::default());
    let source = s.cam.file(JPEG);
    s.cam.mock.simulate_disconnect();
    let err = s
        .crop(&source, Vec::new(), s.request(&source, MIDDLE, 0))
        .await
        .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Disconnected);
    assert!(files_under(&s.dest).is_empty());
    assert!(files_under(&s.tmp.path().join("cache")).is_empty());
}

#[tokio::test]
async fn protected_originals_are_never_sent_to_delete() {
    // The catalogue lists the RAW as protected, though this camera would delete it anyway.
    let s = setup(MockOptions::default());
    let source = s.cam.file(JPEG);
    let mut raw = s.cam.file(RAW);
    raw.protected = true;
    let mut req = s.request(&source, MIDDLE, 0);
    req.delete_handles = vec![source.handle, raw.handle];
    let result = s
        .crop(&source, vec![source.clone(), raw.clone()], req)
        .await
        .unwrap();
    assert_eq!(result.deleted, [source.handle]);
    assert_eq!(result.delete_failures.len(), 1);
    let failure = &result.delete_failures[0];
    assert_eq!(
        (failure.handle, failure.kind),
        (raw.handle, ErrorKind::WriteProtected)
    );
    assert_eq!(s.cam.calls.deletes(), 1);
    assert!(s.cam.has(RAW) && !s.cam.has(JPEG));
}

#[tokio::test]
async fn a_cached_original_works_without_the_camera() {
    let s = setup(MockOptions::default());
    let source = s.cam.file(JPEG);
    s.media
        .original(s.cam.as_ref(), &source, &CancelToken::new())
        .await
        .unwrap();
    s.cam.mock.simulate_disconnect();
    let mut req = s.request(&source, MIDDLE, 0);
    req.quality = 0;
    let result = s.crop(&source, Vec::new(), req).await.unwrap();
    assert!(
        Path::new(&result.path).exists(),
        "quality 0 is clamped, not refused"
    );
}
