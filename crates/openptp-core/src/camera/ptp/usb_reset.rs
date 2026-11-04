//! Last-resort recovery: a real USB port reset, which makes the camera re-enumerate. Used when a
//! session can't be opened even after `mtp-rs` drained a dead process's leftover data phase and
//! the camera refused the Still Image class reset (some cameras, such as the Ricoh GR IV, answer
//! that with a pipe error).
//!
//! Finding the camera's device among nusb's listing also tells a release where it is on the
//! bus ([`release_target`]).

use nusb::MaybeFuture;

use crate::camera::release::ReleaseTarget;

/// Which device to reset. `location_id` is the `mtp-rs` location (see [`topology_location_id`]).
#[derive(Debug, Clone)]
pub(crate) struct ResetTarget {
    pub location_id: u64,
    pub vendor_id: u16,
    pub product_id: u16,
    pub serial: Option<String>,
}

/// One USB device as the reset sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Candidate {
    pub location_id: u64,
    pub vendor_id: u16,
    pub product_id: u16,
    pub serial: Option<String>,
}

/// `mtp-rs` derives `MtpDeviceInfo::location_id` as FNV-1a 64 over the bus id, a 0xFF separator
/// and the port chain. Recomputing it here finds the same device among nusb's listing.
pub(crate) fn topology_location_id(bus_id: &str, port_chain: &[u8]) -> u64 {
    const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const FNV_PRIME: u64 = 0x0100_0000_01b3;
    let mut hash = FNV_OFFSET;
    for byte in bus_id.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(FNV_PRIME);
    }
    hash ^= 0xFF;
    hash = hash.wrapping_mul(FNV_PRIME);
    for byte in port_chain {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(FNV_PRIME);
    }
    hash
}

/// The index of the device to reset: same port first, then same serial, then the only device
/// with the right vendor and product ids. Never guesses between two identical cameras.
pub(crate) fn choose(candidates: &[Candidate], target: &ResetTarget) -> Option<usize> {
    let same_model =
        |c: &Candidate| c.vendor_id == target.vendor_id && c.product_id == target.product_id;
    if let Some(i) = candidates
        .iter()
        .position(|c| same_model(c) && c.location_id == target.location_id)
    {
        return Some(i);
    }
    if let Some(serial) = target.serial.as_deref() {
        if let Some(i) = candidates
            .iter()
            .position(|c| same_model(c) && c.serial.as_deref() == Some(serial))
        {
            return Some(i);
        }
    }
    let mut models = candidates.iter().enumerate().filter(|(_, c)| same_model(c));
    match (models.next(), models.next()) {
        (Some((i, _)), None) => Some(i),
        _ => None,
    }
}

/// The camera `target` names as a release target: its ids and serial, plus where it is on
/// the bus (Linux bus and device number, macOS IOKit location) when it is found the same way
/// a reset finds it. Blocking; run it off the async runtime.
pub(crate) fn release_target(target: &ResetTarget) -> ReleaseTarget {
    let mut release =
        ReleaseTarget::for_model(target.vendor_id, target.product_id, target.serial.clone());
    let devices: Vec<nusb::DeviceInfo> = match nusb::list_devices().wait() {
        Ok(devices) => devices.collect(),
        Err(err) => {
            tracing::debug!(%err, "couldn't list USB devices to find the camera's place");
            return release;
        }
    };
    let candidates: Vec<Candidate> = devices.iter().map(candidate).collect();
    if let Some(index) = choose(&candidates, target) {
        fill_place(&devices[index], &mut release);
    }
    release
}

#[cfg(target_os = "linux")]
fn fill_place(info: &nusb::DeviceInfo, release: &mut ReleaseTarget) {
    release.bus_device = Some((u32::from(info.busnum()), u32::from(info.device_address())));
}

