//! Finding cameras and opening them.

use std::collections::BTreeSet;
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use futures::{Stream, StreamExt};
use mtp_rs::ptp::PtpDevice;
use mtp_rs::{MtpDeviceInfo, UsbSpeed};
use tracing::{debug, warn};

use crate::camera::mock::{MockCamera, MockOptions};
use crate::camera::ptp::PtpCamera;
use crate::camera::{Camera, OpenOptions};
use crate::error::{CoreError, CoreResult, ErrorKind};
use crate::model::{CameraSummary, DEMO_CAMERA_ID};

/// Quiet time after a hotplug event before telling the app, so one plug-in (which can arrive as
/// several USB events) becomes one refresh.
const HOTPLUG_DEBOUNCE: Duration = Duration::from_millis(300);
/// How often to enumerate when the OS can't deliver hotplug events.
const POLL_INTERVAL: Duration = Duration::from_secs(2);

/// Connected PTP/MTP devices (USB enumeration only, no session), sorted by model name and
/// then id. Never includes the demo camera. Never fails because one device can't be
/// inspected; it is skipped instead.
pub fn list_cameras() -> CoreResult<Vec<CameraSummary>> {
    let devices = PtpDevice::list_devices().map_err(|err| {
        let mut core = CoreError::from(err);
        core.message = "Couldn't look for connected cameras.".to_string();
        core
    })?;
    let mut cameras: Vec<CameraSummary> = devices
        .iter()
        .map(|info| summary_for(&UsbListing::from(info)))
        .collect();
    sort_by_model(&mut cameras);
    Ok(cameras)
}

/// Summary for the built-in demo camera: the same one the connected demo camera reports.
pub fn demo_summary() -> CameraSummary {
    MockOptions::demo().summary()
}

/// Open a camera by `CameraSummary::id`. `"demo"` opens a `MockCamera` over
/// `opts.demo_dir` (filling it with generated demo photos first if empty).
pub async fn open_camera(id: &str, opts: &OpenOptions) -> CoreResult<Arc<dyn Camera>> {
    if id == DEMO_CAMERA_ID {
        let dir = opts.demo_dir.clone().ok_or_else(|| {
            CoreError::invalid_input("The demo camera needs a folder for its photos.")
        })?;
        let camera = run_blocking(move || MockCamera::open_demo(&dir)).await??;
        return Ok(Arc::new(camera));
    }
    let cameras = run_blocking(list_cameras).await??;
    let summary = find_camera(&cameras, id)?;
    let camera = PtpCamera::open(summary, opts).await?;
    Ok(Arc::new(camera))
}

/// Keeps the hotplug watcher alive; dropping it stops watching.
pub struct HotplugHandle {
    task: tokio::task::JoinHandle<()>,
}

impl Drop for HotplugHandle {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Call `on_change` (from a background thread/task) whenever a PTP/MTP device arrives or
/// leaves. Uses `mtp_rs::mtp::watch_devices()` and falls back to polling `list_cameras`
/// every 2 s when watching isn't available. Must be called inside a tokio runtime.
pub fn watch_cameras(on_change: Arc<dyn Fn() + Send + Sync>) -> CoreResult<HotplugHandle> {
    let runtime = tokio::runtime::Handle::try_current().map_err(|err| {
        CoreError::internal("Couldn't start watching for cameras.").with_detail(err.to_string())
    })?;
    let task = runtime.spawn(async move {
        match mtp_rs::mtp::watch_devices() {
            Ok(watch) => {
                debug!("watching USB hotplug events for cameras");
                notify_on_events(watch.map(|_| ()), HOTPLUG_DEBOUNCE, on_change.as_ref()).await;
                warn!("the USB hotplug stream ended; polling for cameras instead");
            }
            Err(err) => {
                warn!(error = %err, "USB hotplug events aren't available; polling instead");
            }
        }
        poll_for_changes(listed_ids, POLL_INTERVAL, on_change.as_ref()).await;
    });
    Ok(HotplugHandle { task })
}

/// Run blocking work (USB enumeration, external tools, file generation) off the async runtime.
pub(crate) async fn run_blocking<T, F>(work: F) -> CoreResult<T>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    tokio::task::spawn_blocking(work).await.map_err(|err| {
        CoreError::internal("A background task failed.").with_detail(err.to_string())
    })
}

