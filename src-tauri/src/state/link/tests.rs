use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use openptp_core::camera::mock::{MockCamera, MockOptions};
use openptp_core::model::{CatalogProgress, ItemKind, StorageKind};

use super::*;

type Events = Arc<Mutex<Vec<AppEvent>>>;

fn recorder() -> (EventSink, Events) {
    let events: Events = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&events);
    (
        Arc::new(move |event| sink.lock().unwrap().push(event)),
        events,
    )
}

fn taken(events: &Events) -> Vec<AppEvent> {
    std::mem::take(&mut *events.lock().unwrap())
}

const INTERNAL: u32 = 0x0001_0001;
const SD: u32 = 0x0002_0001;

/// Two storages: a RAW+JPEG pair and a JPEG in internal memory, a JPEG on the card.
fn mock(dir: &Path) -> Arc<MockCamera> {
    let files: Vec<(&str, &[u8])> = vec![
        ("Internal memory/DCIM/100MEDIA/IMG_0001.JPG", b"jpeg one"),
        ("Internal memory/DCIM/100MEDIA/IMG_0001.DNG", b"raw one"),
        ("Internal memory/DCIM/100MEDIA/IMG_0002.JPG", b"jpeg two"),
        ("SD card/DCIM/101MEDIA/IMG_0003.JPG", b"jpeg three"),
    ];
    Arc::new(MockCamera::create(dir, files, MockOptions::default()).unwrap())
}

fn handle(camera: &MockCamera, path: &str) -> u32 {
    camera
        .handle_of(path)
        .unwrap_or_else(|| panic!("no {path}"))
}

/// The mock camera presented as a USB camera (the mock always reports the demo id).
struct OnUsb {
    inner: Arc<MockCamera>,
    id: String,
}

impl OnUsb {
    fn camera(inner: Arc<MockCamera>, id: &str) -> Arc<dyn Camera> {
        Arc::new(OnUsb {
            inner,
            id: id.to_string(),
        })
    }
}

#[async_trait]
impl Camera for OnUsb {
    fn summary(&self) -> CameraSummary {
        CameraSummary {
            id: self.id.clone(),
            model: "Test Camera".into(),
            vendor_id: 0x1234,
            product_id: 0x5678,
            is_demo: false,
            ..self.inner.summary()
        }
    }

    fn cache_key(&self) -> String {
        self.id.clone()
    }

    async fn details(&self) -> CoreResult<CameraDetails> {
        let mut details = self.inner.details().await?;
        details.summary = self.summary();
        Ok(details)
    }

    async fn list_files(
        &self,
        storage_id: u32,
        progress: ProgressFn<'_>,
    ) -> CoreResult<Vec<CameraFile>> {
        self.inner.list_files(storage_id, progress).await
    }

    async fn camera_thumbnail(&self, handle: u32) -> CoreResult<Option<Vec<u8>>> {
        self.inner.camera_thumbnail(handle).await
    }

    async fn read_range(&self, handle: u32, offset: u64, len: u32) -> CoreResult<Vec<u8>> {
        self.inner.read_range(handle, offset, len).await
    }

    async fn download(
        &self,
        handle: u32,
        size_hint: u64,
        sink: ChunkSink<'_>,
        cancel: &CancelToken,
    ) -> CoreResult<u64> {
        self.inner.download(handle, size_hint, sink, cancel).await
    }

    async fn delete(&self, handle: u32) -> CoreResult<()> {
        self.inner.delete(handle).await
    }

    async fn close(&self) -> CoreResult<()> {
        self.inner.close().await
    }
}

/// A camera whose listing, once armed, holds the files it has read until the test lets it
/// answer, as a long PTP walk does: anything deleted meanwhile is still in its answer.
struct HeldListing {
    inner: Arc<MockCamera>,
    armed: AtomicBool,
    /// Signalled when an armed listing has read the files.
    listed: tokio::sync::Notify,
    /// The listing answers once this is signalled.
    release: tokio::sync::Notify,
}

