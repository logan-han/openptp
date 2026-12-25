//! The app's state layer against the demo camera: the same calls the commands and the `openptp://`
//! protocol make, without a running Tauri app.

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use openptp_core::camera::discovery;
use openptp_core::camera::OpenOptions;
use openptp_core::imaging::THUMB_MAX_EDGE;
use openptp_core::model::{
    CatalogOptions, CatalogProgress, ConflictPolicy, CropRequest, FileFormat, FolderLayout,
    ItemKind, NormRect, PhotoItem, TransferEvent, TransferMode, TransferOutcome, TransferRequest,
    DEMO_CAMERA_ID,
};
use openptp_core::settings::Settings;
use openptp_core::transfer::EmitFn;
use openptp_core::ErrorKind;
use openptp_lib::events::{AppEvent, EventSink};
use openptp_lib::protocol;
use openptp_lib::state::{AppPaths, AppState, CameraLink, MediaError, MediaKind, UNKNOWN_FILES};
use tauri::http::{Method, StatusCode, Uri};

type Events = Arc<Mutex<Vec<AppEvent>>>;

fn recorder() -> (EventSink, Events) {
    let events: Events = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&events);
    (
        Arc::new(move |event| sink.lock().unwrap().push(event)),
        events,
    )
}

fn no_progress() -> impl Fn(CatalogProgress) + Send + Sync {
    |_| {}
}

fn dimensions(jpeg: &[u8]) -> (u32, u32) {
    assert_eq!(&jpeg[..2], [0xFF, 0xD8], "a JPEG");
    let picture = image::load_from_memory_with_format(jpeg, image::ImageFormat::Jpeg)
        .expect("a JPEG that decodes");
    (picture.width(), picture.height())
}

/// Plain JPEG shots the camera may delete.
fn deletable_jpegs(items: &[PhotoItem]) -> Vec<&PhotoItem> {
    items
        .iter()
        .filter(|item| item.kind == ItemKind::Photo)
        .filter(|item| item.has_jpeg && !item.has_raw && !item.protected)
        .collect()
}