/// The camera `original` again after a USB port reset made it re-enumerate, among `cameras`;
/// `before` is what was listed just before the reset.
///
/// With a serial number only a camera with that serial will do. Without one the same id (the
/// same port) wins, else a camera of the same model that wasn't listed before the reset, when
/// it is the only one. Anything else is `None` and the caller keeps looking: a second camera
/// of the same model on the bus must never be taken for this one.
pub(crate) fn find_same_camera(
    cameras: &[CameraSummary],
    original: &CameraSummary,
    before: &[CameraSummary],
) -> Option<CameraSummary> {
    let same_model = |c: &&CameraSummary| {
        c.vendor_id == original.vendor_id && c.product_id == original.product_id
    };
    if let Some(serial) = original.serial.as_deref() {
        return cameras
            .iter()
            .filter(same_model)
            .find(|c| c.serial.as_deref() == Some(serial))
            .cloned();
    }
    if let Some(found) = cameras
        .iter()
        .filter(same_model)
        .find(|c| c.id == original.id)
    {
        return Some(found.clone());
    }
    let mut arrived = cameras
        .iter()
        .filter(same_model)
        .filter(|c| !before.iter().any(|b| b.id == c.id));
    match (arrived.next(), arrived.next()) {
        (Some(only), None) => Some(only.clone()),
        _ => None,
    }
}

/// The listed camera with `id`.
fn find_camera(cameras: &[CameraSummary], id: &str) -> CoreResult<CameraSummary> {
    cameras.iter().find(|c| c.id == id).cloned().ok_or_else(|| {
        CoreError::new(ErrorKind::NotFound, "The camera was disconnected.")
            .with_detail(format!("No USB camera with id {id} is connected"))
    })
}

/// The `usb-<hex>` id parsed back to the `mtp-rs` location id.
pub(crate) fn location_from_id(id: &str) -> Option<u64> {
    let hex = id.strip_prefix("usb-")?;
    if hex.is_empty() || hex.len() > 16 {
        return None;
    }
    u64::from_str_radix(hex, 16).ok()
}

/// What enumeration says about one device. `MtpDeviceInfo` can't be built outside `mtp-rs`, so
/// the summary is built from this copy.
#[derive(Debug, Clone, PartialEq, Eq)]
struct UsbListing {
    vendor_id: u16,
    product_id: u16,
    manufacturer: Option<String>,
    product: Option<String>,
    serial: Option<String>,
    location_id: u64,
    speed: Option<UsbSpeed>,
}

impl From<&MtpDeviceInfo> for UsbListing {
    fn from(info: &MtpDeviceInfo) -> Self {
        Self {
            vendor_id: info.vendor_id,
            product_id: info.product_id,
            manufacturer: info.manufacturer.clone(),
            product: info.product.clone(),
            serial: info.serial_number.clone(),
            location_id: info.location_id,
            speed: info.speed,
        }
    }
}

/// Human description of a negotiated link, and whether it is slow enough to warn about.
fn speed_label(speed: UsbSpeed) -> Option<(&'static str, bool)> {
    match speed {
        UsbSpeed::Low => Some(("USB 1.0 (1.5 Mbit/s)", true)),
        UsbSpeed::Full => Some(("USB 1.1 (12 Mbit/s)", true)),
        UsbSpeed::High => Some(("USB 2.0 (480 Mbit/s)", false)),
        UsbSpeed::Super => Some(("USB 3.2 Gen 1 (5 Gbit/s)", false)),
        UsbSpeed::SuperPlus => Some(("USB 3.2 Gen 2 (10 Gbit/s)", false)),
        _ => None,
    }
}