impl HeldListing {
    fn new(inner: Arc<MockCamera>) -> Arc<HeldListing> {
        Arc::new(HeldListing {
            inner,
            armed: AtomicBool::new(false),
            listed: tokio::sync::Notify::new(),
            release: tokio::sync::Notify::new(),
        })
    }
}

#[async_trait]
impl Camera for HeldListing {
    fn summary(&self) -> CameraSummary {
        self.inner.summary()
    }

    fn cache_key(&self) -> String {
        self.inner.cache_key()
    }

    async fn details(&self) -> CoreResult<CameraDetails> {
        self.inner.details().await
    }

    async fn list_files(
        &self,
        storage_id: u32,
        progress: ProgressFn<'_>,
    ) -> CoreResult<Vec<CameraFile>> {
        let files = self.inner.list_files(storage_id, progress).await?;
        if self.armed.swap(false, Ordering::SeqCst) {
            self.listed.notify_one();
            self.release.notified().await;
        }
        Ok(files)
    }

    async fn camera_thumbnail(&self, handle: u32) -> CoreResult<Option<Vec<u8>>> {
        self.inner.camera_thumbnail(handle).await
    }

    async fn read_range(&self, handle: u32, offset: u64, len: u32) -> CoreResult<Vec<u8>> {
        self.inner.read_range(handle, offset, len).await
    }

    async fn download(
        &self,
        handle: u32,
        size_hint: u64,
        sink: ChunkSink<'_>,
        cancel: &CancelToken,
    ) -> CoreResult<u64> {
        self.inner.download(handle, size_hint, sink, cancel).await
    }

    async fn delete(&self, handle: u32) -> CoreResult<()> {
        self.inner.delete(handle).await
    }

    async fn close(&self) -> CoreResult<()> {
        self.inner.close().await
    }
}

fn usb_camera(id: &str) -> CameraSummary {
    CameraSummary {
        id: id.to_string(),
        manufacturer: Some("Camera Maker".into()),
        model: "Test Camera".into(),
        serial: None,
        vendor_id: 0x1234,
        product_id: 0x5678,
        usb_speed: Some("USB 2.0 (480 Mbit/s)".into()),
        slow_link: false,
        is_demo: false,
    }
}

async fn connect(link: &CameraLink, camera: Arc<dyn Camera>) -> CameraDetails {
    link.connect(move || async move { Ok(camera) })
        .await
        .expect("connects")
}

async fn load_all(link: &CameraLink) -> Catalog {
    let scope = CatalogScope {
        pair_raw_jpeg: true,
    };
    link.load_catalog(&[], scope, &|_: CatalogProgress| {})
        .await
        .expect("catalogue loads")
}

