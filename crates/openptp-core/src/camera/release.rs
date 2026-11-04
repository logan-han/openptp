//! Freeing a camera that the operating system grabbed first.
//!
//! macOS: `ptpcamerad` (Image Capture / Photos) claims every Still Image device on plug-in.
//! It runs as the user, so it can be stopped without admin rights, but launchd relaunches it
//! about a second later; the caller must open the device straight after `release_system_hold`
//! and retry a few times. The IORegistry key `UsbExclusiveOwner` names the holder.
//!
//! Linux: gvfs (`gvfsd-gphoto2`, `gvfsd-mtp`) or KDE's KIO workers may hold the device after
//! the file manager mounted it. Unmount with `gio mount -u` or stop those daemons.
//!
//! Everything here shells out to standard system tools; a missing tool is reported in the
//! release report, never treated as an error. Parsing lives in pure functions with tests.

use std::collections::BTreeSet;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use tracing::debug;

use crate::error::CoreResult;
use crate::model::ReleaseReport;

const QUICK_TOOL_TIMEOUT: Duration = Duration::from_secs(3);
const IOREG_TIMEOUT: Duration = Duration::from_secs(5);
const GIO_LIST_TIMEOUT: Duration = Duration::from_secs(5);
const GIO_UNMOUNT_TIMEOUT: Duration = Duration::from_secs(10);

/// Best effort: name of the process holding the USB device, e.g. "ptpcamerad (pid 523)".
/// macOS reads `UsbExclusiveOwner` via `ioreg`; Linux checks for gvfs/KIO processes.
pub fn exclusive_owner(vendor_id: u16, product_id: u16) -> Option<String> {
    if cfg!(target_os = "macos") {
        macos_exclusive_owner(vendor_id, product_id)
    } else if cfg!(target_os = "linux") {
        linux_exclusive_owner(vendor_id, product_id)
    } else {
        None
    }
}

/// Stop whatever system service holds cameras. Never needs root. Reports what it did.
pub fn release_system_hold() -> CoreResult<ReleaseReport> {
    let report = if cfg!(target_os = "macos") {
        macos_release()
    } else if cfg!(target_os = "linux") {
        linux_release()
    } else {
        ReleaseReport {
            actions: vec!["Nothing holds cameras on this system.".to_string()],
            released: false,
        }
    };
    debug!(released = report.released, actions = ?report.actions, "released the camera hold");
    Ok(report)
}

/// Copy-paste remediation for Linux permission errors (udev rule + reload commands).
pub fn linux_permission_help(vendor_id: u16) -> String {
    let vid = format!("{vendor_id:04x}");
    // The device-node conditions of packaging/linux/60-openptp-camera.rules, but matching
    // this camera's vendor, so it also covers a camera that the packaged rules miss.
    let rule = format!(
        "SUBSYSTEM==\"usb\", ENV{{DEVTYPE}}==\"usb_device\", \
         ATTR{{idVendor}}==\"{vid}\", TAG+=\"uaccess\""
    );
    format!(
        "Linux only lets your user open a USB camera when a udev rule allows it. The OpenPTP .deb \
         and .rpm packages install one for standard PTP and MTP cameras. For other installs, or a \
         camera that rule doesn't cover, add a rule for this camera's maker (USB vendor {vid}) \
         by running:\n\n\
         echo '{rule}' | sudo tee /etc/udev/rules.d/60-openptp-camera-{vid}.rules\n\
         sudo udevadm control --reload-rules\n\n\
         Then unplug the camera and plug it back in."
    )
}

// ---------------------------------------------------------------------------------------------
// Running tools
// ---------------------------------------------------------------------------------------------

struct ToolOutput {
    status: ExitStatus,
    stdout: String,
    stderr: String,
}

impl ToolOutput {
    fn code(&self) -> Option<i32> {
        self.status.code()
    }

    /// The first line of stderr, for reports.
    fn reason(&self) -> String {
        let line = self.stderr.lines().map(str::trim).find(|l| !l.is_empty());
        match (line, self.code()) {
            (Some(line), _) => line.to_string(),
            (None, Some(code)) => format!("exit status {code}"),
            (None, None) => "stopped by a signal".to_string(),
        }
    }
}