/// The summary of one enumerated device. Without a USB product string the model is
/// "Camera (vvvv:pppp)" until `PtpCamera::open` reads the real one from DeviceInfo.
fn summary_for(listing: &UsbListing) -> CameraSummary {
    let text = |value: &Option<String>| {
        value
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    let model = text(&listing.product).unwrap_or_else(|| {
        format!(
            "Camera ({:04x}:{:04x})",
            listing.vendor_id, listing.product_id
        )
    });
    let speed = listing.speed.and_then(speed_label);
    CameraSummary {
        id: format!("usb-{:x}", listing.location_id),
        manufacturer: text(&listing.manufacturer),
        model,
        serial: text(&listing.serial),
        vendor_id: listing.vendor_id,
        product_id: listing.product_id,
        usb_speed: speed.map(|(label, _)| label.to_string()),
        slow_link: speed.is_some_and(|(_, slow)| slow),
        is_demo: false,
    }
}

/// By model name ignoring case, then by id, so the list keeps its order from one scan to the
/// next and two cameras of the same model stay apart.
fn sort_by_model(cameras: &mut [CameraSummary]) {
    cameras.sort_by_cached_key(|camera| (camera.model.to_lowercase(), camera.id.clone()));
}

async fn listed_ids() -> Option<BTreeSet<String>> {
    match run_blocking(list_cameras).await {
        Ok(Ok(cameras)) => Some(cameras.into_iter().map(|c| c.id).collect()),
        Ok(Err(err)) => {
            debug!(error = %err, detail = ?err.detail, "camera poll failed");
            None
        }
        Err(err) => {
            debug!(error = %err, "camera poll task failed");
            None
        }
    }
}

/// Call `on_change` once per burst of events, after `quiet` without another one.
async fn notify_on_events<S>(mut events: S, quiet: Duration, on_change: &(dyn Fn() + Send + Sync))
where
    S: Stream<Item = ()> + Unpin,
{
    while events.next().await.is_some() {
        loop {
            match tokio::time::timeout(quiet, events.next()).await {
                Ok(Some(())) => continue,
                Ok(None) => {
                    on_change();
                    return;
                }
                Err(_) => break,
            }
        }
        on_change();
    }
}

/// Enumerate every `interval` and call `on_change` when the set of camera ids changes. A failed
/// enumeration keeps the last known set rather than reporting every camera as gone.
async fn poll_for_changes<F, Fut>(
    mut list: F,
    interval: Duration,
    on_change: &(dyn Fn() + Send + Sync),
) where
    F: FnMut() -> Fut,
    Fut: Future<Output = Option<BTreeSet<String>>>,
{
    let mut known = list().await.unwrap_or_default();
    let mut ticker = tokio::time::interval(interval);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    ticker.tick().await;
    loop {
        ticker.tick().await;
        let Some(now) = list().await else {
            continue;
        };
        if now != known {
            known = now;
            on_change();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Mutex;

    use futures::channel::mpsc;

    use super::*;

    /// USB ids of a made-up camera for these tests.
    const VID: u16 = 0x1234;
    const PID: u16 = 0x5678;

    fn listing(vendor_id: u16, product_id: u16, product: Option<&str>) -> UsbListing {
        UsbListing {
            vendor_id,
            product_id,
            manufacturer: Some(" Camera Maker ".into()),
            product: product.map(str::to_string),
            serial: Some("00123456".into()),
            location_id: 0x0014_2000_ABCD,
            speed: Some(UsbSpeed::High),
        }
    }

    #[test]
    fn summaries_from_enumeration() {
        let camera = summary_for(&listing(VID, PID, Some(" Test Camera ")));
        assert_eq!(camera.id, "usb-142000abcd");
        assert_eq!(camera.model, "Test Camera");
        assert_eq!(camera.manufacturer.as_deref(), Some("Camera Maker"));
        assert_eq!(camera.serial.as_deref(), Some("00123456"));
        assert_eq!(camera.usb_speed.as_deref(), Some("USB 2.0 (480 Mbit/s)"));
        assert!(!camera.slow_link);
        assert!(!camera.is_demo);

        // Without a product string the ids stand in until the session reads DeviceInfo.
        let unnamed = summary_for(&listing(VID, PID, Some("  ")));
        assert_eq!(unnamed.model, "Camera (1234:5678)");

        let mut phone = listing(0x18d1, 0x4ee1, None);
        phone.speed = Some(UsbSpeed::Full);
        phone.serial = None;
        let phone = summary_for(&phone);
        assert_eq!(phone.model, "Camera (18d1:4ee1)");
        assert!(phone.slow_link);
        assert_eq!(phone.usb_speed.as_deref(), Some("USB 1.1 (12 Mbit/s)"));
        assert_eq!(phone.serial, None);

        let mut unknown_speed = listing(VID, PID, None);
        unknown_speed.speed = None;
        let unknown_speed = summary_for(&unknown_speed);
        assert_eq!(unknown_speed.usb_speed, None);
        assert!(!unknown_speed.slow_link);
    }

    #[test]
    fn speed_labels() {
        assert_eq!(
            speed_label(UsbSpeed::Low),
            Some(("USB 1.0 (1.5 Mbit/s)", true))
        );
        assert_eq!(
            speed_label(UsbSpeed::Super),
            Some(("USB 3.2 Gen 1 (5 Gbit/s)", false))
        );
        assert_eq!(
            speed_label(UsbSpeed::SuperPlus),
            Some(("USB 3.2 Gen 2 (10 Gbit/s)", false))
        );
    }

    #[test]
    fn cameras_sort_by_model_then_id() {
        let at = |location_id: u64, product: &str| {
            let mut device = listing(VID, PID, Some(product));
            device.location_id = location_id;
            summary_for(&device)
        };
        let mut cameras = vec![
            at(0x30, "Travel Zoom"),
            at(0x20, "Mirrorless"),
            at(0x50, "Phone"),
            at(0x10, "Mirrorless"),
            at(0x40, "action camera"),
        ];
        sort_by_model(&mut cameras);
        let order: Vec<(&str, &str)> = cameras
            .iter()
            .map(|c| (c.model.as_str(), c.id.as_str()))
            .collect();
        assert_eq!(
            order,
            vec![
                ("action camera", "usb-40"),
                ("Mirrorless", "usb-10"),
                ("Mirrorless", "usb-20"),
                ("Phone", "usb-50"),
                ("Travel Zoom", "usb-30"),
            ]
        );
    }

    #[test]
    fn demo_camera_summary() {
        let demo = demo_summary();
        assert_eq!(demo.id, "demo");
        assert_eq!(demo.model, "OpenPTP Demo Camera");
        assert!(demo.is_demo);
        assert_eq!((demo.vendor_id, demo.product_id), (0, 0));
        assert_eq!(demo, MockOptions::demo().summary());
    }

    #[tokio::test]
    async fn demo_needs_a_folder() {
        let err = open_camera("demo", &OpenOptions::default())
            .await
            .err()
            .unwrap();
        assert_eq!(err.kind, ErrorKind::InvalidInput);
    }

    #[test]
    fn ids_round_trip() {
        let summary = summary_for(&listing(VID, PID, None));
        assert_eq!(location_from_id(&summary.id), Some(0x0014_2000_ABCD));
        assert_eq!(location_from_id("usb-ffffffffffffffff"), Some(u64::MAX));
        assert_eq!(location_from_id("demo"), None);
        assert_eq!(location_from_id("usb-"), None);
        assert_eq!(location_from_id("usb-xyz"), None);
        assert_eq!(location_from_id("usb-10000000000000000"), None);
    }

    #[test]
    fn finding_a_camera() {
        let cameras = vec![summary_for(&listing(VID, PID, Some("Test Camera")))];
        assert_eq!(
            find_camera(&cameras, "usb-142000abcd").unwrap().model,
            "Test Camera"
        );
        let err = find_camera(&cameras, "usb-1").unwrap_err();
        assert_eq!(err.kind, ErrorKind::NotFound);
        assert_eq!(err.message, "The camera was disconnected.");
    }

    #[test]
    fn refinding_after_reenumeration() {
        let original = summary_for(&listing(VID, PID, None));
        let at = |location_id: u64, serial: Option<&str>| {
            let mut device = listing(VID, PID, None);
            device.location_id = location_id;
            device.serial = serial.map(str::to_string);
            summary_for(&device)
        };
        // A second body of the same model, plugged in all along.
        let other = at(0x55, Some("OTHER"));
        let before = vec![original.clone(), other.clone()];

        // Same serial wins even on a different port.
        let moved = at(0x99, Some("00123456"));
        assert_eq!(
            find_same_camera(&[other.clone(), moved.clone()], &original, &before)
                .unwrap()
                .id,
            "usb-99"
        );
        // While the camera is still away, the other body is never taken for it: the caller
        // keeps polling until it is back.
        assert_eq!(
            find_same_camera(std::slice::from_ref(&other), &original, &before),
            None
        );

        // Without serial numbers: the same port first.
        let mut no_serial = original.clone();
        no_serial.serial = None;
        let other = at(0x55, None);
        let before = vec![no_serial.clone(), other.clone()];
        assert_eq!(
            find_same_camera(&[other.clone(), no_serial.clone()], &no_serial, &before)
                .unwrap()
                .id,
            original.id
        );
        // Else the one camera of the model that arrived since the reset.
        let arrived = at(0x99, None);
        assert_eq!(
            find_same_camera(&[other.clone(), arrived.clone()], &no_serial, &before)
                .unwrap()
                .id,
            "usb-99"
        );
        // Not one that was there before, and no guessing between two newcomers.
        assert_eq!(
            find_same_camera(std::slice::from_ref(&other), &no_serial, &before),
            None
        );
        assert_eq!(
            find_same_camera(&[at(0x98, None), arrived], &no_serial, &before),
            None
        );

        let phone = vec![summary_for(&listing(0x18d1, 0x4ee1, None))];
        assert_eq!(find_same_camera(&phone, &original, &[]), None);
    }

    #[tokio::test(start_paused = true)]
    async fn hotplug_bursts_are_debounced() {
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&calls);
        let on_change = move || {
            counter.fetch_add(1, Ordering::SeqCst);
        };
        let (tx, rx) = mpsc::unbounded::<()>();
        let task = tokio::spawn(async move {
            notify_on_events(rx, HOTPLUG_DEBOUNCE, &on_change).await;
        });

        // Three events close together: one notification.
        for _ in 0..3 {
            tx.unbounded_send(()).unwrap();
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        tokio::time::sleep(Duration::from_millis(400)).await;
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        // A later event is its own burst.
        tx.unbounded_send(()).unwrap();
        tokio::time::sleep(Duration::from_millis(400)).await;
        assert_eq!(calls.load(Ordering::SeqCst), 2);

        // The stream ending mid-burst still reports the change, then stops.
        tx.unbounded_send(()).unwrap();
        drop(tx);
        task.await.unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 3);
    }

    #[tokio::test(start_paused = true)]
    async fn polling_reports_changes_only() {
        let set = |ids: &[&str]| Some(ids.iter().map(|s| s.to_string()).collect::<BTreeSet<_>>());
        let answers = Arc::new(Mutex::new(VecDeque::from(vec![
            set(&["usb-1"]),
            set(&["usb-1"]),
            None,
            set(&["usb-1", "usb-2"]),
            set(&["usb-1", "usb-2"]),
            set(&[]),
        ])));
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&calls);
        let on_change = move || {
            counter.fetch_add(1, Ordering::SeqCst);
        };
        let source = Arc::clone(&answers);
        let task = tokio::spawn(async move {
            let list = move || {
                let next = source
                    .lock()
                    .unwrap()
                    .pop_front()
                    .unwrap_or_else(|| set(&[]));
                async move { next }
            };
            poll_for_changes(list, POLL_INTERVAL, &on_change).await;
        });
        tokio::time::sleep(POLL_INTERVAL * 6 + Duration::from_millis(100)).await;
        task.abort();
        // usb-2 arriving, then everything leaving. The failed poll changes nothing.
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert!(answers.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn dropping_the_handle_stops_the_watcher() {
        let handle = HotplugHandle {
            task: tokio::spawn(std::future::pending::<()>()),
        };
        let abort = handle.task.abort_handle();
        drop(handle);
        for _ in 0..100 {
            if abort.is_finished() {
                break;
            }
            tokio::task::yield_now().await;
        }
        assert!(abort.is_finished());
    }

    #[test]
    fn watching_needs_a_runtime() {
        let err = watch_cameras(Arc::new(|| {})).err().unwrap();
        assert_eq!(err.kind, ErrorKind::Internal);
    }
}