async fn eventually<F, Fut>(what: &str, mut done: F)
where
    F: FnMut() -> Fut,
    Fut: Future<Output = bool>,
{
    for _ in 0..400 {
        if done().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("timed out waiting until {what}");
}

#[tokio::test]
async fn connecting_starts_a_new_session_and_closes_the_old_camera() {
    let dir = tempfile::tempdir().unwrap();
    let (events, seen) = recorder();
    let link = CameraLink::new(events);
    assert!(link.session().await.is_none());
    assert_eq!(
        link.current().await.err().map(|e| e.kind),
        Some(ErrorKind::NotConnected)
    );

    let first = mock(&dir.path().join("a"));
    let details = connect(&link, first.clone()).await;
    assert!(details.session > 0);
    assert_eq!(link.session().await, Some(details.session));
    assert_eq!(details.storages.len(), 2);
    let current = link.current().await.unwrap();
    assert_eq!(current.session, details.session);
    assert_eq!(current.details, details);
    assert!(!current.closing.is_cancelled());

    let second = mock(&dir.path().join("b"));
    let next = connect(&link, second.clone()).await;
    assert!(next.session > details.session, "sessions only go up");
    assert!(
        current.closing.is_cancelled(),
        "the old connection was closed on purpose"
    );
    assert_eq!(
        first.details().await.unwrap_err().kind,
        ErrorKind::NotConnected,
        "the old camera is closed"
    );
    assert!(second.details().await.is_ok());

    link.disconnect().await;
    assert!(link.session().await.is_none());
    assert_eq!(
        second.details().await.unwrap_err().kind,
        ErrorKind::NotConnected
    );
    link.disconnect().await;
    assert!(
        taken(&seen).is_empty(),
        "nothing to tell the UI about its own requests"
    );
}

#[tokio::test]
async fn failing_to_open_leaves_no_connection() {
    let dir = tempfile::tempdir().unwrap();
    let (events, _) = recorder();
    let link = CameraLink::new(events);
    let old = mock(&dir.path().join("a"));
    connect(&link, old.clone()).await;

    let err = link
        .connect(|| async {
            Err(CoreError::new(
                ErrorKind::ExclusiveAccess,
                "Busy elsewhere.",
            ))
        })
        .await
        .unwrap_err();
    assert_eq!(err.kind, ErrorKind::ExclusiveAccess);
    assert!(
        link.session().await.is_none(),
        "the old one was closed first"
    );
    assert_eq!(
        old.details().await.unwrap_err().kind,
        ErrorKind::NotConnected
    );

    // A camera that opens but can't describe itself is closed again.
    let silent = mock(&dir.path().join("b"));
    silent.simulate_disconnect();
    let camera: Arc<dyn Camera> = silent.clone();
    let err = link
        .connect(move || async move { Ok(camera) })
        .await
        .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Disconnected);
    assert!(link.session().await.is_none());
}

#[tokio::test]
async fn the_catalogue_becomes_the_file_index() {
    let dir = tempfile::tempdir().unwrap();
    let (events, _) = recorder();
    let link = CameraLink::new(events);
    let camera = mock(dir.path());
    let details = connect(&link, camera.clone()).await;
    let jpeg = handle(&camera, "Internal memory/DCIM/100MEDIA/IMG_0001.JPG");
    let dng = handle(&camera, "Internal memory/DCIM/100MEDIA/IMG_0001.DNG");
    let card = handle(&camera, "SD card/DCIM/101MEDIA/IMG_0003.JPG");

    // Nothing is known about the files before a catalogue.
    let err = link.file(jpeg).await.unwrap_err();
    assert_eq!(err.kind, ErrorKind::InvalidInput);
    assert_eq!(err.message, UNKNOWN_FILES);

    let progress = Mutex::new(Vec::new());
    let scope = CatalogScope {
        pair_raw_jpeg: true,
    };
    let catalog = link
        .load_catalog(&[], scope, &|p: CatalogProgress| {
            progress.lock().unwrap().push(p.storage_id)
        })
        .await
        .unwrap();
    assert_eq!(catalog.session, details.session);
    assert_eq!(catalog.file_count, 4);
    assert_eq!(catalog.items.len(), 3, "the RAW+JPEG pair is one item");
    let pair = catalog
        .items
        .iter()
        .find(|item| item.base_name == "IMG_0001")
        .unwrap();
    assert_eq!(pair.primary, jpeg);
    assert!(pair.has_raw && pair.has_jpeg);
    assert_eq!(pair.kind, ItemKind::Photo);
    let ids: Vec<u32> = catalog.storages.iter().map(|s| s.id).collect();
    assert_eq!(ids, [INTERNAL, SD]);
    assert_eq!(catalog.storages[1].kind, StorageKind::Removable);
    let reported = progress.into_inner().unwrap();
    assert!(reported.contains(&INTERNAL) && reported.contains(&SD));

    let (conn, files) = link.lookup(&[card, jpeg]).await.unwrap();
    assert_eq!(conn.session, details.session);
    let names: Vec<&str> = files.iter().map(|f| f.filename.as_str()).collect();
    assert_eq!(
        names,
        ["IMG_0003.JPG", "IMG_0001.JPG"],
        "in the order asked"
    );
    let (_, file) = link.file(dng).await.unwrap();
    assert_eq!(file.filename, "IMG_0001.DNG");

    let err = link.lookup(&[jpeg, 9999, 8888]).await.unwrap_err();
    assert_eq!(err.message, UNKNOWN_FILES);
    let detail = err.detail.unwrap();
    assert!(
        detail.contains("0x0000270f") && detail.contains("0x000022b8"),
        "{detail}"
    );

    // Unpaired, a storage of its own.
    let scope = CatalogScope {
        pair_raw_jpeg: false,
    };
    let card_only = link
        .load_catalog(&[SD], scope, &|_: CatalogProgress| {})
        .await
        .unwrap();
    assert_eq!(card_only.file_count, 1);
    let ids: Vec<u32> = card_only.storages.iter().map(|s| s.id).collect();
    assert_eq!(
        ids,
        [INTERNAL, SD],
        "every storage, not only the one listed"
    );
    assert!(link.file(card).await.is_ok());
    assert!(
        link.file(jpeg).await.is_ok(),
        "files of storages not listed again stay in the index"
    );

    // A file gone from a storage that is listed again leaves the index.
    camera.delete(card).await.unwrap();
    let card_again = link
        .load_catalog(&[SD], scope, &|_: CatalogProgress| {})
        .await
        .unwrap();
    assert_eq!(card_again.file_count, 0);
    assert_eq!(link.file(card).await.unwrap_err().message, UNKNOWN_FILES);
    assert!(link.file(dng).await.is_ok());

    let err = link
        .load_catalog(&[0x0009_0001], scope, &|_: CatalogProgress| {})
        .await
        .unwrap_err();
    assert_eq!(err.kind, ErrorKind::NotFound);
}

