use super::*;

#[test]
fn release_backoff_grows_from_150_to_300_ms() {
    let pauses: Vec<u64> = (1..=RELEASE_ATTEMPTS)
        .map(|a| release_backoff(a).as_millis() as u64)
        .collect();
    assert_eq!(
        pauses,
        vec![150, 175, 200, 225, 250, 275, 300, 300, 300, 300]
    );
    // Ten attempts with these pauses fit the release window with room for the claims.
    let total: u64 = pauses.iter().take(RELEASE_ATTEMPTS as usize - 1).sum();
    assert!(Duration::from_millis(total) < RELEASE_WINDOW);
}

/// What the scripted claims below answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Claim {
    Held,
    Broken,
}

impl std::fmt::Display for Claim {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}

fn stopped(action: &str) -> release::Release {
    release::Release {
        report: crate::model::ReleaseReport {
            actions: vec![action.to_string()],
            released: true,
        },
        other_holder: None,
    }
}

fn found_nothing() -> release::Release {
    release::Release {
        report: crate::model::ReleaseReport {
            actions: vec!["ptpcamerad wasn't running.".into()],
            released: false,
        },
        other_holder: None,
    }
}

/// Run `claim_releasing` with scripted releases and claims; returns the result and how
/// many of each ran.
async fn scripted_claim(
    releases: Vec<release::Release>,
    claims: Vec<Result<u8, Claim>>,
    restarts: bool,
) -> (Result<u8, Unclaimed<Claim>>, usize, usize) {
    let releases = Mutex::new(std::collections::VecDeque::from(releases));
    let claims = Mutex::new(std::collections::VecDeque::from(claims));
    let (released, claimed) = (Mutex::new(0usize), Mutex::new(0usize));
    let result = claim_releasing(
        || {
            *released.lock().unwrap() += 1;
            let next = releases
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or_else(found_nothing);
            async move { next }
        },
        || {
            *claimed.lock().unwrap() += 1;
            let next = claims
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or(Err(Claim::Held));
            async move { next }
        },
        |err: &Claim| *err == Claim::Held,
        restarts,
    )
    .await;
    let counts = (*released.lock().unwrap(), *claimed.lock().unwrap());
    (result, counts.0, counts.1)
}

#[tokio::test(start_paused = true)]
async fn a_release_that_found_nothing_is_not_repeated() {
    let (result, releases, claims) = scripted_claim(vec![found_nothing()], vec![], true).await;
    assert_eq!((releases, claims), (1, 1));
    match result {
        Err(Unclaimed::Held {
            technical, actions, ..
        }) => {
            assert_eq!(technical, "Held");
            assert_eq!(actions, ["ptpcamerad wasn't running."]);
        }
        other => panic!("{other:?}"),
    }
}

#[tokio::test(start_paused = true)]
async fn a_holder_that_restarts_is_released_before_each_claim() {
    // launchd relaunches the service before the first two claims; the gap after the
    // second stop finds nothing running, and the next claim still gets its release.
    let (result, releases, claims) = scripted_claim(
        vec![stopped("Stopped ptpcamerad (pid 523)."), found_nothing()],
        vec![Err(Claim::Held), Err(Claim::Held), Ok(7)],
        true,
    )
    .await;
    assert_eq!(result.unwrap(), 7);
    assert_eq!((releases, claims), (3, 3));
}

#[tokio::test(start_paused = true)]
async fn a_holder_that_stays_stopped_is_released_once() {
    let (result, releases, claims) = scripted_claim(
        vec![stopped(
            "Unmounted Test Camera (gphoto2://%5Busb%3A001%2C007%5D/).",
        )],
        vec![Err(Claim::Held), Err(Claim::Held), Ok(7)],
        false,
    )
    .await;
    assert_eq!(result.unwrap(), 7);
    assert_eq!((releases, claims), (1, 3));
}

#[tokio::test(start_paused = true)]
async fn another_app_holding_the_camera_ends_the_attempts() {
    let editor = release::Release {
        report: crate::model::ReleaseReport {
            actions: vec!["Held by Photo Editor (pid 812), which OpenPTP doesn't stop.".into()],
            released: false,
        },
        other_holder: Some("Photo Editor (pid 812)".into()),
    };
    let (result, releases, claims) = scripted_claim(
        vec![stopped("Stopped ptpcamerad (pid 523)."), editor],
        vec![],
        true,
    )
    .await;
    assert_eq!((releases, claims), (2, 2));
    match result {
        Err(Unclaimed::Held { other_holder, .. }) => {
            assert_eq!(other_holder.as_deref(), Some("Photo Editor (pid 812)"));
        }
        other => panic!("{other:?}"),
    }
}

#[tokio::test(start_paused = true)]
async fn other_claim_failures_end_at_once() {
    let (result, _, claims) = scripted_claim(
        vec![stopped("Stopped ptpcamerad (pid 523).")],
        vec![Err(Claim::Broken)],
        true,
    )
    .await;
    assert!(matches!(result, Err(Unclaimed::Failed(Claim::Broken))));
    assert_eq!(claims, 1);
}

#[tokio::test(start_paused = true)]
async fn attempts_stop_within_the_release_window() {
    let releases = (0..20).map(|_| stopped("Stopped ptpcamerad.")).collect();
    let (result, releases, claims) = scripted_claim(releases, vec![], true).await;
    assert!(matches!(result, Err(Unclaimed::Held { .. })));
    assert!(claims <= RELEASE_ATTEMPTS as usize && releases == claims);
}

#[test]
fn stuck_sessions_are_timeouts_io_faults_and_garbled_replies() {
    assert!(is_stuck(&PtpError::Timeout));
    assert!(is_stuck(&PtpError::Io(std::io::Error::other("stall"))));
    assert!(is_stuck(&PtpError::invalid_data(
        "expected Response container type (3), got 2"
    )));
    assert!(!is_stuck(&PtpError::Disconnected));
    assert!(!is_stuck(&PtpError::Protocol {
        code: ResponseCode::SessionAlreadyOpen,
        operation: OperationCode::OpenSession,
    }));
}