#[cfg(target_os = "macos")]
fn fill_place(info: &nusb::DeviceInfo, release: &mut ReleaseTarget) {
    release.io_location = Some(info.location_id());
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn fill_place(_info: &nusb::DeviceInfo, _release: &mut ReleaseTarget) {}

/// Reset the camera's USB port. Blocking; run it off the async runtime. The caller must have
/// dropped its own handles first: macOS refuses a reset while an interface is claimed.
pub(crate) fn reset_port(target: &ResetTarget) -> Result<(), String> {
    let devices: Vec<nusb::DeviceInfo> = nusb::list_devices()
        .wait()
        .map_err(|e| format!("couldn't list USB devices: {e}"))?
        .collect();
    let candidates: Vec<Candidate> = devices.iter().map(candidate).collect();
    let index = choose(&candidates, target)
        .ok_or_else(|| "the camera wasn't found on the USB bus".to_string())?;
    let device = devices[index]
        .open()
        .wait()
        .map_err(|e| format!("couldn't open the USB device: {e}"))?;
    device
        .reset()
        .wait()
        .map_err(|e| format!("the USB port reset failed: {e}"))
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
fn candidate(info: &nusb::DeviceInfo) -> Candidate {
    Candidate {
        location_id: topology_location_id(info.bus_id(), info.port_chain()),
        vendor_id: info.vendor_id(),
        product_id: info.product_id(),
        serial: info.serial_number().map(str::to_string),
    }
}

/// Without topology information only the serial and the ids can match.
#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
fn candidate(info: &nusb::DeviceInfo) -> Candidate {
    Candidate {
        location_id: u64::MAX,
        vendor_id: info.vendor_id(),
        product_id: info.product_id(),
        serial: info.serial_number().map(str::to_string),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// FNV-1a 64 written out independently, byte by byte, as the reference.
    fn reference(bytes: &[u8]) -> u64 {
        bytes.iter().fold(0xcbf2_9ce4_8422_2325u64, |hash, b| {
            (hash ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3)
        })
    }

    #[test]
    fn location_hash_matches_fnv1a_over_bus_separator_and_ports() {
        assert_eq!(topology_location_id("", &[]), reference(&[0xFF]));
        assert_eq!(
            topology_location_id("1", &[2, 3]),
            reference(&[b'1', 0xFF, 2, 3])
        );
        // The separator keeps bus "1" + ports [2, 3] apart from bus "12" + port [3].
        assert_ne!(
            topology_location_id("1", &[2, 3]),
            topology_location_id("12", &[3])
        );
        // Known FNV-1a 64 vector: the empty input hashes to the offset basis.
        assert_eq!(reference(&[]), 0xcbf2_9ce4_8422_2325);
        assert_eq!(reference(b"a"), 0xaf63_dc4c_8601_ec8c);
    }

    fn cam(location_id: u64, serial: Option<&str>) -> Candidate {
        Candidate {
            location_id,
            vendor_id: 0x1234,
            product_id: 0x5678,
            serial: serial.map(str::to_string),
        }
    }

    fn target(location_id: u64, serial: Option<&str>) -> ResetTarget {
        ResetTarget {
            location_id,
            vendor_id: 0x1234,
            product_id: 0x5678,
            serial: serial.map(str::to_string),
        }
    }

    #[test]
    fn picks_the_same_port_then_serial_then_a_unique_model() {
        let mouse = Candidate {
            location_id: 7,
            vendor_id: 0x046d,
            product_id: 0xc077,
            serial: None,
        };
        let devices = vec![mouse.clone(), cam(1, Some("A")), cam(2, Some("B"))];
        assert_eq!(choose(&devices, &target(2, Some("A"))), Some(2));
        assert_eq!(choose(&devices, &target(9, Some("A"))), Some(1));
        // Two identical cameras and nothing to tell them apart: don't reset either.
        assert_eq!(choose(&devices, &target(9, None)), None);
        assert_eq!(
            choose(&[mouse.clone(), cam(5, None)], &target(9, None)),
            Some(1)
        );
        assert_eq!(choose(&[mouse], &target(9, None)), None);
    }
}
