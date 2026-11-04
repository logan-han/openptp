//! Freeing a camera that the operating system grabbed first.
//!
//! macOS: `ptpcamerad` (Image Capture / Photos) claims every Still Image device on plug-in.
//! It runs as the user, so it can be stopped without admin rights, but launchd relaunches it
//! about a second later; the caller must open the device straight after `release_system_hold`
//! and retry a few times. The IORegistry key `UsbExclusiveOwner` names the holder.
//!
//! Linux: gvfs (`gvfsd-gphoto2`, `gvfsd-mtp`) or KDE's KIO workers may hold the device after
//! the file manager mounted it. Unmount with `gio mount -u` or stop those daemons.

use crate::error::CoreResult;
use crate::model::ReleaseReport;

/// Best effort: name of the process holding the USB device, e.g. "ptpcamerad (pid 523)".
/// macOS reads `UsbExclusiveOwner` via `ioreg`; Linux checks for gvfs/KIO processes.
pub fn exclusive_owner(vendor_id: u16, product_id: u16) -> Option<String> {
    let _ = (vendor_id, product_id);
    todo!("camera-ptp agent")
}

/// Stop whatever system service holds cameras. Never needs root. Reports what it did.
pub fn release_system_hold() -> CoreResult<ReleaseReport> {
    todo!("camera-ptp agent")
}

/// Copy-paste remediation for Linux permission errors (udev rule + reload commands).
pub fn linux_permission_help(vendor_id: u16) -> String {
    let _ = vendor_id;
    todo!("camera-ptp agent")
}