#[test]
fn exclusive_access_details() {
    let detail = exclusive_access_detail(
        Some("ptpcamerad (pid 523)"),
        &[
            "Stopped ptpcamerad (pid 523).".to_string(),
            "Stopped ptpcamerad (pid 530).".to_string(),
        ],
        "USB error: could not be opened for exclusive access",
    );
    assert_eq!(
        detail,
        "Held by ptpcamerad (pid 523). Tried: Stopped ptpcamerad (pid 523). \
         Stopped ptpcamerad (pid 530). USB error: could not be opened for exclusive access"
    );
    assert_eq!(exclusive_access_detail(None, &[], ""), "");
}

#[test]
fn non_usb_ids_are_rejected_before_any_io() {
    let mut summary = discovery::demo_summary();
    assert_eq!(
        location_of(&summary).unwrap_err().kind,
        ErrorKind::InvalidInput
    );
    summary.id = "usb-1f".into();
    assert_eq!(location_of(&summary).unwrap(), 0x1f);
}

#[tokio::test]
async fn opening_a_non_usb_camera_fails_cleanly() {
    let err = PtpCamera::open(discovery::demo_summary(), &OpenOptions::default())
        .await
        .err()
        .unwrap();
    assert_eq!(err.kind, ErrorKind::InvalidInput);
}

#[tokio::test(start_paused = true)]
async fn busy_answers_are_retried_a_few_times() {
    let mut calls = 0;
    let result: Result<(), PtpError> = retry_busy(|| {
        calls += 1;
        async {
            Err(PtpError::Protocol {
                code: ResponseCode::DeviceBusy,
                operation: OperationCode::DeleteObject,
            })
        }
    })
    .await;
    assert!(matches!(
        result,
        Err(PtpError::Protocol {
            code: ResponseCode::DeviceBusy,
            ..
        })
    ));
    assert_eq!(calls, BUSY_ATTEMPTS);

    let mut calls = 0;
    let result = retry_busy(|| {
        calls += 1;
        let busy = calls == 1;
        async move {
            if busy {
                Err(PtpError::Protocol {
                    code: ResponseCode::DeviceBusy,
                    operation: OperationCode::GetThumb,
                })
            } else {
                Ok(7)
            }
        }
    })
    .await;
    assert_eq!(result.unwrap(), 7);
    assert_eq!(calls, 2);

    let mut calls = 0;
    let result: Result<(), PtpError> = retry_busy(|| {
        calls += 1;
        async { Err(PtpError::Timeout) }
    })
    .await;
    assert!(matches!(result, Err(PtpError::Timeout)));
    assert_eq!(calls, 1);
}

/// `PtpCamera` against the scripted camera in `fake.rs`, quirks included, through a real
/// `PtpSession`.
mod end_to_end {
    use std::sync::{Arc, Mutex};

    use mtp_rs::transport::Transport;

    use super::super::fake::{self, FakeTransport, State};
    use super::*;
    use crate::camera::ListSink;
    use crate::model::{CatalogProgress, FileFormat, StorageKind};

    const GET_OBJECT_HANDLES: u16 = 0x1007;
    const GET_OBJECT_INFO: u16 = 0x1008;
    const GET_OBJECT: u16 = 0x1009;
    const DELETE_OBJECT: u16 = 0x100B;
    const GET_PARTIAL_OBJECT: u16 = 0x101B;
    const GET_OBJECT_PROP_LIST: u16 = 0x9805;

    async fn connect(state: State) -> (PtpCamera, Arc<Mutex<State>>) {
        let shared = Arc::new(Mutex::new(state));
        (reconnect(&shared).await, shared)
    }

    /// A new session with the scripted camera, as after unplugging it and plugging it in.
    async fn reconnect(shared: &Arc<Mutex<State>>) -> PtpCamera {
        let transport: Arc<dyn Transport> = Arc::new(FakeTransport(Arc::clone(shared)));
        let session = PtpSession::open(transport, 1).await.unwrap();
        let device_info = session.get_device_info().await.unwrap();
        let summary = CameraSummary {
            id: "usb-1a2b".into(),
            manufacturer: None,
            model: "Test Camera".into(),
            serial: None,
            vendor_id: 0x1234,
            product_id: 0x5678,
            usb_speed: Some("USB 2.0 (480 Mbit/s)".into()),
            slow_link: false,
            is_demo: false,
        };
        PtpCamera::assemble(summary, session, device_info)
    }

    fn log(state: &Arc<Mutex<State>>) -> Vec<u16> {
        state.lock().unwrap().log.clone()
    }

    fn sent(state: &Arc<Mutex<State>>, operation: u16) -> usize {
        log(state).iter().filter(|op| **op == operation).count()
    }

    /// A catalogue entry for an object in DCIM/100MEDIA, as a walk of the scripted camera
    /// makes it.
    fn entry(handle: u32, name: &str, size: u64) -> CameraFile {
        CameraFile {
            handle,
            storage_id: fake::INTERNAL,
            parent: fake::MEDIA_100,
            folder: "DCIM/100MEDIA".into(),
            filename: name.into(),
            format: FileFormat::from_filename(name),
            size,
            captured_at: Some("2026-11-04T10:15:30".into()),
            modified_at: Some("2026-11-04T10:15:31".into()),
            width: Some(7_008),
            height: Some(4_672),
            protected: false,
            has_thumbnail: false,
        }
    }

    /// The catalogue entry of `handle` on internal memory, from a walk.
    async fn listed(camera: &PtpCamera, handle: u32) -> CameraFile {
        camera
            .list_files(fake::INTERNAL, &no_progress)
            .await
            .unwrap()
            .into_iter()
            .find(|f| f.handle == handle)
            .unwrap()
    }

    /// What a listing told its sink.
    #[derive(Default)]
    struct Heard {
        progress: Mutex<Vec<CatalogProgress>>,
        files: Mutex<Vec<(Vec<CameraFile>, bool)>>,
    }