#[tokio::test]
async fn files_deleted_while_the_camera_is_read_stay_gone() {
    let dir = tempfile::tempdir().unwrap();
    let (events, _) = recorder();
    let link = CameraLink::new(events);
    let camera = mock(dir.path());
    let held = HeldListing::new(camera.clone());
    let details = connect(&link, held.clone()).await;
    load_all(&link).await;
    let two = handle(&camera, "Internal memory/DCIM/100MEDIA/IMG_0002.JPG");
    let one = handle(&camera, "Internal memory/DCIM/100MEDIA/IMG_0001.JPG");

    // A refresh reads the files, then IMG_0002 is deleted (as delete_files does it) before
    // the refresh answers.
    held.armed.store(true, Ordering::SeqCst);
    let scope = CatalogScope {
        pair_raw_jpeg: true,
    };
    let refresh = link.load_catalog(&[INTERNAL], scope, &|_: CatalogProgress| {});
    let delete = async {
        held.listed.notified().await;
        camera.delete(two).await.unwrap();
        link.forget_files(details.session, &[two]).await;
        held.release.notify_one();
    };
    let (catalog, ()) = tokio::join!(refresh, delete);
    let catalog = catalog.unwrap();

    let handles: Vec<u32> = catalog
        .items
        .iter()
        .flat_map(|item| item.files.iter().map(|f| f.handle))
        .collect();
    assert!(
        !handles.contains(&two),
        "the deleted photo came back: {handles:?}"
    );
    assert!(handles.contains(&one));
    assert_eq!(catalog.file_count, 2);
    assert_eq!(link.file(two).await.unwrap_err().message, UNKNOWN_FILES);
    assert_eq!(
        link.media_target(details.session, two).await.err(),
        Some(MediaError::UnknownHandle)
    );

    // Only that refresh: the next one starts from what the camera holds.
    let next = link
        .load_catalog(&[INTERNAL], scope, &|_: CatalogProgress| {})
        .await
        .unwrap();
    assert_eq!(next.file_count, 2);
    assert!(link.file(one).await.is_ok());
}