/// Run `program` and collect its output, killing it after `timeout`.
fn run_tool(program: &str, args: &[&str], timeout: Duration) -> io::Result<ToolOutput> {
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    // Read both pipes while waiting: `ioreg -l` prints far more than a pipe buffer holds.
    let stdout = child.stdout.take().map(read_in_background);
    let stderr = child.stderr.take().map(read_in_background);
    let deadline = Instant::now() + timeout;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                format!("{program} didn't finish within {} s", timeout.as_secs()),
            ));
        }
        thread::sleep(Duration::from_millis(10));
    };
    let collect = |reader: Option<thread::JoinHandle<Vec<u8>>>| {
        reader
            .and_then(|handle| handle.join().ok())
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
            .unwrap_or_default()
    };
    Ok(ToolOutput {
        status,
        stdout: collect(stdout),
        stderr: collect(stderr),
    })
}

fn read_in_background(mut pipe: impl Read + Send + 'static) -> thread::JoinHandle<Vec<u8>> {
    thread::spawn(move || {
        let mut buffer = Vec::new();
        let _ = pipe.read_to_end(&mut buffer);
        buffer
    })
}

/// A tool failing to start, in words: "pgrep isn't installed" or the OS error.
fn spawn_failure(program: &str, err: &io::Error) -> String {
    let name = Path::new(program)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(program);
    if err.kind() == io::ErrorKind::NotFound {
        format!("{name} isn't installed")
    } else {
        format!("{name} couldn't run ({err})")
    }
}

fn current_uid() -> Option<u32> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if let Ok(meta) = std::fs::metadata("/proc/self") {
            return Some(meta.uid());
        }
    }
    let out = run_tool("/usr/bin/id", &["-u"], QUICK_TOOL_TIMEOUT).ok()?;
    out.status
        .success()
        .then(|| out.stdout.trim().parse().ok())
        .flatten()
}

/// Whole-number pids, one per line, as `pgrep` prints them.
fn parse_pids(text: &str) -> Vec<u32> {
    text.lines()
        .filter_map(|line| line.trim().parse().ok())
        .collect()
}

/// Stop one process by pid. `signal` is passed to `kill` ("-9" or "-TERM").
fn kill_pid(pid: u32, signal: &str) -> Result<(), String> {
    let pid = pid.to_string();
    // macOS keeps its tools at fixed paths; Linux distributions differ, so use PATH there.
    let program = if cfg!(target_os = "macos") {
        "/bin/kill"
    } else {
        "kill"
    };
    match run_tool(program, &[signal, &pid], QUICK_TOOL_TIMEOUT) {
        Ok(out) if out.status.success() => Ok(()),
        Ok(out) => Err(out.reason()),
        Err(err) => Err(spawn_failure("kill", &err)),
    }
}

// ---------------------------------------------------------------------------------------------
// macOS
// ---------------------------------------------------------------------------------------------

/// Image Capture's camera daemon, and its name before macOS 10.15.
const MACOS_HOLDERS: [(&str, bool); 2] = [("ptpcamerad", true), ("PTPCamera", false)];

fn macos_release() -> ReleaseReport {
    let mut report = ReleaseReport::default();
    let uid = current_uid();
    for (name, mention_absence) in MACOS_HOLDERS {
        stop_macos_process(name, uid, mention_absence, &mut report);
    }
    report
}

/// `pgrep -x` then `kill -9` each pid (this user's only), falling back to `killall -9`.
fn stop_macos_process(
    name: &str,
    uid: Option<u32>,
    mention_absence: bool,
    report: &mut ReleaseReport,
) {
    let uid_text = uid.map(|u| u.to_string());
    let mut args = vec!["-x"];
    if let Some(uid) = uid_text.as_deref() {
        args.extend(["-U", uid]);
    }
    args.push(name);
    match run_tool("/usr/bin/pgrep", &args, QUICK_TOOL_TIMEOUT) {
        Ok(out) if out.status.success() => {
            let pids = parse_pids(&out.stdout);
            if pids.is_empty() && mention_absence {
                report.actions.push(format!("{name} wasn't running."));
            }
            for pid in pids {
                match kill_pid(pid, "-9") {
                    Ok(()) => {
                        report.actions.push(format!("Stopped {name} (pid {pid})."));
                        report.released = true;
                    }
                    Err(reason) => {
                        report
                            .actions
                            .push(format!("Couldn't stop {name} (pid {pid}): {reason}."));
                    }
                }
            }
        }
        // pgrep exits with 1 when nothing matched.
        Ok(out) if out.code() == Some(1) => {
            if mention_absence {
                report.actions.push(format!("{name} wasn't running."));
            }
        }
        other => {
            let why = match other {
                Ok(out) => out.reason(),
                Err(err) => spawn_failure("pgrep", &err),
            };
            debug!(name, why = %why, "pgrep failed; trying killall");
            killall_fallback(name, mention_absence, report);
        }
    }
}

