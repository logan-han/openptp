//! The app runs every media request and job on its own spawned task (the `openptp://` protocol
//! handler, Tauri commands, background transfers), so each future must be `Send` and work on
//! the multi-threaded runtime. This compiles only if that holds, and runs them all at once.

mod media_support;

use std::sync::Arc;

use openptp_core::camera::mock::MockOptions;
use openptp_core::camera::Camera;
use openptp_core::editing::crop_and_save;
use openptp_core::imaging::fixtures::{synthetic_jpeg, FixtureExif};
use openptp_core::model::{ConflictPolicy, CropRequest, FolderLayout, NormRect, TransferMode};
use openptp_core::transfer::{delete_files, run_transfer, EmitFn};
use openptp_core::CancelToken;

use media_support::{bytes, camera, media, request};

const PHOTO: &str = "Internal memory/DCIM/100MEDIA/IMG_0001.JPG";
const SECOND: &str = "Internal memory/DCIM/100MEDIA/IMG_0002.JPG";
const BIG: &str = "Internal memory/DCIM/100MEDIA/IMG_0003.MOV";

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn every_pipeline_and_job_runs_on_spawned_tasks() {
    let tmp = tempfile::tempdir().unwrap();
    let jpeg = synthetic_jpeg(640, 480, 1, &FixtureExif::default());
    let cam = camera(
        &tmp.path().join("camera"),
        vec![
            (PHOTO.into(), jpeg.clone()),
            (SECOND.into(), jpeg),
            (BIG.into(), bytes(9 * 1024 * 1024, 4)),
        ],
        MockOptions::default(),
    );
    let media = media(&tmp.path().join("cache"));
    let photo = cam.file(PHOTO);
    let second = cam.file(SECOND);
    let big = cam.file(BIG);
    let dyn_cam: Arc<dyn Camera> = cam.clone();

    let thumbnail = {
        let (cam, media, file) = (dyn_cam.clone(), media.clone(), photo.clone());
        tokio::spawn(async move { media.thumbnail(cam.as_ref(), &file).await })
    };
    let preview = {
        let (cam, media, file) = (dyn_cam.clone(), media.clone(), photo.clone());
        tokio::spawn(async move { media.preview(cam.as_ref(), &file).await })
    };
    let metadata = {
        let (cam, media, file) = (dyn_cam.clone(), media.clone(), photo.clone());
        tokio::spawn(async move { media.metadata(cam.as_ref(), &file).await })
    };
    let original = {
        let (cam, media, file) = (dyn_cam.clone(), media.clone(), big.clone());
        tokio::spawn(async move {
            media
                .original(cam.as_ref(), &file, &CancelToken::new())
                .await
        })
    };
    let files = vec![big.clone()];
    let emit: EmitFn = Arc::new(|_| {});
    let job = tokio::spawn(run_transfer(
        dyn_cam.clone(),
        media.clone(),
        files.clone(),
        request(
            &files,
            TransferMode::Copy,
            &tmp.path().join("Pictures"),
            FolderLayout::Flat,
            ConflictPolicy::SkipIdentical,
        ),
        "job".into(),
        CancelToken::new(),
        emit,
    ));
    let crop = tokio::spawn(crop_and_save(
        dyn_cam.clone(),
        media.clone(),
        photo.clone(),
        Vec::new(),
        CropRequest {
            handle: photo.handle,
            rect: NormRect::FULL,
            rotate_quarter_turns: 0,
            flip_horizontal: false,
            quality: 85,
            destination_dir: tmp.path().join("Crops").to_string_lossy().into_owned(),
            file_name: None,
            delete_handles: Vec::new(),
        },
        "_crop",
    ));

    assert!(thumbnail.await.unwrap().unwrap().is_some());
    assert!(!preview.await.unwrap().unwrap().is_empty());
    assert!(metadata.await.unwrap().unwrap().exif.is_some());
    assert!(original.await.unwrap().unwrap().exists());
    assert_eq!(job.await.unwrap().copied, 1);
    assert!(crop.await.unwrap().is_ok());

    let deleted = {
        let (cam, media) = (dyn_cam.clone(), media.clone());
        tokio::spawn(async move { delete_files(cam.as_ref(), &media, &[second]).await })
    };
    assert_eq!(deleted.await.unwrap().deleted.len(), 1);
}