/// Start a transfer and wait for its `Finished` event and for the job to be wound up (moved
/// files leave the index just after `Finished`).
async fn transfer(state: &AppState, request: TransferRequest) -> TransferOutcome {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let emit: EmitFn = Arc::new(move |event| {
        let _ = tx.send(event);
    });
    let job = state.start_transfer(request, emit).await.expect("starts");
    assert!(job.starts_with("job-"), "{job}");
    let outcome = tokio::time::timeout(Duration::from_secs(120), async {
        while let Some(event) = rx.recv().await {
            if let TransferEvent::Finished { job_id, outcome } = event {
                assert_eq!(job_id, job);
                return outcome;
            }
        }
        panic!("the job ended without a Finished event");
    })
    .await
    .expect("the transfer finishes");
    for _ in 0..200 {
        if !state.link().running_jobs().contains(&job) {
            return outcome;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("{job} never wound up");
}

async fn status_of(state: &AppState, url: &str) -> StatusCode {
    let uri: Uri = url.parse().unwrap();
    protocol::respond(&Method::GET, &uri, |req| {
        state.image(req.kind, req.session, req.handle)
    })
    .await
    .status()
}

#[tokio::test]
async fn demo_camera_through_the_connection() {
    let tmp = tempfile::tempdir().unwrap();
    let (events, seen) = recorder();
    let link = CameraLink::new(events);
    let opts = OpenOptions {
        release_system_hold: false,
        demo_dir: Some(AppPaths::under(tmp.path()).demo_dir()),
    };
    let details = link
        .connect(|| async move { discovery::open_camera(DEMO_CAMERA_ID, &opts).await })
        .await
        .expect("the demo camera connects");
    assert!(details.summary.is_demo);
    assert_eq!(details.storages.len(), 2);
    assert!(details.capabilities.can_delete);

    let paired = CatalogOptions {
        pair_raw_jpeg: true,
    };
    let updates = Mutex::new(0_u32);
    let catalog = link
        .load_catalog(&[], paired, &|_: CatalogProgress| {
            *updates.lock().unwrap() += 1;
        })
        .await
        .expect("the demo camera lists its files");
    assert!(*updates.lock().unwrap() > 0, "progress was reported");
    assert_eq!(catalog.session, details.session);
    assert_eq!(catalog.file_count, 30);
    assert_eq!(catalog.items.len(), 25);
    assert_eq!(catalog.storages.len(), 2);

    // Every file of every item can be looked up for media and commands.
    let handles: Vec<u32> = catalog
        .items
        .iter()
        .flat_map(|item| item.files.iter().map(|file| file.handle))
        .collect();
    let (_, files) = link.lookup(&handles).await.unwrap();
    assert_eq!(files.len(), 30);
    let movie = files
        .iter()
        .find(|file| file.format == FileFormat::Video)
        .expect("the demo movie");
    let (_, file) = link
        .media_target(details.session, movie.handle)
        .await
        .unwrap();
    assert_eq!(file.filename, movie.filename);

    let unpaired = CatalogOptions {
        pair_raw_jpeg: false,
    };
    let flat = link
        .load_catalog(&[], unpaired, &no_progress())
        .await
        .unwrap();
    assert_eq!(flat.items.len(), 30);

    let card = details
        .storages
        .iter()
        .find(|storage| storage.label.contains("SD"))
        .expect("an SD card");
    let card_only = link
        .load_catalog(&[card.id], paired, &no_progress())
        .await
        .unwrap();
    assert_eq!(card_only.file_count, 6);

    link.disconnect().await;
    assert_eq!(
        link.media_target(details.session, movie.handle).await.err(),
        Some(MediaError::NotConnected)
    );
    assert!(
        seen.lock().unwrap().is_empty(),
        "no events for requested changes"
    );
}

#[tokio::test]
async fn demo_camera_end_to_end() {
    let tmp = tempfile::tempdir().unwrap();
    let pictures = tmp.path().join("Pictures");
    let settings = Settings {
        destination_dir: pictures.to_string_lossy().into_owned(),
        ..Settings::default()
    };
    let (events, seen) = recorder();
    let state = AppState::new(AppPaths::under(tmp.path()), settings, events).unwrap();
    assert!(state.camera_details().await.unwrap().is_none());

    // Connect and catalogue.
    let details = state.connect(DEMO_CAMERA_ID, false).await.unwrap();
    let session = details.session;
    let catalog = state.load_catalog(&[], &no_progress()).await.unwrap();
    assert_eq!(catalog.session, session);
    assert_eq!(
        catalog.items.len(),
        25,
        "RAW+JPEG pairs are grouped by default"
    );
    let jpegs = deletable_jpegs(&catalog.items);
    assert!(jpegs.len() >= 5);

    // Thumbnail and preview bytes, straight and through the protocol.
    let first = jpegs[0].primary;
    let thumb = state.image(MediaKind::Thumb, session, first).await.unwrap();
    let (tw, th) = dimensions(&thumb);
    assert!(tw.max(th) <= THUMB_MAX_EDGE, "{tw}x{th}");
    let preview = state
        .image(MediaKind::Preview, session, first)
        .await
        .unwrap();
    let (pw, ph) = dimensions(&preview);
    assert!(
        pw.max(ph) > tw.max(th),
        "the preview is bigger than the thumbnail"
    );
    let base = format!("openptp://localhost/{session}");
    assert_eq!(
        status_of(&state, &format!("{base}/thumb/{first}?v=1")).await,
        StatusCode::OK
    );
    assert_eq!(
        status_of(
            &state,
            &format!("openptp://localhost/{}/thumb/{first}", session + 1)
        )
        .await,
        StatusCode::CONFLICT
    );
    assert_eq!(
        status_of(&state, &format!("{base}/thumb/4000000")).await,
        StatusCode::NOT_FOUND
    );
    let movie = catalog
        .items
        .iter()
        .find(|item| item.kind == ItemKind::Video)
        .expect("the demo movie");
    assert_eq!(
        status_of(&state, &format!("{base}/preview/{}", movie.primary)).await,
        StatusCode::NOT_FOUND,
        "no preview for videos"
    );
    let raw_only = catalog
        .items
        .iter()
        .find(|item| item.has_raw && !item.has_jpeg)
        .expect("a RAW-only shot");
    let raw_preview = state
        .image(MediaKind::Preview, session, raw_only.primary)
        .await
        .unwrap();
    dimensions(&raw_preview);
    for handle in [first, raw_only.primary] {
        let full = state.image(MediaKind::Full, session, handle).await.unwrap();
        let (width, height) = dimensions(&full);
        let metadata = state.item_metadata(handle).await.unwrap();
        let shown = metadata
            .crop_source_width
            .max(metadata.crop_source_height)
            .unwrap();
        assert_eq!(width.max(height), shown, "every pixel of the picture");
    }
    let metadata = state.item_metadata(first).await.unwrap();
    assert_eq!(metadata.file.handle, first);
    assert!(metadata.exif.is_some());
    let raw_metadata = state.item_metadata(raw_only.primary).await.unwrap();
    let (pw, ph) = dimensions(&raw_preview);
    assert_eq!(
        raw_metadata
            .crop_source_width
            .zip(raw_metadata.crop_source_height)
            .map(|(w, h)| w > h),
        Some(pw > ph),
        "a DNG is cropped from its preview, shown the same way round"
    );

    // Copy two files: they stay on the camera.
    let copy = transfer(
        &state,
        TransferRequest {
            handles: vec![jpegs[0].primary, jpegs[1].primary],
            mode: TransferMode::Copy,
            destination_dir: pictures.join("copied").to_string_lossy().into_owned(),
            layout: FolderLayout::Flat,
            conflict: ConflictPolicy::SkipIdentical,
            ignore_free_space: false,
        },
    )
    .await;
    assert_eq!((copy.copied, copy.failed), (2, 0), "{:?}", copy.failures);
    assert_eq!(copy.saved_paths.len(), 2);
    assert!(catalog.copied.is_empty(), "nothing was copied before");
    let mut copied = state
        .load_catalog(&[], &no_progress())
        .await
        .unwrap()
        .copied;
    copied.sort_unstable();
    let mut expected = [jpegs[0].primary, jpegs[1].primary];
    expected.sort_unstable();
    assert_eq!(copied, expected);
    assert!(copy
        .saved_paths
        .iter()
        .all(|path| Path::new(path).is_file()));
    assert!(copy.removed_handles.is_empty());
    assert!(state
        .image(MediaKind::Thumb, session, jpegs[1].primary)
        .await
        .is_ok());

    // Move one: it leaves the camera and the index.
    let moved = jpegs[2].primary;
    let outcome = transfer(
        &state,
        TransferRequest {
            handles: vec![moved],
            mode: TransferMode::Move,
            destination_dir: pictures.join("moved").to_string_lossy().into_owned(),
            layout: FolderLayout::ByDate,
            conflict: ConflictPolicy::SkipIdentical,
            ignore_free_space: false,
        },
    )
    .await;
    assert_eq!(
        (outcome.moved, outcome.failed),
        (1, 0),
        "{:?}",
        outcome.failures
    );
    assert_eq!(outcome.removed_handles, [moved]);
    assert!(Path::new(&outcome.saved_paths[0]).is_file());
    assert_eq!(
        state
            .image(MediaKind::Thumb, session, moved)
            .await
            .unwrap_err(),
        MediaError::UnknownHandle
    );
    assert_eq!(
        state.item_metadata(moved).await.unwrap_err().message,
        UNKNOWN_FILES
    );

    // Delete one.
    let deleted = jpegs[3].primary;
    let outcome = state.delete_files(&[deleted, deleted]).await.unwrap();
    assert_eq!(outcome.deleted, [deleted]);
    assert!(outcome.failed.is_empty());
    let again = state.delete_files(&[deleted]).await.unwrap_err();
    assert_eq!(again.kind, ErrorKind::InvalidInput);

    // Crop one: a new file next to the others, the original stays.
    let source = jpegs[4].primary;
    let crop = state
        .crop_and_save(CropRequest {
            handle: source,
            rect: NormRect {
                x: 0.25,
                y: 0.25,
                width: 0.5,
                height: 0.5,
            },
            rotate_quarter_turns: 0,
            flip_horizontal: false,
            quality: 90,
            destination_dir: pictures.join("crops").to_string_lossy().into_owned(),
            file_name: None,
            delete_handles: Vec::new(),
        })
        .await
        .unwrap();
    assert!(Path::new(&crop.path).is_file());
    assert!(crop.path.ends_with("_crop.jpg"), "{}", crop.path);
    // The crop editor's readout comes from the metadata's crop source size.
    let source_meta = state.item_metadata(source).await.unwrap();
    let (width, height) = source_meta
        .crop_source_width
        .zip(source_meta.crop_source_height)
        .expect("the size the crop is cut from");
    let middle_half = |size: u32| {
        let size = f64::from(size);
        ((0.75 * size).round() - (0.25 * size).round()) as u32
    };
    assert_eq!(
        (crop.width, crop.height),
        (middle_half(width), middle_half(height))
    );
    assert!(crop.deleted.is_empty());
    assert!(state.image(MediaKind::Thumb, session, source).await.is_ok());

    // A fresh catalogue agrees with the index.
    let after = state.load_catalog(&[], &no_progress()).await.unwrap();
    assert_eq!(after.file_count, catalog.file_count - 2);

    // Settings and diagnostics.
    let saved = state
        .save_settings(Settings {
            crop_quality: 80,
            ..state.settings()
        })
        .await
        .unwrap();
    assert_eq!(saved.crop_quality, 80);
    assert_eq!(state.settings(), saved);
    assert!(state.paths().settings_file().is_file());
    let diagnostics = state.diagnostics("0.1.0".into()).await.unwrap();
    assert_eq!(diagnostics.app_version, "0.1.0");
    assert!(!diagnostics.os.is_empty());
    assert_eq!(
        diagnostics.camera.map(|camera| camera.session),
        Some(session)
    );
    assert!(diagnostics.cache_dir.is_some());

    // Disconnect: media URLs stop working, nothing was announced as an event.
    state.disconnect().await;
    assert_eq!(
        state
            .image(MediaKind::Thumb, session, source)
            .await
            .unwrap_err(),
        MediaError::NotConnected
    );
    assert_eq!(
        status_of(&state, &format!("{base}/thumb/{source}")).await,
        StatusCode::SERVICE_UNAVAILABLE
    );
    assert!(state.camera_details().await.unwrap().is_none());
    assert!(seen.lock().unwrap().is_empty());
    state.shutdown().await;
}

/// What `load_catalog` streamed, and the catalogue it returned.
async fn load_streamed(state: &AppState) -> (Vec<CatalogProgress>, Vec<PhotoItem>) {
    let streamed = Mutex::new(Vec::new());
    let catalog = state
        .load_catalog(&[], &|p: CatalogProgress| streamed.lock().unwrap().push(p))
        .await
        .unwrap();
    (streamed.into_inner().unwrap(), catalog.items)
}

#[tokio::test]
async fn the_demo_camera_streams_its_items_and_reuses_its_listing() {
    let tmp = tempfile::tempdir().unwrap();
    let (events, _) = recorder();
    let state = AppState::new(AppPaths::under(tmp.path()), Settings::default(), events).unwrap();
    state.connect(DEMO_CAMERA_ID, false).await.unwrap();

    // Every item reaches the UI while the camera is read, paired as the catalogue pairs it.
    let (messages, items) = load_streamed(&state).await;
    let mut streamed: Vec<PhotoItem> = messages.iter().flat_map(|m| m.new_items.clone()).collect();
    openptp_core::catalog::sort_items(&mut streamed);
    assert_eq!(streamed, items);
    assert!(messages.iter().all(|m| !m.from_cache));
    assert!(messages.iter().all(|m| m.total.is_some()));

    // Connected again with nothing changed: the saved listing goes out at once.
    state.connect(DEMO_CAMERA_ID, false).await.unwrap();
    let (messages, again) = load_streamed(&state).await;
    assert_eq!(again, items);
    let with_items: Vec<&CatalogProgress> = messages
        .iter()
        .filter(|m| !m.new_items.is_empty())
        .collect();
    assert_eq!(with_items.len(), 2, "one message per storage");
    assert!(with_items.iter().all(|m| m.from_cache));

    // Deleting a photo changes what the camera lists: the next connection reads it afresh.
    let gone = deletable_jpegs(&again)[0].primary;
    assert_eq!(state.delete_files(&[gone]).await.unwrap().deleted, [gone]);
    state.connect(DEMO_CAMERA_ID, false).await.unwrap();
    let (messages, after) = load_streamed(&state).await;
    assert_eq!(after.len(), items.len() - 1);
    let internal = again
        .iter()
        .find(|item| item.primary == gone)
        .unwrap()
        .storage_id;
    assert!(messages
        .iter()
        .filter(|m| m.storage_id == internal)
        .all(|m| !m.from_cache));
    state.shutdown().await;
}

#[tokio::test]
async fn copied_photos_are_still_known_after_a_restart() {
    let tmp = tempfile::tempdir().unwrap();
    let start = || {
        let (events, _) = recorder();
        AppState::new(AppPaths::under(tmp.path()), Settings::default(), events).unwrap()
    };
    let state = start();
    state.connect(DEMO_CAMERA_ID, false).await.unwrap();
    let (messages, items) = load_streamed(&state).await;
    assert!(messages.iter().all(|m| m.copied.is_empty()));
    let photo = deletable_jpegs(&items)[0].files[0].clone();
    let request = |name: &str| TransferRequest {
        handles: vec![photo.handle],
        mode: TransferMode::Copy,
        destination_dir: tmp.path().join(name).to_string_lossy().into_owned(),
        layout: FolderLayout::Flat,
        conflict: ConflictPolicy::SkipIdentical,
        ignore_free_space: false,
    };
    assert_eq!(transfer(&state, request("Pictures")).await.copied, 1);
    state.shutdown().await;
    // Where the copy went since doesn't matter.
    std::fs::remove_dir_all(tmp.path().join("Pictures")).unwrap();

    let state = start();
    state.connect(DEMO_CAMERA_ID, false).await.unwrap();
    let (messages, _) = load_streamed(&state).await;
    let copied: Vec<u32> = messages.iter().flat_map(|m| m.copied.clone()).collect();
    assert_eq!(copied, [photo.handle]);
    state.shutdown().await;
}

#[tokio::test]
async fn a_self_test_only_ever_uses_the_demo_camera() {
    let tmp = tempfile::tempdir().unwrap();
    let (events, _) = recorder();
    let state = AppState::new(AppPaths::under(tmp.path()), Settings::default(), events)
        .unwrap()
        .only_demo_camera();
    assert!(
        state.list_cameras().await.unwrap().is_empty(),
        "no real camera is listed, whatever is plugged in"
    );
    let demo = state.connect(DEMO_CAMERA_ID, false).await.unwrap();
    assert!(demo.summary.is_demo);

    for id in ["usb-14200000", "usb-1", " demo-ish "] {
        let err = state.connect(id, false).await.unwrap_err();
        assert_eq!(err.kind, ErrorKind::InvalidInput, "{id}");
        assert!(err.message.contains("demo camera"), "{}", err.message);
    }
    // Refused before anything was closed: still the same demo connection.
    let now = state
        .camera_details()
        .await
        .unwrap()
        .expect("still connected");
    assert!(now.summary.is_demo);
    assert_eq!(now.session, demo.session);
    state.shutdown().await;
}

#[tokio::test]
async fn each_connection_copies_only_the_originals_it_downloaded() {
    let tmp = tempfile::tempdir().unwrap();
    let pictures = tmp.path().join("Pictures");
    let (events, _) = recorder();
    let state = AppState::new(AppPaths::under(tmp.path()), Settings::default(), events).unwrap();

    state.connect(DEMO_CAMERA_ID, false).await.unwrap();
    let catalog = state.load_catalog(&[], &no_progress()).await.unwrap();
    let handle = deletable_jpegs(&catalog.items)[0].primary;
    // Opening the original downloads it into the cache. Connecting began a connection, so
    // transfers may copy that download instead of asking the camera again.
    let (file, cached) = state.original(handle).await.unwrap();
    let camera_key = state.link().current().await.unwrap().camera.cache_key();
    assert_eq!(
        state.media().connection_original(&camera_key, &file).await,
        Some(cached.clone()),
        "a download during this connection counts as the camera's file"
    );
    let camera_bytes = std::fs::read(&cached).unwrap();

    // Connecting again: the copy is still in the cache but no longer counts, even though the
    // camera lists the same file in the same place.
    state.connect(DEMO_CAMERA_ID, false).await.unwrap();
    state.load_catalog(&[], &no_progress()).await.unwrap();
    let (_, files) = state.link().lookup(&[handle]).await.unwrap();
    assert_eq!(files, std::slice::from_ref(&file));
    assert!(cached.is_file());
    assert_eq!(
        state.media().connection_original(&camera_key, &file).await,
        None,
        "a download from an earlier connection never counts"
    );

    // The cached copy may be another photo's by now (a card formatted in the camera with
    // numbering reset gives a new photo the old name, size and handle). A copy reads the
    // camera instead.
    let other_photo: Vec<u8> = camera_bytes.iter().map(|byte| !byte).collect();
    std::fs::write(&cached, &other_photo).unwrap();
    let copy = transfer(
        &state,
        TransferRequest {
            handles: vec![handle],
            mode: TransferMode::Copy,
            destination_dir: pictures.to_string_lossy().into_owned(),
            layout: FolderLayout::Flat,
            conflict: ConflictPolicy::SkipIdentical,
            ignore_free_space: false,
        },
    )
    .await;
    assert_eq!((copy.copied, copy.failed), (1, 0), "{:?}", copy.failures);
    assert!(
        std::fs::read(&copy.saved_paths[0]).unwrap() == camera_bytes,
        "the copy holds the camera's file, not the cached one"
    );
    state.shutdown().await;
}