fn killall_fallback(name: &str, mention_absence: bool, report: &mut ReleaseReport) {
    match run_tool("/usr/bin/killall", &["-9", name], QUICK_TOOL_TIMEOUT) {
        Ok(out) if out.status.success() => {
            report.actions.push(format!("Stopped {name}."));
            report.released = true;
        }
        // killall exits with 1 when no process matched.
        Ok(out) if out.code() == Some(1) => {
            if mention_absence {
                report.actions.push(format!("{name} wasn't running."));
            }
        }
        Ok(out) => report
            .actions
            .push(format!("Couldn't stop {name}: {}.", out.reason())),
        Err(err) => {
            report.actions.push(format!(
                "Couldn't stop {name}: {}.",
                spawn_failure("killall", &err)
            ));
        }
    }
}

fn macos_exclusive_owner(vendor_id: u16, product_id: u16) -> Option<String> {
    // The USB plane names device-level owners; the service plane also has the interfaces,
    // which is where a claimed Still Image interface records its owner.
    let planes: [&[&str]; 2] = [
        &["-p", "IOUSB", "-l", "-w", "0"],
        &["-r", "-c", "IOUSBHostInterface", "-l", "-w", "0"],
    ];
    let mut fallback = None;
    for args in planes {
        let out = match run_tool("/usr/sbin/ioreg", args, IOREG_TIMEOUT) {
            Ok(out) if out.status.success() => out,
            Ok(out) => {
                debug!(reason = %out.reason(), "ioreg failed");
                continue;
            }
            Err(err) => {
                debug!(error = %err, "ioreg couldn't run");
                return fallback;
            }
        };
        match owner_from_ioreg(&out.stdout, vendor_id, product_id) {
            Some(Owner {
                text,
                process: true,
            }) => return Some(text),
            Some(owner) => fallback = fallback.or(Some(owner.text)),
            None => {}
        }
    }
    fallback
}

/// One `+-o` node of an `ioreg -l` dump and its properties.
#[derive(Debug, Default)]
struct IoregNode {
    class: String,
    props: Vec<(String, String)>,
}

impl IoregNode {
    fn prop(&self, key: &str) -> Option<&str> {
        self.props
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }
}

fn parse_ioreg(text: &str) -> Vec<IoregNode> {
    let mut nodes: Vec<IoregNode> = Vec::new();
    for line in text.lines() {
        let body = line.trim_start_matches([' ', '|']);
        if let Some(rest) = body.strip_prefix("+-o ") {
            let class = rest
                .split_once("<class ")
                .and_then(|(_, tail)| tail.split([',', '>']).next())
                .unwrap_or_default()
                .trim()
                .to_string();
            nodes.push(IoregNode {
                class,
                props: Vec::new(),
            });
        } else if let Some(rest) = body.strip_prefix('"') {
            if let (Some((key, value)), Some(node)) = (rest.split_once("\" = "), nodes.last_mut()) {
                node.props.push((key.to_string(), value.trim().to_string()));
            }
        }
    }
    nodes
}

fn ioreg_int(value: &str) -> Option<u64> {
    match value.strip_prefix("0x") {
        Some(hex) => u64::from_str_radix(hex, 16).ok(),
        None => value.parse().ok(),
    }
}

fn unquote(value: &str) -> &str {
    value
        .strip_prefix('"')
        .and_then(|v| v.strip_suffix('"'))
        .unwrap_or(value)
}

#[derive(Debug, PartialEq, Eq)]
struct Owner {
    text: String,
    /// A user process (from "pid N, name"), as opposed to a kernel driver.
    process: bool,
}