    impl Heard {
        fn files(&self) -> Vec<CameraFile> {
            self.files
                .lock()
                .unwrap()
                .iter()
                .flat_map(|(files, _)| files.clone())
                .collect()
        }

        fn cached(&self) -> Vec<bool> {
            self.files.lock().unwrap().iter().map(|(_, c)| *c).collect()
        }
    }

    #[async_trait]
    impl ListSink for Heard {
        async fn progress(&self, progress: CatalogProgress) {
            self.progress.lock().unwrap().push(progress);
        }

        async fn files(&self, files: Vec<CameraFile>, from_cache: bool) {
            self.files.lock().unwrap().push((files, from_cache));
        }
    }

    /// List internal memory with the listings saved in `cache`.
    async fn list_saving(
        camera: &PtpCamera,
        cache: &crate::cache::Cache,
        free_bytes: u64,
    ) -> (Vec<CameraFile>, Heard) {
        let heard = Heard::default();
        let request = ListRequest {
            sink: &heard,
            saved: Some(cache),
            reuse: true,
            free_bytes,
        };
        let files = camera.list_storage(fake::INTERNAL, &request).await.unwrap();
        (files, heard)
    }

    fn data(state: &Arc<Mutex<State>>, handle: u32) -> Vec<u8> {
        state.lock().unwrap().objects[&handle].data.clone()
    }

    async fn fetch(
        camera: &PtpCamera,
        handle: u32,
        size_hint: u64,
        cancel: &CancelToken,
    ) -> (CoreResult<u64>, Vec<u8>) {
        let mut received = Vec::new();
        let mut sink = |chunk: &[u8]| -> CoreResult<()> {
            received.extend_from_slice(chunk);
            Ok(())
        };
        let result = camera.download(handle, size_hint, &mut sink, cancel).await;
        (result, received)
    }

    fn no_progress(_: CatalogProgress) {}

    #[tokio::test]
    async fn identity_details_and_storages() {
        let (camera, _) = connect(State::camera()).await;
        let summary = camera.summary();
        assert_eq!(summary.id, "usb-1a2b");
        assert_eq!(summary.serial.as_deref(), Some("00123456"));
        assert_eq!(summary.manufacturer.as_deref(), Some("Camera Maker Ltd."));
        assert_eq!(camera.cache_key(), "1234-5678-00123456");

        let details = camera.details().await.unwrap();
        assert_eq!(details.firmware.as_deref(), Some("1.11"));
        assert_eq!(details.battery_percent, Some(76));
        assert_eq!(details.session, 0);
        let caps = &details.capabilities;
        assert!(caps.can_delete && caps.can_partial_read && caps.can_thumbnail);
        assert!(!caps.can_upload);
        assert_eq!(
            caps.vendor_extension.as_deref(),
            Some("microsoft.com: 1.0;")
        );
        assert!(caps.supported_operations.contains(&"0x101B".to_string()));

        let storages: Vec<(u32, &str, StorageKind, bool, bool)> = details
            .storages
            .iter()
            .map(|s| (s.id, s.label.as_str(), s.kind, s.is_media, s.read_only))
            .collect();
        assert_eq!(
            storages,
            vec![
                (
                    fake::SD_CARD,
                    "SD card",
                    StorageKind::Removable,
                    true,
                    false
                ),
                (
                    fake::INTERNAL,
                    "Internal memory",
                    StorageKind::Internal,
                    true,
                    false
                ),
                (
                    fake::LICENCE,
                    "Software License",
                    StorageKind::Internal,
                    false,
                    true
                ),
            ]
        );
        assert_eq!(details.storages[0].free_bytes, 48_000_000_000);
    }

    #[tokio::test]
    async fn lists_dcim_with_one_flat_listing() {
        let (camera, state) = connect(State::camera()).await;
        let files = camera
            .list_files(fake::INTERNAL, &no_progress)
            .await
            .unwrap();
        // Newest (highest handle) first.
        let names: Vec<(&str, &str)> = files
            .iter()
            .map(|f| (f.folder.as_str(), f.filename.as_str()))
            .collect();
        assert_eq!(
            names,
            vec![
                ("DCIM/100MEDIA", "IMG_0002.JPG"),
                ("DCIM/100MEDIA", "IMG_0001.DNG"),
                ("DCIM/100MEDIA", "IMG_0001.JPG"),
            ]
        );
        let jpg = &files[2];
        assert_eq!(
            (jpg.handle, jpg.parent, jpg.storage_id),
            (fake::JPG, fake::MEDIA_100, fake::INTERNAL)
        );
        assert_eq!(jpg.size, 150_000);
        assert_eq!(jpg.format, FileFormat::Jpeg);
        assert_eq!(jpg.captured_at.as_deref(), Some("2026-11-04T10:15:30"));
        assert_eq!(jpg.modified_at.as_deref(), Some("2026-11-04T10:15:31"));
        assert_eq!((jpg.width, jpg.height), (Some(7_008), Some(4_672)));
        assert!(jpg.has_thumbnail && !jpg.protected);
        assert_eq!(files[1].format, FileFormat::Dng);
        assert!(!files[1].has_thumbnail);
        assert!(files[0].protected);

        // One listing covers everything; each object is read once, the folders as soon
        // as the first file needs its path.
        let listings = log(&state)
            .iter()
            .filter(|op| **op == GET_OBJECT_HANDLES)
            .count();
        assert_eq!(listings, 1, "the flat listing only");
        assert_eq!(
            state.lock().unwrap().info_reads,
            [
                fake::PROTECTED,
                fake::MEDIA_100,
                fake::DCIM,
                fake::DNG,
                fake::JPG
            ]
        );

        assert!(camera
            .list_files(fake::SD_CARD, &no_progress)
            .await
            .unwrap()
            .is_empty());
        let licence = camera
            .list_files(fake::LICENCE, &no_progress)
            .await
            .unwrap();
        assert_eq!(licence.len(), 1);
        assert_eq!(licence[0].folder, "");
    }