#[tokio::test]
async fn media_targets_are_checked_against_the_session() {
    let dir = tempfile::tempdir().unwrap();
    let (events, _) = recorder();
    let link = CameraLink::new(events);
    let camera = mock(dir.path());
    let jpeg = handle(&camera, "Internal memory/DCIM/100MEDIA/IMG_0002.JPG");

    assert_eq!(
        link.media_target(1, jpeg).await.err(),
        Some(MediaError::NotConnected)
    );
    let details = connect(&link, camera.clone()).await;
    load_all(&link).await;
    let (target, file) = link.media_target(details.session, jpeg).await.unwrap();
    assert_eq!(file.filename, "IMG_0002.JPG");
    assert_eq!(target.cache_key(), camera.cache_key());
    assert_eq!(
        link.media_target(details.session - 1, jpeg).await.err(),
        Some(MediaError::StaleSession)
    );
    assert_eq!(
        link.media_target(details.session, 4242).await.err(),
        Some(MediaError::UnknownHandle)
    );
}

#[tokio::test]
async fn forgetting_files_only_touches_their_session() {
    let dir = tempfile::tempdir().unwrap();
    let (events, _) = recorder();
    let link = CameraLink::new(events);
    let camera = mock(dir.path());
    let details = connect(&link, camera.clone()).await;
    load_all(&link).await;
    let one = handle(&camera, "Internal memory/DCIM/100MEDIA/IMG_0001.JPG");
    let two = handle(&camera, "Internal memory/DCIM/100MEDIA/IMG_0002.JPG");

    link.forget_files(details.session + 1, &[one]).await;
    assert!(
        link.file(one).await.is_ok(),
        "another session's deletes don't apply"
    );

    link.forget_files(details.session, &[one, 777]).await;
    assert_eq!(link.file(one).await.unwrap_err().message, UNKNOWN_FILES);
    assert!(link.file(two).await.is_ok());
    link.forget_files(details.session, &[]).await;
}

#[tokio::test]
async fn fresher_details_are_kept_for_the_same_session() {
    let dir = tempfile::tempdir().unwrap();
    let (events, _) = recorder();
    let link = CameraLink::new(events);
    let details = connect(&link, mock(dir.path())).await;

    let mut fresher = details.clone();
    fresher.battery_percent = Some(12);
    fresher.session = 0;
    link.update_details(details.session, &fresher).await;
    let current = link.current().await.unwrap().details;
    assert_eq!(current.battery_percent, Some(12));
    assert_eq!(current.session, details.session);

    let mut stale = details.clone();
    stale.battery_percent = Some(99);
    link.update_details(details.session + 1, &stale).await;
    assert_eq!(
        link.current().await.unwrap().details.battery_percent,
        Some(12)
    );
}

#[tokio::test]
async fn a_lost_camera_drops_the_connection_once() {
    let dir = tempfile::tempdir().unwrap();
    let (events, seen) = recorder();
    let link = CameraLink::new(events);
    let camera = mock(dir.path());
    let details = connect(&link, camera.clone()).await;
    let conn = link.current().await.unwrap();

    camera.simulate_disconnect();
    let err = conn.camera.details().await.unwrap_err();
    assert_eq!(err.kind, ErrorKind::Disconnected);
    assert!(link.session().await.is_none());
    assert_eq!(
        taken(&seen),
        [AppEvent::CameraDisconnected(CameraDisconnected {
            id: details.summary.id.clone(),
            reason: "The camera was disconnected.".into(),
        })]
    );

    // Later failures of the same camera are no news.
    assert!(conn.camera.camera_thumbnail(1).await.is_err());
    assert!(taken(&seen).is_empty());
}