/// The holder of the device or interface with these ids in one `ioreg -l` dump. A user process
/// wins over a driver; a driver only counts when it holds an interface, because a device-level
/// driver (a hub, the composite driver) doesn't stop OpenPTP claiming the camera's interface.
fn owner_from_ioreg(text: &str, vendor_id: u16, product_id: u16) -> Option<Owner> {
    let mut driver = None;
    for node in parse_ioreg(text) {
        let matches = node.prop("idVendor").and_then(ioreg_int) == Some(u64::from(vendor_id))
            && node.prop("idProduct").and_then(ioreg_int) == Some(u64::from(product_id));
        if !matches {
            continue;
        }
        let Some(raw) = node.prop("UsbExclusiveOwner").map(unquote) else {
            continue;
        };
        if let Some(process) = format_process_owner(raw) {
            return Some(Owner {
                text: process,
                process: true,
            });
        }
        if node.class == "IOUSBHostInterface" && driver.is_none() {
            driver = Some(Owner {
                text: raw.to_string(),
                process: false,
            });
        }
    }
    driver
}

/// "pid 523, ptpcamerad" as "ptpcamerad (pid 523)".
fn format_process_owner(raw: &str) -> Option<String> {
    let (pid, name) = raw.strip_prefix("pid ")?.split_once(',')?;
    let pid: u32 = pid.trim().parse().ok()?;
    let name = name.trim();
    (!name.is_empty()).then(|| format!("{name} (pid {pid})"))
}

// ---------------------------------------------------------------------------------------------
// Linux
// ---------------------------------------------------------------------------------------------

/// gvfs backends that open cameras for the GNOME file manager.
const GVFS_DAEMONS: [&str; 2] = ["gvfsd-gphoto2", "gvfsd-mtp"];

fn linux_release() -> ReleaseReport {
    let mut report = ReleaseReport::default();
    unmount_gio_cameras(&mut report);
    stop_gvfs_daemons(&mut report);
    if report.actions.is_empty() {
        report
            .actions
            .push("No file manager had the camera mounted.".to_string());
    }
    report
}

fn unmount_gio_cameras(report: &mut ReleaseReport) {
    let listing = match run_tool("gio", &["mount", "-l"], GIO_LIST_TIMEOUT) {
        Ok(out) if out.status.success() => out.stdout,
        Ok(out) => {
            report.actions.push(format!(
                "Couldn't list file manager mounts: {}.",
                out.reason()
            ));
            return;
        }
        Err(err) => {
            report.actions.push(format!(
                "Couldn't check file manager mounts: {}.",
                spawn_failure("gio", &err)
            ));
            return;
        }
    };
    for mount in camera_mounts(&listing) {
        match run_tool("gio", &["mount", "-u", &mount.uri], GIO_UNMOUNT_TIMEOUT) {
            Ok(out) if out.status.success() => {
                report
                    .actions
                    .push(format!("Unmounted {} ({}).", mount.name, mount.uri));
                report.released = true;
            }
            Ok(out) => report.actions.push(format!(
                "Couldn't unmount {} ({}): {}.",
                mount.name,
                mount.uri,
                out.reason()
            )),
            Err(err) => report.actions.push(format!(
                "Couldn't unmount {}: {}.",
                mount.name,
                spawn_failure("gio", &err)
            )),
        }
    }
}