    #[tokio::test]
    async fn files_stream_to_the_sink_as_they_are_read() {
        let (camera, _) = connect(State::camera()).await;
        let heard = Heard::default();
        let files = camera
            .list_storage(fake::INTERNAL, &ListRequest::new(&heard))
            .await
            .unwrap();
        assert_eq!(heard.files(), files);
        assert!(heard.cached().iter().all(|cached| !cached));
        let progress = heard.progress.lock().unwrap();
        assert_eq!(progress.first().unwrap().total, Some(5), "known up front");
        let last = progress.last().unwrap();
        assert_eq!((last.scanned, last.total), (5, Some(5)));
    }

    /// The listing of each storage is saved, and a reconnect that finds the camera listing
    /// exactly the same objects with the same free space uses it instead of reading every
    /// ObjectInfo again. Anything else reads the camera afresh.
    #[tokio::test]
    async fn a_reconnect_reuses_the_saved_listing_while_nothing_changed() {
        const FREE: u64 = 48_000_000_000;
        let tmp = tempfile::tempdir().unwrap();
        let cache = crate::cache::Cache::new(tmp.path().join("cache")).unwrap();
        let (camera, state) = connect(State::camera()).await;
        let (walked, _) = list_saving(&camera, &cache, FREE).await;
        assert_eq!(walked.len(), 3);
        assert_eq!(state.lock().unwrap().info_reads.len(), 5);

        // Plugged in again: one listing, no ObjectInfo, every file at once.
        let camera = reconnect(&state).await;
        state.lock().unwrap().log.clear();
        state.lock().unwrap().info_reads.clear();
        let (files, heard) = list_saving(&camera, &cache, FREE).await;
        assert_eq!(files, walked);
        assert_eq!(heard.files(), walked);
        assert_eq!(heard.cached(), [true]);
        assert!(state.lock().unwrap().info_reads.is_empty());
        assert_eq!(sent(&state, GET_OBJECT_HANDLES), 1);
        let last = heard.progress.lock().unwrap().last().cloned().unwrap();
        assert_eq!((last.scanned, last.total), (5, Some(5)));
        // The saved folders are known: refusing one costs no USB traffic.
        let asked = log(&state).len();
        let err = camera
            .delete(&entry(fake::MEDIA_100, "100MEDIA", 0))
            .await
            .unwrap_err();
        assert_eq!(err.kind, ErrorKind::InvalidInput);
        assert_eq!(log(&state).len(), asked);

        // Other free space: read afresh.
        let camera = reconnect(&state).await;
        state.lock().unwrap().info_reads.clear();
        let (files, heard) = list_saving(&camera, &cache, FREE - 4_096).await;
        assert_eq!(files, walked);
        assert!(!heard.cached().contains(&true));
        assert_eq!(state.lock().unwrap().info_reads.len(), 5);

        // A new photo with the space the last listing saw: read afresh, and saved.
        state.lock().unwrap().objects.insert(
            0x0200_0004,
            fake::FakeObject::file("IMG_0003.JPG", fake::pattern(2_000, 4)),
        );
        let camera = reconnect(&state).await;
        let (files, heard) = list_saving(&camera, &cache, FREE - 4_096).await;
        assert_eq!(files.len(), 4);
        assert_eq!(files[0].filename, "IMG_0003.JPG", "newest first");
        assert!(heard.cached().iter().all(|cached| !cached));
        let camera = reconnect(&state).await;
        state.lock().unwrap().info_reads.clear();
        let (again, heard) = list_saving(&camera, &cache, FREE - 4_096).await;
        assert_eq!(again, files);
        assert_eq!(heard.cached(), [true]);
        assert!(state.lock().unwrap().info_reads.is_empty());

        // A deleted photo changes the handles.
        state.lock().unwrap().objects.remove(&fake::DNG);
        let camera = reconnect(&state).await;
        let (files, heard) = list_saving(&camera, &cache, FREE - 4_096).await;
        assert_eq!(files.len(), 3);
        assert!(!heard.cached().contains(&true));
    }

    #[tokio::test]
    async fn listings_with_holes_are_not_saved() {
        const FREE: u64 = 48_000_000_000;
        let tmp = tempfile::tempdir().unwrap();
        let cache = crate::cache::Cache::new(tmp.path().join("cache")).unwrap();
        let mut scripted = State::camera();
        scripted.undescribable.push(fake::DNG);
        let (camera, state) = connect(scripted).await;
        assert_eq!(list_saving(&camera, &cache, FREE).await.0.len(), 2);
        // The next connection tries the object it couldn't read again.
        state.lock().unwrap().undescribable.clear();
        let camera = reconnect(&state).await;
        let (files, heard) = list_saving(&camera, &cache, FREE).await;
        assert_eq!(files.len(), 3);
        assert!(!heard.cached().contains(&true));
    }

    /// A camera with GetObjectPropList describes every object in one request per property.
    #[tokio::test]
    async fn getobjectproplist_describes_every_object_at_once() {
        let (camera, state) = connect(State::camera().with_operation(GET_OBJECT_PROP_LIST)).await;
        let files = camera
            .list_files(fake::INTERNAL, &no_progress)
            .await
            .unwrap();
        assert!(
            state.lock().unwrap().info_reads.is_empty(),
            "no GetObjectInfo at all"
        );
        assert_eq!(sent(&state, GET_OBJECT_PROP_LIST), 8);
        assert_eq!(sent(&state, GET_OBJECT_HANDLES), 1);

        // The same files as one GetObjectInfo each gives, but for what a property list
        // doesn't carry.
        let (plain, _) = connect(State::camera()).await;
        let expected: Vec<CameraFile> = plain
            .list_files(fake::INTERNAL, &no_progress)
            .await
            .unwrap()
            .into_iter()
            .map(|f| CameraFile {
                width: None,
                height: None,
                has_thumbnail: false,
                ..f
            })
            .collect();
        assert_eq!(files, expected);
        assert!(files.iter().any(|f| f.protected));
    }

