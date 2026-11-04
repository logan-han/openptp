//! Finding cameras and opening them.

use std::sync::Arc;

use crate::camera::{Camera, OpenOptions};
use crate::error::CoreResult;
use crate::model::CameraSummary;

/// USB vendor id of Ricoh Imaging (GR III, GR IIIx, GR IV, Pentax bodies).
pub const RICOH_IMAGING_VID: u16 = 0x25fb;
/// (vendor, product) pairs we know and test against.
pub const KNOWN_MODELS: &[(u16, u16, &str)] = &[
    (0x25fb, 0x210f, "RICOH GR III"),
    (0x25fb, 0x2115, "RICOH GR IIIx"),
    (0x25fb, 0x2123, "RICOH GR IV"),
];

/// Connected PTP/MTP devices (USB enumeration only, no session). Never includes the demo
/// camera. Never fails because one device can't be inspected; it is skipped instead.
pub fn list_cameras() -> CoreResult<Vec<CameraSummary>> {
    todo!("camera-ptp agent")
}

/// Summary for the built-in demo camera.
pub fn demo_summary() -> CameraSummary {
    todo!("camera-ptp agent")
}

/// Open a camera by `CameraSummary::id`. `"demo"` opens a `MockCamera` over
/// `opts.demo_dir` (filling it with generated demo photos first if empty).
pub async fn open_camera(id: &str, opts: &OpenOptions) -> CoreResult<Arc<dyn Camera>> {
    let _ = (id, opts);
    todo!("camera-ptp agent")
}

/// Keeps the hotplug watcher alive; dropping it stops watching.
pub struct HotplugHandle {
    _private: (),
}

/// Call `on_change` (from a background thread/task) whenever a PTP/MTP device arrives or
/// leaves. Uses `mtp_rs::mtp::watch_devices()` and falls back to polling `list_cameras`
/// every 2 s when watching isn't available. Must be called inside a tokio runtime.
pub fn watch_cameras(on_change: Arc<dyn Fn() + Send + Sync>) -> CoreResult<HotplugHandle> {
    let _ = on_change;
    todo!("camera-ptp agent")
}