#[tokio::test]
async fn a_lost_old_camera_leaves_the_new_connection_alone() {
    let dir = tempfile::tempdir().unwrap();
    let (events, seen) = recorder();
    let link = CameraLink::new(events);
    let old = mock(&dir.path().join("a"));
    connect(&link, old.clone()).await;
    let stale = link.current().await.unwrap();
    let new = connect(&link, mock(&dir.path().join("b"))).await;

    // The closed camera reports NotConnected, but even a disconnect from it must not count.
    old.simulate_disconnect();
    let watched_old = WatchedCamera {
        inner: old.clone(),
        session: stale.session,
        link: Arc::downgrade(&link.inner),
    };
    let _ = watched_old
        .watch::<()>(Err(CoreError::new(
            ErrorKind::Disconnected,
            "The camera was disconnected.",
        )))
        .await;
    assert_eq!(link.session().await, Some(new.session));
    assert!(taken(&seen).is_empty());
}

#[tokio::test]
async fn hotplug_drops_an_unplugged_camera() {
    let dir = tempfile::tempdir().unwrap();
    let (events, seen) = recorder();
    let link = CameraLink::new(events);
    let camera = mock(dir.path());
    let details = connect(&link, OnUsb::camera(camera.clone(), "usb-14200000")).await;
    assert_eq!(details.summary.id, "usb-14200000");

    // Still there (another device came or went): the list is news, the connection stays.
    let still = vec![usb_camera("usb-14200000"), usb_camera("usb-14300000")];
    let listed = still.clone();
    link.refresh_cameras(|| async move { Ok(listed) }).await;
    assert_eq!(link.session().await, Some(details.session));
    assert_eq!(taken(&seen), [AppEvent::CamerasChanged(still)]);

    let others = vec![usb_camera("usb-14300000")];
    let listed = others.clone();
    link.refresh_cameras(|| async move { Ok(listed) }).await;
    assert!(link.session().await.is_none());
    assert_eq!(
        taken(&seen),
        [
            AppEvent::CamerasChanged(others),
            AppEvent::CameraDisconnected(CameraDisconnected {
                id: "usb-14200000".into(),
                reason: REASON_UNPLUGGED.into(),
            }),
        ]
    );
    eventually("the unplugged camera is closed", || async {
        camera.details().await.is_err()
    })
    .await;
}

#[tokio::test]
async fn hotplug_never_drops_the_demo_camera() {
    let dir = tempfile::tempdir().unwrap();
    let (events, seen) = recorder();
    let link = CameraLink::new(events);
    let details = connect(&link, mock(dir.path())).await;
    assert!(details.summary.is_demo);
    link.refresh_cameras(|| async { Ok(Vec::new()) }).await;
    assert_eq!(link.session().await, Some(details.session));
    assert_eq!(taken(&seen), [AppEvent::CamerasChanged(Vec::new())]);
}

#[tokio::test]
async fn a_failed_listing_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (events, seen) = recorder();
    let link = CameraLink::new(events);
    connect(&link, OnUsb::camera(mock(dir.path()), "usb-1")).await;
    link.refresh_cameras(|| async { Err(CoreError::internal("USB enumeration failed.")) })
        .await;
    assert!(link.session().await.is_some());
    assert!(taken(&seen).is_empty());
}

#[tokio::test]
async fn a_listing_only_judges_connections_older_than_itself() {
    let dir = tempfile::tempdir().unwrap();
    let (events, seen) = recorder();
    let link = CameraLink::new(events);

    // Connected while the (camera-less) list was being read: kept.
    let connecting = link.clone();
    let camera = OnUsb::camera(mock(&dir.path().join("a")), "usb-1");
    link.refresh_cameras(|| async move {
        connect(&connecting, camera).await;
        Ok(Vec::new())
    })
    .await;
    let first = link.session().await.expect("kept");

    // Replaced while the list was being read: the new connection is kept too.
    let connecting = link.clone();
    let camera = OnUsb::camera(mock(&dir.path().join("b")), "usb-2");
    link.refresh_cameras(|| async move {
        connect(&connecting, camera).await;
        Ok(Vec::new())
    })
    .await;
    let second = link.session().await.expect("kept");
    assert!(second > first);
    assert!(taken(&seen)
        .iter()
        .all(|event| matches!(event, AppEvent::CamerasChanged(_))));
}