    #[tokio::test]
    async fn without_a_usable_property_list_each_object_is_read() {
        // The camera won't give protection status: every object is read on its own, and
        // the property list isn't asked for again this session.
        let mut scripted = State::camera().with_operation(GET_OBJECT_PROP_LIST);
        scripted.prop_list_refused.push(0xDC03);
        let (camera, state) = connect(scripted).await;
        let files = camera
            .list_files(fake::INTERNAL, &no_progress)
            .await
            .unwrap();
        assert_eq!(files.len(), 3);
        assert!(files.iter().any(|f| f.protected));
        assert_eq!(state.lock().unwrap().info_reads.len(), 5);
        let asked = sent(&state, GET_OBJECT_PROP_LIST);
        assert_eq!(asked, 6, "it stopped at the refused property");
        camera
            .list_files(fake::INTERNAL, &no_progress)
            .await
            .unwrap();
        assert_eq!(sent(&state, GET_OBJECT_PROP_LIST), asked);

        // An object the answers leave a property out for is read on its own.
        let mut scripted = State::camera().with_operation(GET_OBJECT_PROP_LIST);
        scripted.prop_list_left_out.push((fake::JPG, 0xDC07));
        let (camera, state) = connect(scripted).await;
        let files = camera
            .list_files(fake::INTERNAL, &no_progress)
            .await
            .unwrap();
        assert_eq!(files.len(), 3);
        assert_eq!(state.lock().unwrap().info_reads, [fake::JPG]);
    }

    #[tokio::test]
    async fn objects_the_camera_cant_describe_are_left_out() {
        let mut scripted = State::camera();
        scripted.undescribable.push(fake::DNG);
        let (camera, _) = connect(scripted).await;
        let files = camera
            .list_files(fake::INTERNAL, &no_progress)
            .await
            .unwrap();
        assert_eq!(files.len(), 2);
        assert!(files.iter().all(|f| f.handle != fake::DNG));
    }

    #[tokio::test]
    async fn thumbnails_and_ranges() {
        let (camera, state) = connect(State::camera()).await;
        let thumb = camera.camera_thumbnail(fake::JPG).await.unwrap().unwrap();
        assert_eq!(&thumb[..2], &[0xFF, 0xD8]);
        assert_eq!(camera.camera_thumbnail(fake::DNG).await.unwrap(), None);

        let original = data(&state, fake::JPG);
        let range = camera.read_range(fake::JPG, 100, 50).await.unwrap();
        assert_eq!(range, original[100..150]);
        let tail = camera.read_range(fake::JPG, 149_990, 100).await.unwrap();
        assert_eq!(tail, original[149_990..]);

        let before = log(&state).len();
        assert!(camera.read_range(fake::JPG, 0, 0).await.unwrap().is_empty());
        assert_eq!(
            log(&state).len(),
            before,
            "an empty read never reaches the camera"
        );

        let missing = camera.read_range(0x0999_9999, 0, 10).await.unwrap_err();
        assert_eq!(missing.kind, ErrorKind::NotFound);
    }

    #[tokio::test]
    async fn windowed_downloads_match_the_file() {
        let (camera, state) = connect(State::camera()).await;
        let cancel = CancelToken::new();
        let (result, bytes) = fetch(&camera, fake::JPG, 150_000, &cancel).await;
        assert_eq!(result.unwrap(), 150_000);
        assert_eq!(bytes, data(&state, fake::JPG));
        assert!(log(&state).contains(&GET_PARTIAL_OBJECT));
        assert!(!log(&state).contains(&GET_OBJECT));

        // Unknown size: read until a short window.
        let (result, bytes) = fetch(&camera, fake::DNG, 0, &cancel).await;
        assert_eq!(result.unwrap(), 90_000);
        assert_eq!(bytes, data(&state, fake::DNG));

        // A catalogue size the camera can't deliver fails the size check.
        let (result, _) = fetch(&camera, fake::JPG, 200_000, &cancel).await;
        let err = result.unwrap_err();
        assert_eq!(err.kind, ErrorKind::Protocol);
        assert_eq!(
            err.detail.as_deref(),
            Some("received 150000 of 200000 bytes")
        );

        cancel.cancel();
        let (result, bytes) = fetch(&camera, fake::JPG, 150_000, &cancel).await;
        assert!(result.unwrap_err().is_cancelled());
        assert!(bytes.is_empty());
    }

    #[tokio::test]
    async fn whole_object_stream_without_partial_reads() {
        let (camera, state) = connect(State::camera().without_operation(0x101B)).await;
        assert!(
            !camera
                .details()
                .await
                .unwrap()
                .capabilities
                .can_partial_read
        );
        let (result, bytes) = fetch(&camera, fake::JPG, 150_000, &CancelToken::new()).await;
        assert_eq!(result.unwrap(), 150_000);
        assert_eq!(bytes, data(&state, fake::JPG));
        assert!(log(&state).contains(&GET_OBJECT));
        assert!(!log(&state).contains(&GET_PARTIAL_OBJECT));

        let err = camera.read_range(fake::JPG, 0, 10).await.unwrap_err();
        assert_eq!(err.kind, ErrorKind::Unsupported);
    }

    #[tokio::test]
    async fn cancelling_a_stream_cancels_on_the_camera_and_keeps_the_session() {
        let (camera, state) = connect(State::camera().without_operation(0x101B)).await;
        let cancel = CancelToken::new();
        let mut chunks = 0;
        let mut sink = |_: &[u8]| -> CoreResult<()> {
            chunks += 1;
            cancel.cancel();
            Ok(())
        };
        let err = camera
            .download(fake::JPG, 150_000, &mut sink, &cancel)
            .await
            .unwrap_err();
        assert!(err.is_cancelled());
        assert_eq!(chunks, 1);
        assert_eq!(state.lock().unwrap().cancels, 1);
        // The session carries on.
        assert_eq!(camera.details().await.unwrap().storages.len(), 3);
    }

