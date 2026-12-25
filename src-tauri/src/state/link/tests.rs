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

    async fn list_storage(
        &self,
        storage_id: u32,
        request: &ListRequest<'_>,
    ) -> CoreResult<Vec<CameraFile>> {
        self.inner.list_storage(storage_id, request).await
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

    async fn delete(&self, file: &CameraFile) -> CoreResult<()> {
        self.inner.delete(file).await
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

    async fn list_storage(
        &self,
        storage_id: u32,
        request: &ListRequest<'_>,
    ) -> CoreResult<Vec<CameraFile>> {
        let files = self.inner.list_storage(storage_id, request).await?;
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

    async fn delete(&self, file: &CameraFile) -> CoreResult<()> {
        self.inner.delete(file).await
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

/// A lister that answers `cameras`, as often as asked.
fn listing(
    cameras: &[CameraSummary],
) -> impl Fn() -> futures::future::Ready<CoreResult<Vec<CameraSummary>>> + Send + Sync + 'static {
    let cameras = cameras.to_vec();
    move || futures::future::ready(Ok(cameras.clone()))
}

/// A lister that connects `camera` the first time it lists, then answers no cameras.
fn connecting_while_listing(
    link: &CameraLink,
    camera: Arc<dyn Camera>,
) -> impl Fn() -> futures::future::BoxFuture<'static, CoreResult<Vec<CameraSummary>>>
       + Send
       + Sync
       + 'static {
    let link = link.clone();
    let camera = Arc::new(Mutex::new(Some(camera)));
    move || {
        let link = link.clone();
        let camera = camera.lock().unwrap().take();
        Box::pin(async move {
            if let Some(camera) = camera {
                connect(&link, camera).await;
            }
            Ok(Vec::new())
        })
    }
}

async fn connect(link: &CameraLink, camera: Arc<dyn Camera>) -> CameraDetails {
    link.connect(move || async move { Ok(camera) })
        .await
        .expect("connects")
}

async fn load_all(link: &CameraLink) -> Catalog {
    let scope = CatalogOptions {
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
    let scope = CatalogOptions {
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
    let scope = CatalogOptions {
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
    camera.delete(&camera.file(card).unwrap()).await.unwrap();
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
    let scope = CatalogOptions {
        pair_raw_jpeg: true,
    };
    let refresh = link.load_catalog(&[INTERNAL], scope, &|_: CatalogProgress| {});
    let delete = async {
        held.listed.notified().await;
        camera.delete(&camera.file(two).unwrap()).await.unwrap();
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
    link.refresh_cameras(listing(&still)).await;
    assert_eq!(link.session().await, Some(details.session));
    assert_eq!(taken(&seen), [AppEvent::CamerasChanged(still)]);

    let others = vec![usb_camera("usb-14300000")];
    link.refresh_cameras(listing(&others)).await;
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
    let camera = OnUsb::camera(mock(&dir.path().join("a")), "usb-1");
    link.refresh_cameras(connecting_while_listing(&link, camera))
        .await;
    let first = link.session().await.expect("kept");

    // Replaced while the list was being read: the new connection is kept too.
    let camera = OnUsb::camera(mock(&dir.path().join("b")), "usb-2");
    link.refresh_cameras(connecting_while_listing(&link, camera))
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

/// What a catalogue load streamed.
type Streamed = Arc<Mutex<Vec<CatalogProgress>>>;

fn streamed_items(streamed: &Streamed) -> Vec<PhotoItem> {
    streamed
        .lock()
        .unwrap()
        .iter()
        .flat_map(|message| message.new_items.clone())
        .collect()
}

#[tokio::test]
async fn streamed_items_can_be_used_before_the_catalogue_is_done() {
    let dir = tempfile::tempdir().unwrap();
    let (events, _) = recorder();
    let link = CameraLink::new(events);
    let camera = mock(dir.path());
    let held = HeldListing::new(camera.clone());
    let details = connect(&link, held.clone()).await;
    let jpeg = handle(&camera, "Internal memory/DCIM/100MEDIA/IMG_0001.JPG");
    let dng = handle(&camera, "Internal memory/DCIM/100MEDIA/IMG_0001.DNG");
    let two = handle(&camera, "Internal memory/DCIM/100MEDIA/IMG_0002.JPG");

    held.armed.store(true, Ordering::SeqCst);
    let streamed = Streamed::default();
    let record = Arc::clone(&streamed);
    let progress = move |p: CatalogProgress| record.lock().unwrap().push(p);
    let scope = CatalogOptions {
        pair_raw_jpeg: true,
    };
    let load = link.load_catalog(&[INTERNAL], scope, &progress);
    let meanwhile = async {
        held.listed.notified().await;
        // The camera has read its files but not answered yet: the pair goes out on time.
        eventually("the pair is streamed", || async {
            !streamed_items(&streamed).is_empty()
        })
        .await;
        let items = streamed_items(&streamed);
        assert_eq!(items.len(), 1, "{items:?}");
        assert_eq!(items[0].primary, jpeg);
        assert_eq!(items[0].files.len(), 2, "both halves in one item");
        // Its files can be used straight away.
        let (_, files) = link.lookup(&[jpeg, dng]).await.unwrap();
        assert_eq!(files.len(), 2);
        assert!(link.media_target(details.session, dng).await.is_ok());
        // A photo whose partner may still come waits.
        assert_eq!(link.file(two).await.unwrap_err().message, UNKNOWN_FILES);
        // Deleted while the rest loads, as `delete_files` does it: it never comes back.
        camera.delete(&camera.file(jpeg).unwrap()).await.unwrap();
        camera.delete(&camera.file(dng).unwrap()).await.unwrap();
        link.forget_files(details.session, &[jpeg, dng]).await;
        held.release.notify_one();
    };
    let (catalog, ()) = tokio::join!(load, meanwhile);
    let catalog = catalog.unwrap();

    let handles: Vec<u32> = catalog
        .items
        .iter()
        .flat_map(|item| item.files.iter().map(|f| f.handle))
        .collect();
    assert_eq!(handles, [two]);
    let primaries: Vec<u32> = streamed_items(&streamed)
        .iter()
        .map(|item| item.primary)
        .collect();
    assert_eq!(primaries, [jpeg, two], "the rest went out when it answered");
    assert!(link.file(two).await.is_ok());
    assert_eq!(link.file(jpeg).await.unwrap_err().message, UNKNOWN_FILES);
    let messages = streamed.lock().unwrap();
    assert!(messages
        .iter()
        .all(|m| m.storage_id == INTERNAL && !m.from_cache));
    assert!(messages.iter().any(|m| m.total == Some(5)));
}

#[tokio::test]
async fn files_deleted_before_they_are_streamed_are_left_out() {
    let dir = tempfile::tempdir().unwrap();
    let (events, _) = recorder();
    let link = CameraLink::new(events);
    let camera = mock(dir.path());
    let details = connect(&link, camera.clone()).await;
    load_all(&link).await;
    let jpeg = handle(&camera, "Internal memory/DCIM/100MEDIA/IMG_0001.JPG");
    let dng = handle(&camera, "Internal memory/DCIM/100MEDIA/IMG_0001.DNG");

    // Known from the last catalogue and deleted while a new one is read, before its item
    // goes out: the item keeps only what is left.
    link.forget_files(details.session, &[jpeg]).await;
    let opts = CatalogOptions {
        pair_raw_jpeg: true,
    };
    let pair = catalog::build_items(
        &[camera.file(jpeg).unwrap(), camera.file(dng).unwrap()],
        opts,
    );
    let sent = link.index_streamed(details.session, pair, opts).await;
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].primary, dng);
    assert_eq!(sent[0].files.len(), 1);
    assert_eq!(link.file(jpeg).await.unwrap_err().message, UNKNOWN_FILES);
    assert!(link.file(dng).await.is_ok());
    // Nothing goes to a connection that has been replaced.
    let lone = catalog::build_items(&[camera.file(dng).unwrap()], opts);
    assert!(link
        .index_streamed(details.session + 1, lone, opts)
        .await
        .is_empty());
}

#[tokio::test]
async fn a_reconnect_streams_the_saved_listing_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let (events, _) = recorder();
    let cache = Arc::new(Cache::new(dir.path().join("cache")).unwrap());
    let link = CameraLink::saving_listings(events, cache);
    let root = dir.path().join("camera");
    connect(&link, mock(&root)).await;
    let scope = CatalogOptions {
        pair_raw_jpeg: true,
    };
    let fresh = Streamed::default();
    let record = Arc::clone(&fresh);
    let first = link
        .load_catalog(&[], scope, &move |p: CatalogProgress| {
            record.lock().unwrap().push(p)
        })
        .await
        .unwrap();
    assert!(fresh.lock().unwrap().iter().all(|m| !m.from_cache));
    link.disconnect().await;

    // The same camera again, nothing changed on it: each storage's items in one message.
    let camera = Arc::new(MockCamera::open(&root, MockOptions::default()).unwrap());
    let details = connect(&link, camera.clone()).await;
    let cached = Streamed::default();
    let record = Arc::clone(&cached);
    let again = link
        .load_catalog(&[], scope, &move |p: CatalogProgress| {
            record.lock().unwrap().push(p)
        })
        .await
        .unwrap();
    assert_eq!(again.items, first.items);
    let with_items: Vec<CatalogProgress> = cached
        .lock()
        .unwrap()
        .iter()
        .filter(|m| !m.new_items.is_empty())
        .cloned()
        .collect();
    assert_eq!(with_items.len(), 2, "one per storage");
    assert!(with_items.iter().all(|m| m.from_cache));
    let mut streamed: Vec<PhotoItem> = with_items.into_iter().flat_map(|m| m.new_items).collect();
    catalog::sort_items(&mut streamed);
    assert_eq!(streamed, again.items);

    // The saved entries work like fresh ones, deletes included.
    let two = handle(&camera, "Internal memory/DCIM/100MEDIA/IMG_0002.JPG");
    let (conn, files) = link.lookup(&[two]).await.unwrap();
    assert_eq!(conn.session, details.session);
    let outcome = openptp_core::transfer::delete_files(
        conn.camera.as_ref(),
        &openptp_core::media::MediaService::new(Arc::new(
            Cache::new(dir.path().join("media")).unwrap(),
        )),
        &files,
    )
    .await;
    assert_eq!(outcome.deleted, [two]);
}

#[tokio::test]
async fn files_copied_before_are_named_as_their_items_stream() {
    let dir = tempfile::tempdir().unwrap();
    let cache = Arc::new(Cache::new(dir.path().join("cache")).unwrap());
    let root = dir.path().join("camera");
    let camera = mock(&root);
    let one = handle(&camera, "Internal memory/DCIM/100MEDIA/IMG_0001.JPG");
    let three = handle(&camera, "SD card/DCIM/101MEDIA/IMG_0003.JPG");
    {
        let earlier = CopyHistory::new(dir.path().join("copied"));
        for handle in [one, three] {
            earlier.add(&camera.cache_key(), &camera.file(handle).unwrap());
        }
    }
    let (events, _) = recorder();
    let history = Arc::new(CopyHistory::new(dir.path().join("copied")));
    let link = CameraLink::remembering(events, cache, history);
    let scope = CatalogOptions {
        pair_raw_jpeg: true,
    };
    // Read from the camera the first time, from the saved listing the second.
    for from_cache in [false, true] {
        let camera = Arc::new(MockCamera::open(&root, MockOptions::default()).unwrap());
        connect(&link, camera).await;
        let streamed = Streamed::default();
        let record = Arc::clone(&streamed);
        let catalog = link
            .load_catalog(&[], scope, &move |p: CatalogProgress| {
                record.lock().unwrap().push(p)
            })
            .await
            .unwrap();
        let mut copied = catalog.copied;
        copied.sort_unstable();
        assert_eq!(copied, [one, three]);
        for message in streamed.lock().unwrap().iter() {
            let sent: Vec<u32> = message
                .new_items
                .iter()
                .flat_map(|item| item.files.iter().map(|f| f.handle))
                .filter(|handle| [one, three].contains(handle))
                .collect();
            assert_eq!(message.copied, sent, "from the cache: {from_cache}");
        }
    }
}

#[tokio::test]
async fn a_refresh_reads_the_camera_even_when_a_saved_listing_matches() {
    let dir = tempfile::tempdir().unwrap();
    let (events, _) = recorder();
    let cache = Arc::new(Cache::new(dir.path().join("cache")).unwrap());
    let link = CameraLink::saving_listings(events, cache);
    let root = dir.path().join("camera");
    connect(&link, mock(&root)).await;
    let scope = CatalogOptions {
        pair_raw_jpeg: true,
    };
    let load = |link: CameraLink| async move {
        let heard = Streamed::default();
        let record = Arc::clone(&heard);
        let catalog = link
            .load_catalog(&[], scope, &move |p: CatalogProgress| {
                record.lock().unwrap().push(p)
            })
            .await
            .unwrap();
        let from_cache = heard.lock().unwrap().iter().any(|m| m.from_cache);
        (catalog, from_cache)
    };
    let (first, from_cache) = load(link.clone()).await;
    assert!(!from_cache);
    link.disconnect().await;

    let camera = Arc::new(MockCamera::open(&root, MockOptions::default()).unwrap());
    connect(&link, camera).await;
    let (again, from_cache) = load(link.clone()).await;
    assert!(
        from_cache,
        "a connection's first look uses the saved listing"
    );
    assert_eq!(again.items, first.items);
    // A refresh on the same connection reads the camera, nothing changed or not: something
    // the handles and free space don't show (protection, say) may have.
    let (refreshed, from_cache) = load(link.clone()).await;
    assert!(!from_cache, "a refresh reads the camera");
    assert_eq!(refreshed.items, first.items);
}

/// A lister that answers whatever is on `bus` at the time.
fn bus_listing(
    bus: &Arc<Mutex<Vec<CameraSummary>>>,
) -> impl Fn() -> futures::future::Ready<CoreResult<Vec<CameraSummary>>> + Clone + Send + Sync + 'static
{
    let bus = Arc::clone(bus);
    move || futures::future::ready(Ok(bus.lock().unwrap().clone()))
}

/// The camera ids each `cameras-changed` event reported, oldest first.
fn reported(events: &Events) -> Vec<Vec<String>> {
    taken(events)
        .into_iter()
        .map(|event| match event {
            AppEvent::CamerasChanged(cameras) => cameras.into_iter().map(|c| c.id).collect(),
            other => panic!("{other:?}"),
        })
        .collect()
}

#[tokio::test(start_paused = true)]
async fn a_camera_is_reported_once_it_has_stayed_on_the_bus() {
    let (events, seen) = recorder();
    let link = CameraLink::new(events);
    let bus: Arc<Mutex<Vec<CameraSummary>>> = Arc::default();
    let list = bus_listing(&bus);

    // Nothing on the bus when OpenPTP first looks.
    link.refresh_cameras(list.clone()).await;
    assert_eq!(reported(&seen), [Vec::<String>::new()]);

    // The camera appears, drops off half a second later and comes back half a second after
    // that, as a camera re-enumerating straight after it is plugged in does.
    bus.lock().unwrap().push(usb_camera("usb-1"));
    link.refresh_cameras(list.clone()).await;
    assert!(link.settled_cameras(list.clone()).await.unwrap().is_empty());
    tokio::time::sleep(Duration::from_millis(500)).await;
    bus.lock().unwrap().clear();
    link.refresh_cameras(list.clone()).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    bus.lock().unwrap().push(usb_camera("usb-1"));
    link.refresh_cameras(list.clone()).await;

    // Reported only once it has stayed, counted from its return.
    tokio::time::sleep(CAMERA_SETTLE - Duration::from_millis(100)).await;
    let before = reported(&seen);
    assert!(before.iter().all(|ids| ids.is_empty()), "{before:?}");
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(reported(&seen), [vec!["usb-1".to_string()]]);
    assert_eq!(link.settled_cameras(list.clone()).await.unwrap().len(), 1);

    // Another camera coming starts its own wait; the first stays reported.
    bus.lock().unwrap().push(usb_camera("usb-2"));
    link.refresh_cameras(list.clone()).await;
    assert_eq!(reported(&seen), [vec!["usb-1".to_string()]]);
    tokio::time::sleep(CAMERA_SETTLE + Duration::from_millis(10)).await;
    assert_eq!(
        reported(&seen),
        [vec!["usb-1".to_string(), "usb-2".to_string()]]
    );
}

#[tokio::test(start_paused = true)]
async fn cameras_there_from_the_start_and_the_connected_one_are_not_held_back() {
    let dir = tempfile::tempdir().unwrap();
    let (events, seen) = recorder();
    let link = CameraLink::new(events);

    // Plugged in before OpenPTP first looked.
    let cameras = link
        .settled_cameras(listing(&[usb_camera("usb-3")]))
        .await
        .unwrap();
    assert_eq!(cameras.len(), 1);

    // A connected camera that comes back on the bus, after a USB reset say.
    connect(&link, OnUsb::camera(mock(dir.path()), "usb-7")).await;
    link.refresh_cameras(listing(&[usb_camera("usb-3"), usb_camera("usb-7")]))
        .await;
    assert_eq!(
        reported(&seen),
        [vec!["usb-3".to_string(), "usb-7".to_string()]]
    );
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