fn stop_gvfs_daemons(report: &mut ReleaseReport) {
    let Some(uid) = current_uid() else {
        return;
    };
    for process in list_processes() {
        if process.uid != Some(uid) || !GVFS_DAEMONS.contains(&process.comm.as_str()) {
            continue;
        }
        // Unmounting usually ends the backend already; a vanished process isn't news.
        if kill_pid(process.pid, "-TERM").is_ok() {
            report
                .actions
                .push(format!("Stopped {} (pid {}).", process.comm, process.pid));
            report.released = true;
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct GioMount {
    name: String,
    uri: String,
}

/// gphoto2:// and mtp:// mounts from `gio mount -l`, e.g.
/// `Mount(0): <camera name> -> gphoto2://%5Busb%3A001%2C007%5D/`. Each URI once.
fn camera_mounts(listing: &str) -> Vec<GioMount> {
    let mut seen = BTreeSet::new();
    let mut mounts = Vec::new();
    for line in listing.lines() {
        let line = line.trim();
        let Some(rest) = line.strip_prefix("Mount(") else {
            continue;
        };
        let Some((_, entry)) = rest.split_once("): ") else {
            continue;
        };
        let Some((name, uri)) = entry.rsplit_once(" -> ") else {
            continue;
        };
        let uri = uri.trim();
        if (uri.starts_with("gphoto2://") || uri.starts_with("mtp://"))
            && seen.insert(uri.to_string())
        {
            mounts.push(GioMount {
                name: name.trim().to_string(),
                uri: uri.to_string(),
            });
        }
    }
    mounts
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ProcessInfo {
    pid: u32,
    uid: Option<u32>,
    comm: String,
    cmdline: String,
}

fn list_processes() -> Vec<ProcessInfo> {
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let pid: u32 = entry.file_name().to_str()?.parse().ok()?;
            let dir = entry.path();
            let comm = std::fs::read_to_string(dir.join("comm"))
                .ok()?
                .trim_end()
                .to_string();
            let cmdline = std::fs::read(dir.join("cmdline"))
                .map(|raw| {
                    String::from_utf8_lossy(&raw)
                        .replace('\0', " ")
                        .trim()
                        .to_string()
                })
                .unwrap_or_default();
            Some(ProcessInfo {
                pid,
                uid: owner_uid(&dir),
                comm,
                cmdline,
            })
        })
        .collect()
}

#[cfg(unix)]
fn owner_uid(path: &Path) -> Option<u32> {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(path).ok().map(|meta| meta.uid())
}

#[cfg(not(unix))]
fn owner_uid(_path: &Path) -> Option<u32> {
    None
}

/// How likely a process is to hold a camera: gvfs camera backends first, then KIO workers
/// serving mtp:/camera:, then the KDE IO daemon (whose kmtpd module opens MTP devices).
fn holder_rank(process: &ProcessInfo) -> Option<u8> {
    match process.comm.as_str() {
        "gvfsd-gphoto2" | "gvfsd-mtp" => Some(0),
        "kioworker" | "kioslave5" => {
            let cmd = process.cmdline.to_lowercase();
            (cmd.contains("mtp") || cmd.contains("camera") || cmd.contains("gphoto")).then_some(1)
        }
        "kiod5" | "kiod6" => Some(2),
        _ => None,
    }
}

/// The most likely holders by process name, "gvfsd-gphoto2 (pid 1234)".
fn holders_by_name(processes: &[ProcessInfo]) -> Vec<String> {
    let ranked: Vec<(u8, &ProcessInfo)> = processes
        .iter()
        .filter_map(|p| holder_rank(p).map(|rank| (rank, p)))
        .collect();
    let Some(best) = ranked.iter().map(|(rank, _)| *rank).min() else {
        return Vec::new();
    };
    ranked
        .into_iter()
        .filter(|(rank, _)| *rank == best)
        .map(|(_, p)| format!("{} (pid {})", p.comm, p.pid))
        .collect()
}

fn linux_exclusive_owner(vendor_id: u16, product_id: u16) -> Option<String> {
    let processes = list_processes();
    // Precise: a process with the camera's /dev/bus/usb node open.
    let nodes = usb_device_nodes(Path::new("/sys/bus/usb/devices"), vendor_id, product_id);
    if !nodes.is_empty() {
        let own = std::process::id();
        let holders: Vec<String> = processes
            .iter()
            .filter(|p| p.pid != own && has_open(p.pid, &nodes))
            .map(|p| format!("{} (pid {})", p.comm, p.pid))
            .collect();
        if !holders.is_empty() {
            return Some(holders.join(", "));
        }
    }
    // Otherwise the usual suspects by name.
    let holders = holders_by_name(&processes);
    (!holders.is_empty()).then(|| holders.join(", "))
}

fn has_open(pid: u32, nodes: &[PathBuf]) -> bool {
    let Ok(fds) = std::fs::read_dir(format!("/proc/{pid}/fd")) else {
        return false;
    };
    fds.filter_map(Result::ok)
        .filter_map(|fd| std::fs::read_link(fd.path()).ok())
        .any(|target| nodes.contains(&target))
}

/// `/dev/bus/usb/BBB/DDD` for each device with these ids under `sysfs` (/sys/bus/usb/devices).
fn usb_device_nodes(sysfs: &Path, vendor_id: u16, product_id: u16) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(sysfs) else {
        return Vec::new();
    };
    let read = |dir: &Path, name: &str| std::fs::read_to_string(dir.join(name)).ok();
    entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let dir = entry.path();
            let vid = parse_sysfs_hex(&read(&dir, "idVendor")?)?;
            let pid = parse_sysfs_hex(&read(&dir, "idProduct")?)?;
            if vid != vendor_id || pid != product_id {
                return None;
            }
            let bus: u32 = read(&dir, "busnum")?.trim().parse().ok()?;
            let dev: u32 = read(&dir, "devnum")?.trim().parse().ok()?;
            Some(PathBuf::from(format!("/dev/bus/usb/{bus:03}/{dev:03}")))
        })
        .collect()
}