    #[tokio::test]
    async fn deletes() {
        let (camera, _) = connect(State::camera()).await;
        let jpg = listed(&camera, fake::JPG).await;
        let protected = listed(&camera, fake::PROTECTED).await;
        camera.delete(&jpg).await.unwrap();
        let files = camera
            .list_files(fake::INTERNAL, &no_progress)
            .await
            .unwrap();
        assert!(files.iter().all(|f| f.handle != fake::JPG));

        let again = camera.delete(&jpg).await.unwrap_err();
        assert_eq!(again.kind, ErrorKind::NotFound);
        assert_eq!(again.message, "The file is no longer on the camera.");

        let protected = camera.delete(&protected).await.unwrap_err();
        assert_eq!(protected.kind, ErrorKind::WriteProtected);
        assert_eq!(protected.message, "This file is protected on the camera.");
    }

    #[tokio::test]
    async fn folders_are_never_deleted() {
        let deletes = |state: &Arc<Mutex<State>>| {
            log(state).iter().filter(|op| **op == DELETE_OBJECT).count()
        };
        let refused = |err: CoreError| {
            assert_eq!(err.kind, ErrorKind::InvalidInput);
            assert_eq!(err.message, "Only files can be deleted, not folders.");
            err.detail.unwrap()
        };

        // Without a catalogue walk, the camera is asked what the handle is.
        let (camera, state) = connect(State::camera()).await;
        let detail = refused(
            camera
                .delete(&entry(fake::MEDIA_100, "100MEDIA", 0))
                .await
                .unwrap_err(),
        );
        assert!(detail.contains("0x01000002"), "{detail}");
        assert_eq!(log(&state).last(), Some(&GET_OBJECT_INFO));
        assert_eq!(deletes(&state), 0);
        assert!(state.lock().unwrap().objects.contains_key(&fake::MEDIA_100));
        // A file it hasn't walked is checked the same way, then deleted.
        camera
            .delete(&entry(fake::DNG, "IMG_0001.DNG", 90_000))
            .await
            .unwrap();
        assert_eq!(deletes(&state), 1);
        // The "every object" and "root" sentinels never reach the camera.
        for sentinel in [0, 0xFFFF_FFFF] {
            refused(
                camera
                    .delete(&entry(sentinel, "IMG_0001.JPG", 1))
                    .await
                    .unwrap_err(),
            );
        }
        assert_eq!(deletes(&state), 1);

        // After a walk, the folders it found are refused without asking again.
        let (camera, state) = connect(State::camera()).await;
        let jpg = listed(&camera, fake::JPG).await;
        let asked = log(&state).len();
        for (folder, name) in [(fake::DCIM, "DCIM"), (fake::MEDIA_100, "100MEDIA")] {
            refused(camera.delete(&entry(folder, name, 0)).await.unwrap_err());
        }
        assert_eq!(log(&state).len(), asked, "no USB traffic for known folders");
        camera.delete(&jpg).await.unwrap();
        assert_eq!(
            log(&state)[asked..],
            [GET_OBJECT_INFO, DELETE_OBJECT],
            "a walked file is asked about once more, then deleted"
        );
        let state = state.lock().unwrap();
        assert!(state.objects.contains_key(&fake::DCIM));
        assert!(state.objects.contains_key(&fake::MEDIA_100));
    }

    /// Right before DeleteObject the camera is asked about the file again, and a file that
    /// isn't the one the catalogue lists any more stays where it is.
    #[tokio::test]
    async fn a_file_that_changed_since_it_was_listed_is_not_deleted() {
        let deletes = |state: &Arc<Mutex<State>>| {
            log(state).iter().filter(|op| **op == DELETE_OBJECT).count()
        };
        let (camera, state) = connect(State::camera()).await;
        let jpg = listed(&camera, fake::JPG).await;
        let dng = listed(&camera, fake::DNG).await;

        // Another size under the same handle.
        state
            .lock()
            .unwrap()
            .objects
            .get_mut(&fake::JPG)
            .unwrap()
            .data = fake::pattern(150_001, 1);
        let err = camera.delete(&jpg).await.unwrap_err();
        assert_eq!(err.kind, ErrorKind::InvalidInput);
        assert_eq!(err.message, crate::camera::CHANGED_ON_CAMERA);
        let detail = err.detail.unwrap();
        assert!(
            detail.contains("size 150000 listed, 150001 now"),
            "{detail}"
        );

        // Another name.
        state
            .lock()
            .unwrap()
            .objects
            .get_mut(&fake::DNG)
            .unwrap()
            .name = "IMG_0009.DNG".into();
        let err = camera.delete(&dng).await.unwrap_err();
        assert_eq!(err.message, crate::camera::CHANGED_ON_CAMERA);
        assert!(err.detail.unwrap().contains("name"));

        // Protected on the camera since it was listed.
        let (camera, state) = connect(State::camera()).await;
        let jpg = listed(&camera, fake::JPG).await;
        assert!(!jpg.protected);
        state
            .lock()
            .unwrap()
            .objects
            .get_mut(&fake::JPG)
            .unwrap()
            .protected = true;
        let err = camera.delete(&jpg).await.unwrap_err();
        assert_eq!(err.kind, ErrorKind::WriteProtected);
        assert_eq!(err.message, "This file is protected on the camera.");

        assert_eq!(deletes(&state), 0, "DeleteObject was never sent");
        assert!(state.lock().unwrap().objects.contains_key(&fake::JPG));
    }