#[tokio::test]
async fn jobs_run_in_the_background_and_can_be_cancelled() {
    let dir = tempfile::tempdir().unwrap();
    let (events, _) = recorder();
    let link = CameraLink::new(events);
    let details = connect(&link, mock(dir.path())).await;

    let quick = link.spawn_job(details.session, |_, _| async {});
    assert_eq!(quick, "job-1");
    eventually("the quick job is forgotten", || async {
        link.running_jobs().is_empty()
    })
    .await;
    assert!(!link.cancel_job(&quick));

    let seen_id = Arc::new(Mutex::new(String::new()));
    let record = Arc::clone(&seen_id);
    let slow = link.spawn_job(details.session, move |id, cancel| async move {
        *record.lock().unwrap() = id;
        while !cancel.is_cancelled() {
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    });
    assert_eq!(slow, "job-2");
    assert_eq!(link.running_jobs(), std::slice::from_ref(&slow));
    assert!(link.cancel_job(&slow));
    eventually("the cancelled job is forgotten", || async {
        link.running_jobs().is_empty()
    })
    .await;
    assert_eq!(*seen_id.lock().unwrap(), "job-2", "the job knows its id");
    assert!(!link.cancel_job("job-404"));
}

#[tokio::test]
async fn disconnecting_stops_the_sessions_jobs_first() {
    let dir = tempfile::tempdir().unwrap();
    let (events, _) = recorder();
    let link = CameraLink::new(events);
    let camera = mock(dir.path());
    let details = connect(&link, camera.clone()).await;

    let stopped = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&stopped);
    let probe = camera.clone();
    link.spawn_job(details.session, move |_, cancel| async move {
        while !cancel.is_cancelled() {
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        // Still connected when the job stops: the camera closes after the job.
        assert!(probe.details().await.is_ok());
        flag.store(true, Ordering::SeqCst);
    });
    link.disconnect().await;
    assert!(
        stopped.load(Ordering::SeqCst),
        "the job stopped before the camera closed"
    );
    assert!(link.running_jobs().is_empty());
    assert!(camera.details().await.is_err());
}

#[test]
fn storages_to_catalogue() {
    let storage = |id: u32, is_media: bool| StorageSummary {
        id,
        label: format!("{id:#x}"),
        kind: StorageKind::Internal,
        capacity_bytes: 10,
        free_bytes: 5,
        read_only: !is_media,
        is_media,
    };
    let available = [storage(1, true), storage(2, false), storage(3, true)];
    let ids = |picked: CoreResult<Vec<StorageSummary>>| -> Vec<u32> {
        picked.unwrap().iter().map(|s| s.id).collect()
    };
    assert_eq!(
        ids(select_storages(&available, &[])),
        [1, 3],
        "media storages only"
    );
    assert_eq!(
        ids(select_storages(&available, &[3, 2])),
        [2, 3],
        "camera order, hidden allowed when asked for"
    );
    assert_eq!(ids(select_storages(&available, &[3, 3])), [3]);
    let err = select_storages(&available, &[4]).unwrap_err();
    assert_eq!(err.kind, ErrorKind::NotFound);
    assert!(select_storages(&[], &[]).unwrap().is_empty());
}

#[test]
fn unknown_file_details_are_bounded() {
    let many: Vec<u32> = (1..=20).collect();
    let detail = unknown_files(&many).detail.unwrap();
    assert!(detail.contains("0x00000008"));
    assert!(!detail.contains("0x00000009"));
    assert!(detail.ends_with("and 12 more"));
}