fn parse_sysfs_hex(text: &str) -> Option<u16> {
    u16::from_str_radix(text.trim(), 16).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Trimmed from a real `ioreg -p IOUSB -l -w 0` on macOS, with a camera added.
    const IOREG_USB_PLANE: &str = r#"+-o Root  <class IORegistryEntry, id 0x100000100, retain 37>
  | {
  |   "IOKitBuildVersion" = "Darwin Kernel Version 27.2.0"
  | }
  |
  +-o AppleT8142USBXHCI@03000000  <class AppleT8142USBXHCI, id 0x100000678, registered, matched, active, busy 0 (4687 ms), retain 820>
  | +-o USB2.0 Hub@03100000  <class IOUSBHostDevice, id 0x100012d31, registered, matched, active, busy 0 (607 ms), retain 65>
  | | | {
  | | |   "idProduct" = 22529
  | | |   "USB Product Name" = "USB2.0 Hub"
  | | |   "UsbExclusiveOwner" = "AppleUSB20Hub"
  | | |   "idVendor" = 7516
  | | | }
  | | |
  | | +-o Test Camera@03140000  <class IOUSBHostDevice, id 0x100012dbb, registered, matched, active, busy 0 (577 ms), retain 64>
  | |     {
  | |       "sessionID" = 2157588324346
  | |       "USBSpeed" = 3
  | |       "idProduct" = 22136
  | |       "USB Product Name" = "Test Camera"
  | |       "UsbExclusiveOwner" = "pid 523, ptpcamerad"
  | |       "idVendor" = 4660
  | |       "locationID" = 51642368
  | |     }
  | |
"#;

    /// Trimmed from `ioreg -r -c IOUSBHostInterface -l -w 0`: interfaces carry the ids too.
    const IOREG_INTERFACES: &str = r#"+-o IOUSBHostInterface@0  <class IOUSBHostInterface, id 0x100014030, registered, matched, active, busy 0 (4 ms), retain 14>
  | {
  |   "idProduct" = 49211
  |   "UsbExclusiveOwner" = "pid 784, usbaudiod"
  |   "idVendor" = 16700
  | }
  |
  +-o AppleUSBAudioControlNub  <class AppleUSBAudioControlNub, id 0x100014039, registered, matched, active, busy 0 (1 ms), retain 5>
+-o IOUSBHostInterface@0  <class IOUSBHostInterface, id 0x100014090, registered, matched, active, busy 0 (4 ms), retain 14>
  | {
  |   "bInterfaceClass" = 6
  |   "idProduct" = 0x5678
  |   "UsbExclusiveOwner" = "AppleUSBStillImageDriver"
  |   "idVendor" = 0x1234
  | }
"#;

    #[test]
    fn ioreg_device_owner() {
        let owner = owner_from_ioreg(IOREG_USB_PLANE, 0x1234, 0x5678).unwrap();
        assert_eq!(
            owner,
            Owner {
                text: "ptpcamerad (pid 523)".into(),
                process: true
            }
        );
        // A hub's kernel driver is not a holder worth naming.
        assert_eq!(owner_from_ioreg(IOREG_USB_PLANE, 7516, 22529), None);
        assert_eq!(owner_from_ioreg(IOREG_USB_PLANE, 0x04b0, 0x0442), None);
        assert_eq!(owner_from_ioreg("", 0x1234, 0x5678), None);
    }

    #[test]
    fn ioreg_interface_owners() {
        let audio = owner_from_ioreg(IOREG_INTERFACES, 16700, 49211).unwrap();
        assert_eq!(audio.text, "usbaudiod (pid 784)");
        // A driver bound to the camera's interface is named when no process is.
        let driver = owner_from_ioreg(IOREG_INTERFACES, 0x1234, 0x5678).unwrap();
        assert_eq!(
            driver,
            Owner {
                text: "AppleUSBStillImageDriver".into(),
                process: false
            }
        );
    }

    #[test]
    fn ioreg_parsing_details() {
        let nodes = parse_ioreg(IOREG_USB_PLANE);
        assert_eq!(nodes.len(), 4);
        assert_eq!(nodes[2].class, "IOUSBHostDevice");
        assert_eq!(nodes[3].prop("USB Product Name"), Some("\"Test Camera\""));
        assert_eq!(ioreg_int("4660"), Some(4660));
        assert_eq!(ioreg_int("0x1234"), Some(0x1234));
        assert_eq!(ioreg_int("Yes"), None);
        assert_eq!(
            format_process_owner("pid 523, ptpcamerad").as_deref(),
            Some("ptpcamerad (pid 523)")
        );
        assert_eq!(format_process_owner("AppleUSB20Hub"), None);
        assert_eq!(format_process_owner("pid x, y"), None);
    }

    #[test]
    fn pgrep_output() {
        assert_eq!(parse_pids("523\n 1044 \n\nnot-a-pid\n"), vec![523, 1044]);
        assert!(parse_pids("").is_empty());
    }

    const GIO_MOUNTS: &str = "Drive(0): Samsung SSD 970 EVO Plus 500GB
  Type: GProxyDrive (GProxyVolumeMonitorUDisks2)
Volume(0): Test Camera
  Type: GProxyVolume (GProxyVolumeMonitorGPhoto2)
  Mount(0): Test Camera -> gphoto2://Test_Camera_00123456/
    Type: GProxyShadowMount (GProxyVolumeMonitorGPhoto2)
Mount(0): Test Camera -> gphoto2://%5Busb%3A001%2C007%5D/
  Type: GDaemonMount
Mount(1): Pixel 8 -> mtp://Google_Pixel_8_ABC123/
  Type: GDaemonMount
Mount(2): Home -> file:///home/me/
Mount(3): Pixel 8 -> mtp://Google_Pixel_8_ABC123/
";

    #[test]
    fn gio_camera_mounts() {
        let mounts = camera_mounts(GIO_MOUNTS);
        assert_eq!(
            mounts,
            vec![
                GioMount {
                    name: "Test Camera".into(),
                    uri: "gphoto2://Test_Camera_00123456/".into()
                },
                GioMount {
                    name: "Test Camera".into(),
                    uri: "gphoto2://%5Busb%3A001%2C007%5D/".into()
                },
                GioMount {
                    name: "Pixel 8".into(),
                    uri: "mtp://Google_Pixel_8_ABC123/".into()
                },
            ]
        );
        assert!(camera_mounts("Mount(0): Home -> file:///home/me/\n").is_empty());
        assert!(camera_mounts("").is_empty());
    }

    fn process(pid: u32, comm: &str, cmdline: &str) -> ProcessInfo {
        ProcessInfo {
            pid,
            uid: Some(1000),
            comm: comm.into(),
            cmdline: cmdline.into(),
        }
    }

    #[test]
    fn linux_holders() {
        let gnome = vec![
            process(10, "gvfsd", "/usr/libexec/gvfsd"),
            process(
                11,
                "gvfsd-gphoto2",
                "/usr/libexec/gvfsd-gphoto2 --spawner :1.4",
            ),
            process(12, "kiod6", "/usr/lib/kiod6"),
        ];
        assert_eq!(holders_by_name(&gnome), vec!["gvfsd-gphoto2 (pid 11)"]);

        let kde = vec![
            process(
                20,
                "kioworker",
                "/usr/lib/kf6/kioworker /usr/lib/qt6/plugins/kf6/kio/file.so file",
            ),
            process(
                21,
                "kioworker",
                "/usr/lib/kf6/kioworker /usr/lib/qt6/plugins/kf6/kio/mtp.so mtp",
            ),
            process(22, "kiod6", "/usr/lib/kiod6"),
        ];
        assert_eq!(holders_by_name(&kde), vec!["kioworker (pid 21)"]);
        assert_eq!(holders_by_name(&kde[2..]), vec!["kiod6 (pid 22)"]);
        assert!(holders_by_name(&[process(1, "systemd", "/sbin/init")]).is_empty());
    }

    #[test]
    fn sysfs_device_nodes() {
        let root = tempfile::tempdir().unwrap();
        let add = |name: &str, vid: &str, pid: &str, bus: &str, dev: &str| {
            let dir = root.path().join(name);
            std::fs::create_dir(&dir).unwrap();
            std::fs::write(dir.join("idVendor"), format!("{vid}\n")).unwrap();
            std::fs::write(dir.join("idProduct"), format!("{pid}\n")).unwrap();
            std::fs::write(dir.join("busnum"), format!("{bus}\n")).unwrap();
            std::fs::write(dir.join("devnum"), format!("{dev}\n")).unwrap();
        };
        add("1-2", "1234", "abcd", "1", "7");
        add("1-3", "046d", "c077", "1", "8");
        // Interfaces and hubs without ids are ignored.
        std::fs::create_dir(root.path().join("1-2:1.0")).unwrap();
        let nodes = usb_device_nodes(root.path(), 0x1234, 0xabcd);
        assert_eq!(nodes, vec![PathBuf::from("/dev/bus/usb/001/007")]);
        assert!(usb_device_nodes(root.path(), 0x1234, 0xabce).is_empty());
        assert!(usb_device_nodes(&root.path().join("missing"), 0x1234, 0xabcd).is_empty());
        assert_eq!(parse_sysfs_hex("abcd\n"), Some(0xabcd));
        assert_eq!(parse_sysfs_hex("zz"), None);
    }

    #[test]
    fn permission_help_matches_the_packaged_rule() {
        let packaged = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../packaging/linux/60-openptp-camera.rules"
        ))
        .unwrap();
        let rules: Vec<&str> = packaged
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
            .collect();
        // The packaged file skips everything but USB device nodes. Its `KEY!="value"` guards
        // are the conditions of the one-line rule, in the same order.
        let conditions: Vec<String> = rules
            .iter()
            .filter_map(|line| line.strip_suffix(r#", GOTO="openptp_camera_end""#))
            .filter_map(|guard| guard.split_once("!="))
            .map(|(key, value)| format!("{key}=={value}"))
            .collect();
        assert_eq!(
            conditions,
            [r#"SUBSYSTEM=="usb""#, r#"ENV{DEVTYPE}=="usb_device""#]
        );
        // Both grant access the same way.
        let grants: Vec<&str> = rules
            .iter()
            .copied()
            .filter(|line| line.contains("TAG+="))
            .collect();
        assert!(!grants.is_empty());
        assert!(
            grants
                .iter()
                .all(|line| line.ends_with(r#", TAG+="uaccess""#)),
            "{grants:?}"
        );

        let help = linux_permission_help(0x1234);
        let rule = format!(
            r#"{}, ATTR{{idVendor}}=="1234", TAG+="uaccess""#,
            conditions.join(", ")
        );
        assert!(
            help.contains(&format!(
                "echo '{rule}' | sudo tee /etc/udev/rules.d/60-openptp-camera-1234.rules"
            )),
            "{help}"
        );
        assert!(help.contains("sudo udevadm control --reload-rules"));
        assert!(help.contains("unplug the camera"));
        assert!(linux_permission_help(0xabcd).contains(r#"ATTR{idVendor}=="abcd""#));
        assert!(!help.contains('\u{2014}'));
    }

    #[test]
    fn running_tools() {
        let missing = run_tool("/definitely/not/a/tool", &[], QUICK_TOOL_TIMEOUT)
            .err()
            .unwrap();
        assert_eq!(
            spawn_failure("/definitely/not/a/tool", &missing),
            "tool isn't installed"
        );

        if cfg!(unix) {
            let out = run_tool(
                "/bin/sh",
                &["-c", "echo out; echo err >&2; exit 3"],
                QUICK_TOOL_TIMEOUT,
            )
            .unwrap();
            assert_eq!(out.stdout.trim(), "out");
            assert_eq!(out.code(), Some(3));
            assert_eq!(out.reason(), "err");

            let slow = run_tool("/bin/sh", &["-c", "sleep 5"], Duration::from_millis(100))
                .err()
                .unwrap();
            assert_eq!(slow.kind(), io::ErrorKind::TimedOut);
        }
    }
}