    #[tokio::test]
    async fn cameras_without_delete_are_never_asked_to() {
        let (camera, state) = connect(State::camera().without_operation(DELETE_OBJECT)).await;
        let err = camera
            .delete(&entry(fake::JPG, "IMG_0001.JPG", 150_000))
            .await
            .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Unsupported);
        assert_eq!(
            err.message,
            "This camera doesn't allow deleting files over USB."
        );
        assert!(!log(&state).contains(&DELETE_OBJECT));
        assert!(!camera.details().await.unwrap().capabilities.can_delete);
    }

    #[tokio::test]
    async fn close_is_idempotent() {
        let (camera, state) = connect(State::camera()).await;
        camera.close().await.unwrap();
        camera.close().await.unwrap();
        let closes = log(&state).iter().filter(|op| **op == 0x1003).count();
        assert_eq!(closes, 1);
        assert_eq!(
            camera.details().await.unwrap_err().kind,
            ErrorKind::NotConnected
        );
        let err = camera.read_range(fake::JPG, 0, 10).await.unwrap_err();
        assert_eq!(err.kind, ErrorKind::NotConnected);
    }

    /// Files whose data phases end on a 64 KiB boundary (65,524 bytes plus the 12-byte
    /// header), next to ones that don't, on a camera that ends such a phase with a
    /// zero-length packet.
    #[tokio::test]
    async fn data_phases_that_end_on_a_64_kib_boundary() {
        const HEAD: u32 = 0x0200_0010;
        const NEAR: u32 = 0x0200_0011;
        const LONG: u32 = 0x0200_0012;
        let mut scripted = State::camera().with_usb_packets(512);
        scripted.objects.insert(
            HEAD,
            fake::FakeObject::file("IMG_0010.JPG", fake::pattern(65_524, 4)),
        );
        scripted.objects.insert(
            NEAR,
            fake::FakeObject::file("IMG_0011.JPG", fake::pattern(65_523, 5)),
        );
        // Its last 8 MiB window is 2,162,676 bytes: 33 x 64 KiB with the header.
        scripted.objects.insert(
            LONG,
            fake::FakeObject::file("MVI_0012.MOV", fake::pattern(10_551_284, 6)),
        );
        scripted.objects.get_mut(&fake::JPG).unwrap().thumb = Some(fake::pattern(65_524, 7));
        let (camera, state) = connect(scripted).await;

        for handle in [HEAD, NEAR] {
            let head = camera.read_range(handle, 0, 128 * 1024).await.unwrap();
            assert_eq!(head, data(&state, handle), "{handle:#x}");
        }
        let cancel = CancelToken::new();
        let (result, bytes) = fetch(&camera, LONG, 10_551_284, &cancel).await;
        assert_eq!(result.unwrap(), 10_551_284);
        assert!(bytes == data(&state, LONG));
        let thumb = camera.camera_thumbnail(fake::JPG).await.unwrap().unwrap();
        assert_eq!(thumb, fake::pattern(65_524, 7));
        // Nothing was left in the pipe.
        assert_eq!(camera.details().await.unwrap().storages.len(), 3);
    }

    #[tokio::test]
    async fn cameras_that_send_the_header_on_its_own() {
        // Every full 8 MiB window is then a payload of exactly 128 x 64 KiB.
        let mut scripted = State::camera().with_usb_packets(512);
        scripted.split_header = true;
        let len = 2 * download::WINDOW as usize + 100;
        scripted.objects.insert(
            0x0200_0020,
            fake::FakeObject::file("MVI_0020.MOV", fake::pattern(len, 8)),
        );
        let (camera, state) = connect(scripted).await;
        let (result, bytes) = fetch(&camera, 0x0200_0020, len as u64, &CancelToken::new()).await;
        assert_eq!(result.unwrap(), len as u64);
        assert!(bytes == data(&state, 0x0200_0020));
        assert!(camera.read_range(fake::JPG, 0, 65_536).await.is_ok());
    }

    #[tokio::test]
    async fn a_listing_of_16380_handles() {
        // 4 + 16,380 x 4 bytes of handles: a 65,536-byte data phase.
        let mut scripted = State::camera().with_usb_packets(512);
        let listed = scripted
            .objects
            .values()
            .filter(|o| o.storage == fake::INTERNAL)
            .count() as u32;
        for n in 0..(16_380 - listed) {
            scripted.objects.insert(
                0x0400_0000 + n,
                fake::FakeObject::file(&format!("F{n:05}.JPG"), Vec::new()),
            );
        }
        let (camera, _) = connect(scripted).await;
        let session = camera.session().unwrap();
        let source = SessionObjects {
            camera: &camera,
            session: &session,
        };
        let handles = walk::ObjectSource::handles(&source, fake::INTERNAL, 0)
            .await
            .unwrap();
        assert_eq!(handles.len(), 16_380);
        assert!(handles.contains(&fake::JPG));
    }

    /// A thumbnail asked for during a long windowed download is answered after the
    /// window in flight, not after the whole file.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_thumbnail_gets_its_turn_during_a_long_download() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        const BIG: u32 = 0x0200_0030;
        let len = 2 * download::WINDOW as usize + 1_000;
        let mut scripted = State::camera();
        scripted.read_delay = Some(Duration::from_millis(1));
        scripted.objects.insert(
            BIG,
            fake::FakeObject::file("MVI_0030.MOV", fake::pattern(len, 9)),
        );
        let (camera, _) = connect(scripted).await;
        let camera = Arc::new(camera);
        let windows = Arc::new(AtomicUsize::new(0));
        let download = {
            let (camera, windows) = (Arc::clone(&camera), Arc::clone(&windows));
            tokio::spawn(async move {
                let mut sink = |_: &[u8]| -> CoreResult<()> {
                    windows.fetch_add(1, Ordering::SeqCst);
                    Ok(())
                };
                camera
                    .download(BIG, len as u64, &mut sink, &CancelToken::new())
                    .await
            })
        };
        // Well inside the first window, which takes 128 reads. The request runs on a task
        // of its own, as the app's media requests do.
        tokio::time::sleep(Duration::from_millis(20)).await;
        let asked_after = windows.load(Ordering::SeqCst);
        // Asked before the last window starts, or the test would show nothing; a slow
        // machine may be into the second one already.
        assert!(asked_after < 2, "asked only after {asked_after} windows");
        let thumbnail = {
            let (camera, windows) = (Arc::clone(&camera), Arc::clone(&windows));
            tokio::spawn(async move {
                let thumb = camera.camera_thumbnail(fake::JPG).await;
                (thumb, windows.load(Ordering::SeqCst))
            })
        };
        let (thumb, windows_before) = thumbnail.await.unwrap();
        assert!(thumb.unwrap().is_some());
        assert_eq!(download.await.unwrap().unwrap(), len as u64);
        assert_eq!(windows.load(Ordering::SeqCst), 3);
        // Answered once the window in flight was done, not after the whole file.
        assert!(
            windows_before <= asked_after + 1,
            "asked after {asked_after} windows, the thumbnail waited for {windows_before} of 3"
        );
    }

    /// A file of 4 GiB or more on a camera without GetObjectPropValue: ObjectInfo's
    /// 32-bit size says 0xFFFFFFFF, and the download runs to the end of GetObject.
    #[tokio::test]
    async fn objects_without_an_exact_size() {
        const HUGE: u32 = 0x0200_0040;
        let mut scripted = State::camera();
        let mut huge = fake::FakeObject::file("MVI_0040.MOV", fake::pattern(90_000, 10));
        huge.reported_size = Some(u32::MAX);
        scripted.objects.insert(HUGE, huge);
        let (camera, state) = connect(scripted).await;
        let files = camera
            .list_files(fake::INTERNAL, &no_progress)
            .await
            .unwrap();
        let file = files.iter().find(|f| f.handle == HUGE).unwrap().clone();
        assert_eq!(file.exact_size(), None);
        let (result, bytes) = fetch(&camera, HUGE, file.size, &CancelToken::new()).await;
        assert_eq!(result.unwrap(), 90_000);
        assert_eq!(bytes, data(&state, HUGE));
        assert!(
            log(&state).contains(&GET_OBJECT),
            "one GetObject to the end"
        );

        // A Copy keeps what arrived; a read just past it comes back empty, so a Move
        // deletes the camera copy.
        let tmp = tempfile::tempdir().unwrap();
        let media = Arc::new(crate::media::MediaService::new(Arc::new(
            crate::cache::Cache::new(tmp.path().join("cache")).unwrap(),
        )));
        let camera: Arc<dyn Camera> = Arc::new(camera);
        for mode in [
            crate::model::TransferMode::Copy,
            crate::model::TransferMode::Move,
        ] {
            let outcome = crate::transfer::run_transfer(
                Arc::clone(&camera),
                Arc::clone(&media),
                vec![file.clone()],
                crate::model::TransferRequest {
                    handles: vec![HUGE],
                    mode,
                    destination_dir: tmp.path().join("out").to_string_lossy().into_owned(),
                    layout: crate::model::FolderLayout::Flat,
                    conflict: crate::model::ConflictPolicy::Rename,
                    ignore_free_space: false,
                },
                "job".into(),
                CancelToken::new(),
                Arc::new(|_| {}),
            )
            .await;
            assert!(
                outcome.failures.is_empty(),
                "{mode:?}: {:?}",
                outcome.failures
            );
            assert_eq!(outcome.copied + outcome.moved, 1);
        }
        assert!(!state.lock().unwrap().objects.contains_key(&HUGE));
    }

    #[tokio::test]
    async fn a_cancel_from_the_camera_fails_one_file_and_the_job_goes_on() {
        let mut scripted = State::camera();
        scripted.cancelled_by_camera.push(fake::DNG);
        let (camera, state) = connect(scripted).await;
        let files = camera
            .list_files(fake::INTERNAL, &no_progress)
            .await
            .unwrap();
        let files: Vec<CameraFile> = [fake::DNG, fake::JPG]
            .iter()
            .map(|h| files.iter().find(|f| f.handle == *h).unwrap().clone())
            .collect();
        let tmp = tempfile::tempdir().unwrap();
        let media = Arc::new(crate::media::MediaService::new(Arc::new(
            crate::cache::Cache::new(tmp.path().join("cache")).unwrap(),
        )));
        let outcome = crate::transfer::run_transfer(
            Arc::new(camera),
            media,
            files,
            crate::model::TransferRequest {
                handles: vec![fake::DNG, fake::JPG],
                mode: crate::model::TransferMode::Copy,
                destination_dir: tmp.path().join("out").to_string_lossy().into_owned(),
                layout: crate::model::FolderLayout::Flat,
                conflict: crate::model::ConflictPolicy::SkipIdentical,
                ignore_free_space: false,
            },
            "job".into(),
            CancelToken::new(),
            Arc::new(|_| {}),
        )
        .await;
        assert!(!outcome.cancelled, "the user didn't cancel anything");
        assert_eq!((outcome.failed, outcome.copied), (1, 1));
        assert_eq!(outcome.failures[0].handle, fake::DNG);
        assert_eq!(
            outcome.failures[0].message,
            "The camera cancelled the transfer."
        );
        assert_eq!(
            std::fs::read(tmp.path().join("out").join("IMG_0001.JPG")).unwrap(),
            data(&state, fake::JPG)
        );
    }

    #[tokio::test]
    async fn an_unplugged_camera_fails_fast() {
        let (camera, state) = connect(State::camera()).await;
        state.lock().unwrap().unplugged = true;
        let err = camera
            .list_files(fake::INTERNAL, &no_progress)
            .await
            .unwrap_err();
        assert!(err.is_disconnect());
        assert_eq!(err.message, "The camera was disconnected.");

        state.lock().unwrap().unplugged = false;
        let sent = log(&state).len();
        let err = camera.read_range(fake::JPG, 0, 10).await.unwrap_err();
        assert!(err.is_disconnect());
        assert_eq!(
            log(&state).len(),
            sent,
            "no USB traffic after the disconnect"
        );
        camera.close().await.unwrap();
        assert_eq!(
            camera.details().await.unwrap_err().kind,
            ErrorKind::NotConnected
        );
    }
}
