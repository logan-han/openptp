//! Freeing a camera that the operating system grabbed first.
//!
//! A release is for one camera ([`ReleaseTarget`]) and only ever stops this user's processes.
//! When OpenPTP can't tell which user it runs as, it stops nothing.
//!
//! macOS: `ptpcamerad` (Image Capture / Photos) claims every Still Image device on plug-in.
//! The IORegistry key `UsbExclusiveOwner` names the holder, and it is read first: only a
//! holder that is this user's `ptpcamerad` (or `PTPCamera`, its name before macOS 10.15) is
//! stopped. Another app holding the camera (a photo editor, a second OpenPTP) is named and
//! left alone. When no holder is named, this user's `ptpcamerad` is stopped, since it is what
//! claims cameras. It runs as the user, so it can be stopped without admin rights, but
//! launchd relaunches it about a second later, so the caller opens the device straight after
//! the release and tries a few times ([`holder_restarts`]).
//!
//! Linux: gvfs (`gvfsd-gphoto2`, `gvfsd-mtp`) or KDE's KIO workers may hold the device after
//! the file manager mounted it. Only this camera's mounts are unmounted (`gio mount -u` on
//! the gphoto2:// or mtp:// URIs that name its bus and device number or its serial), and only
//! processes that have its device node open are stopped. Neither comes back by itself, so one
//! release is enough. Other cameras and phones the file manager has open are left alone.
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
const NO_USER: &str = "Couldn't tell which user OpenPTP runs as, so nothing was stopped.";

/// The camera a release is for: its ids, and where it is on the bus when that is known.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReleaseTarget {
    pub vendor_id: u16,
    pub product_id: u16,
    pub serial: Option<String>,
    /// Linux: its bus number and device address, as in `/dev/bus/usb/BBB/DDD`.
    pub bus_device: Option<(u32, u32)>,
    /// macOS: its IOKit location id (`locationID` in the IORegistry).
    pub io_location: Option<u32>,
}

impl ReleaseTarget {
    /// A camera known only by its ids (and serial).
    pub fn for_model(vendor_id: u16, product_id: u16, serial: Option<String>) -> ReleaseTarget {
        ReleaseTarget {
            vendor_id,
            product_id,
            serial,
            ..ReleaseTarget::default()
        }
    }

    /// The serial, when it has one worth matching on.
    fn serial(&self) -> Option<&str> {
        self.serial
            .as_deref()
            .map(str::trim)
            .filter(|serial| !serial.is_empty())
    }
}

/// What a release did, and who holds the camera that OpenPTP doesn't stop.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Release {
    pub report: ReleaseReport,
    /// "Lightroom (pid 812)": an app holds the camera, so releasing again won't help.
    pub other_holder: Option<String>,
}

/// Best effort: name of the process holding any camera with these ids, e.g.
/// "ptpcamerad (pid 523)". See [`exclusive_owner_of`].
pub fn exclusive_owner(vendor_id: u16, product_id: u16) -> Option<String> {
    exclusive_owner_of(&ReleaseTarget::for_model(vendor_id, product_id, None))
}

/// Best effort: name of the process holding the camera, e.g. "ptpcamerad (pid 523)". macOS
/// reads `UsbExclusiveOwner` via `ioreg`; Linux looks for processes with its device node
/// open, else the usual gvfs/KIO suspects.
pub fn exclusive_owner_of(target: &ReleaseTarget) -> Option<String> {
    if cfg!(target_os = "macos") {
        macos_holder(target).map(|owner| owner.text)
    } else if cfg!(target_os = "linux") {
        linux_exclusive_owner(target)
    } else {
        None
    }
}

/// Free `target` from whatever system service holds it. Never needs root, never stops
/// another user's processes or another app. Reports what it did.
pub fn release_camera(target: &ReleaseTarget) -> ReleaseReport {
    release(target).report
}

/// [`release_camera`], with the holder OpenPTP left alone.
pub(crate) fn release(target: &ReleaseTarget) -> Release {
    let uid = current_uid();
    let release = if cfg!(target_os = "macos") {
        macos_release(target, uid)
    } else if cfg!(target_os = "linux") {
        linux_release(target, uid)
    } else {
        Release {
            report: ReleaseReport {
                actions: vec!["Nothing holds cameras on this system.".to_string()],
                released: false,
            },
            other_holder: None,
        }
    };
    debug!(
        released = release.report.released,
        actions = ?release.report.actions,
        other_holder = ?release.other_holder,
        "released the camera"
    );
    release
}

/// Whether what holds cameras comes back by itself after it is stopped (launchd relaunches
/// `ptpcamerad`), so that claiming has to race it and each attempt releases again.
pub fn holder_restarts() -> bool {
    cfg!(target_os = "macos")
}

/// Stop the system services that hold cameras, for every camera: this user's `ptpcamerad` on
/// macOS, every gphoto2:// and mtp:// mount and this user's gvfs camera backends on Linux.
/// For a request with no camera in mind; connecting releases only the camera being opened
/// ([`release_camera`]). Never needs root, and stops nothing when the user is unknown.
pub fn release_system_hold() -> CoreResult<ReleaseReport> {
    let uid = current_uid();
    let report = if cfg!(target_os = "macos") {
        let mut report = ReleaseReport::default();
        match uid {
            Some(uid) => {
                for (name, mention_absence) in MACOS_HOLDERS {
                    stop_macos_process(name, uid, mention_absence, &mut report);
                }
            }
            None => report.actions.push(NO_USER.to_string()),
        }
        report
    } else if cfg!(target_os = "linux") {
        let mut report = ReleaseReport::default();
        unmount_gio_cameras(|_| true, &mut report);
        match uid {
            Some(uid) => stop_gvfs_daemons(uid, &mut report),
            None => report.actions.push(NO_USER.to_string()),
        }
        if report.actions.is_empty() {
            report
                .actions
                .push("No file manager had a camera mounted.".to_string());
        }
        report
    } else {
        ReleaseReport {
            actions: vec!["Nothing holds cameras on this system.".to_string()],
            released: false,
        }
    };
    debug!(released = report.released, actions = ?report.actions, "released the camera hold");
    Ok(report)
}

/// The shell commands that let this user open cameras of `vendor_id`'s make, as one line to
/// paste into a terminal: add a udev rule, then reload the rules. Only the commands, so the
/// whole text can be copied and run; [`linux_permission_message`] explains them.
pub fn linux_permission_help(vendor_id: u16) -> String {
    let vid = format!("{vendor_id:04x}");
    // The device-node conditions of packaging/linux/60-openptp-camera.rules, but matching
    // this camera's vendor, so it also covers a camera that the packaged rules miss.
    let rule = format!(
        "SUBSYSTEM==\"usb\", ENV{{DEVTYPE}}==\"usb_device\", \
         ATTR{{idVendor}}==\"{vid}\", TAG+=\"uaccess\""
    );
    // One line joined with &&: pasted as two lines, the second would be read as the password
    // the first sudo asks for.
    format!(
        "echo '{rule}' | sudo tee /etc/udev/rules.d/60-openptp-camera-{vid}.rules > /dev/null \
         && sudo udevadm control --reload-rules"
    )
}

/// Why a Linux user can't open the camera and what fixes it, for the error message that
/// goes with [`linux_permission_help`].
pub fn linux_permission_message(vendor_id: u16) -> String {
    format!(
        "Your user isn't allowed to access the camera over USB. Linux needs a udev rule for this \
         camera's maker (USB vendor {vendor_id:04x}). The OpenPTP .deb and .rpm packages \
         install one for standard PTP and MTP cameras; for other installs, or a camera that \
         rule doesn't cover, run the command, then unplug the camera and plug it back in."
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

/// The real user id OpenPTP runs as.
fn current_uid() -> Option<u32> {
    #[cfg(unix)]
    {
        // SAFETY: getuid has no preconditions, can't fail and touches no memory of ours.
        Some(unsafe { libc::getuid() })
    }
    #[cfg(not(unix))]
    {
        None
    }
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

/// Whether a process name is the macOS service that claims cameras.
pub(crate) fn is_macos_camera_service(name: &str) -> bool {
    MACOS_HOLDERS.iter().any(|(service, _)| *service == name)
}

/// What to do about the holder of a camera on macOS.
#[derive(Debug, Clone, PartialEq, Eq)]
enum MacosPlan {
    /// This user's camera service holds it: stop that process.
    Stop { pid: u32, name: String },
    /// No process is named: stop this user's camera service, which is what claims cameras.
    StopService,
    /// Another app holds it: name it, stop nothing.
    LeaveAlone(String),
}

fn macos_plan(holder: Option<&Owner>) -> MacosPlan {
    match holder.and_then(|owner| owner.process.clone().map(|p| (owner, p))) {
        Some((_, (pid, name))) if is_macos_camera_service(&name) => MacosPlan::Stop { pid, name },
        Some((owner, _)) => MacosPlan::LeaveAlone(owner.text.clone()),
        None => MacosPlan::StopService,
    }
}

fn macos_release(target: &ReleaseTarget, uid: Option<u32>) -> Release {
    let mut release = Release::default();
    let Some(uid) = uid else {
        release.report.actions.push(NO_USER.to_string());
        return release;
    };
    let holder = macos_holder(target);
    match macos_plan(holder.as_ref()) {
        MacosPlan::Stop { pid, name } => {
            if this_users(&name, uid).contains(&pid) {
                stop_pid(&name, pid, &mut release.report);
            } else {
                release.report.actions.push(format!(
                    "{name} (pid {pid}) belongs to another user, so OpenPTP can't stop it."
                ));
                release.other_holder = Some(format!("{name} (pid {pid})"));
            }
        }
        MacosPlan::StopService => {
            for (name, mention_absence) in MACOS_HOLDERS {
                stop_macos_process(name, uid, mention_absence, &mut release.report);
            }
        }
        MacosPlan::LeaveAlone(holder) => {
            release
                .report
                .actions
                .push(format!("Held by {holder}, which OpenPTP doesn't stop."));
            release.other_holder = Some(holder);
        }
    }
    release
}

/// This user's processes called exactly `name`.
fn this_users(name: &str, uid: u32) -> Vec<u32> {
    let uid = uid.to_string();
    match run_tool(
        "/usr/bin/pgrep",
        &["-x", "-U", &uid, name],
        QUICK_TOOL_TIMEOUT,
    ) {
        Ok(out) if out.status.success() => parse_pids(&out.stdout),
        _ => Vec::new(),
    }
}

fn stop_pid(name: &str, pid: u32, report: &mut ReleaseReport) {
    match kill_pid(pid, "-9") {
        Ok(()) => {
            report.actions.push(format!("Stopped {name} (pid {pid})."));
            report.released = true;
        }
        Err(reason) => report
            .actions
            .push(format!("Couldn't stop {name} (pid {pid}): {reason}.")),
    }
}

/// `pgrep -x -U <uid>`, then `kill -9` each pid: this user's processes only. When `pgrep`
/// fails nothing is stopped, rather than anything wider.
fn stop_macos_process(name: &str, uid: u32, mention_absence: bool, report: &mut ReleaseReport) {
    let uid_text = uid.to_string();
    match run_tool(
        "/usr/bin/pgrep",
        &["-x", "-U", &uid_text, name],
        QUICK_TOOL_TIMEOUT,
    ) {
        Ok(out) if out.status.success() => {
            let pids = parse_pids(&out.stdout);
            if pids.is_empty() && mention_absence {
                report.actions.push(format!("{name} wasn't running."));
            }
            for pid in pids {
                stop_pid(name, pid, report);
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
            report
                .actions
                .push(format!("Couldn't look for {name}: {why}."));
        }
    }
}

fn macos_holder(target: &ReleaseTarget) -> Option<Owner> {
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
        match owner_from_ioreg(&out.stdout, target) {
            Some(owner) if owner.process.is_some() => return Some(owner),
            Some(owner) => fallback = fallback.or(Some(owner)),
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
    /// "ptpcamerad (pid 523)", or a kernel driver's name.
    text: String,
    /// A user process (from "pid N, name"), as opposed to a kernel driver.
    process: Option<(u32, String)>,
}

/// The holder of the camera's device or interface in one `ioreg -l` dump: nodes with its
/// vendor and product ids and, when the target's location is known and the node has one, its
/// location. A user process wins over a driver; a driver only counts when it holds an
/// interface, because a device-level driver (a hub, the composite driver) doesn't stop
/// OpenPTP claiming the camera's interface.
fn owner_from_ioreg(text: &str, target: &ReleaseTarget) -> Option<Owner> {
    let mut driver = None;
    for node in parse_ioreg(text) {
        let ids = node.prop("idVendor").and_then(ioreg_int) == Some(u64::from(target.vendor_id))
            && node.prop("idProduct").and_then(ioreg_int) == Some(u64::from(target.product_id));
        let place = match (
            target.io_location,
            node.prop("locationID").and_then(ioreg_int),
        ) {
            (Some(wanted), Some(found)) => found == u64::from(wanted),
            _ => true,
        };
        if !ids || !place {
            continue;
        }
        let Some(raw) = node.prop("UsbExclusiveOwner").map(unquote) else {
            continue;
        };
        if let Some((pid, name)) = parse_process_owner(raw) {
            return Some(Owner {
                text: format!("{name} (pid {pid})"),
                process: Some((pid, name)),
            });
        }
        if node.class == "IOUSBHostInterface" && driver.is_none() {
            driver = Some(Owner {
                text: raw.to_string(),
                process: None,
            });
        }
    }
    driver
}

/// "pid 523, ptpcamerad" as (523, "ptpcamerad").
fn parse_process_owner(raw: &str) -> Option<(u32, String)> {
    let (pid, name) = raw.strip_prefix("pid ")?.split_once(',')?;
    let pid: u32 = pid.trim().parse().ok()?;
    let name = name.trim();
    (!name.is_empty()).then(|| (pid, name.to_string()))
}

// ---------------------------------------------------------------------------------------------
// Linux
// ---------------------------------------------------------------------------------------------

/// gvfs backends that open cameras for the GNOME file manager.
const GVFS_DAEMONS: [&str; 2] = ["gvfsd-gphoto2", "gvfsd-mtp"];

fn linux_release(target: &ReleaseTarget, uid: Option<u32>) -> Release {
    let mut release = Release::default();
    let report = &mut release.report;
    let place = linux_place(target);
    if place.bus_device.is_none() && target.serial().is_none() {
        report.actions.push(
            "Couldn't tell which file manager mount is this camera's, so none was unmounted."
                .to_string(),
        );
    } else {
        unmount_gio_cameras(|mount| mount_is_camera(&mount.uri, &place), report);
    }
    // Unmounting usually ends the backend; anything still holding the camera's device node
    // is stopped if it is this user's file manager, and named otherwise.
    if place.nodes.is_empty() {
        report.actions.push(
            "Couldn't find the camera's device node, so no program holding it was stopped."
                .to_string(),
        );
    } else {
        let own = std::process::id();
        for process in list_processes() {
            if process.pid == own || !has_open(process.pid, &place.nodes) {
                continue;
            }
            let ours = uid.is_some() && process.uid == uid;
            if ours && stoppable(&process) {
                if kill_pid(process.pid, "-TERM").is_ok() {
                    report
                        .actions
                        .push(format!("Stopped {} (pid {}).", process.comm, process.pid));
                    report.released = true;
                }
            } else {
                let holder = format!("{} (pid {})", process.comm, process.pid);
                report.actions.push(format!(
                    "{holder} has the camera open, and OpenPTP doesn't stop it."
                ));
                release.other_holder.get_or_insert(holder);
            }
        }
    }
    if report.actions.is_empty() {
        report
            .actions
            .push("No file manager had the camera mounted or open.".to_string());
    }
    release
}

/// gvfs camera backends and KIO workers serving cameras: the file manager's own helpers,
/// which give the camera up when stopped. KDE's kiod hosts more than cameras, so it isn't.
fn stoppable(process: &ProcessInfo) -> bool {
    GVFS_DAEMONS.contains(&process.comm.as_str()) || holder_rank(process) == Some(1)
}

/// Where the target is on a Linux system: its bus and device number, and its device node(s).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct LinuxPlace {
    bus_device: Option<(u32, u32)>,
    serial: Option<String>,
    nodes: Vec<PathBuf>,
}

fn linux_place(target: &ReleaseTarget) -> LinuxPlace {
    let mut place = LinuxPlace {
        bus_device: target.bus_device,
        serial: target.serial().map(str::to_string),
        nodes: Vec::new(),
    };
    match target.bus_device {
        Some((bus, dev)) => place.nodes.push(device_node(bus, dev)),
        None => {
            // Without its place, the ids (and serial) must single out one device.
            let found = usb_devices(Path::new("/sys/bus/usb/devices"), target);
            if let [(bus, dev)] = found.as_slice() {
                place.bus_device = Some((*bus, *dev));
                place.nodes.push(device_node(*bus, *dev));
            }
        }
    }
    place
}

fn device_node(bus: u32, dev: u32) -> PathBuf {
    PathBuf::from(format!("/dev/bus/usb/{bus:03}/{dev:03}"))
}

/// Unmount the gphoto2:// and mtp:// mounts `wanted` picks.
fn unmount_gio_cameras(wanted: impl Fn(&GioMount) -> bool, report: &mut ReleaseReport) {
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
    for mount in camera_mounts(&listing).into_iter().filter(|m| wanted(m)) {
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

/// Stop every gvfs camera backend of this user, whatever camera it serves (for
/// [`release_system_hold`]).
fn stop_gvfs_daemons(uid: u32, report: &mut ReleaseReport) {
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

/// Whether a gphoto2:// or mtp:// URI is the camera at `place`: its host names the bus and
/// device ("[usb:001,007]", percent-encoded) or ends with the camera's serial
/// ("Maker_Model_00123456").
fn mount_is_camera(uri: &str, place: &LinuxPlace) -> bool {
    let Some(host) = uri
        .split_once("://")
        .map(|(_, rest)| rest.split('/').next().unwrap_or_default())
    else {
        return false;
    };
    let host = percent_decoded(host);
    if let Some(port) = host
        .strip_prefix("[usb:")
        .and_then(|rest| rest.strip_suffix(']'))
    {
        let numbers: Vec<u32> = port
            .split(',')
            .filter_map(|n| n.trim().parse().ok())
            .collect();
        return match (numbers.as_slice(), place.bus_device) {
            ([bus, dev], Some(wanted)) => (*bus, *dev) == wanted,
            _ => false,
        };
    }
    match place.serial.as_deref() {
        // gvfs puts the serial last and spaces become underscores.
        Some(serial) => host.ends_with(&format!("_{}", serial.replace(' ', "_"))),
        None => false,
    }
}

/// `%5B` and friends decoded; anything that isn't a valid escape stays as it is.
fn percent_decoded(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let escape = (bytes[i] == b'%')
            .then(|| text.get(i + 1..i + 3))
            .flatten()
            .and_then(|hex| u8::from_str_radix(hex, 16).ok());
        match escape {
            Some(byte) => {
                out.push(byte);
                i += 3;
            }
            None => {
                out.push(bytes[i]);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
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

fn linux_exclusive_owner(target: &ReleaseTarget) -> Option<String> {
    let processes = list_processes();
    // Precise: a process with the camera's /dev/bus/usb node open.
    let place = linux_place(target);
    if !place.nodes.is_empty() {
        let own = std::process::id();
        let holders: Vec<String> = processes
            .iter()
            .filter(|p| p.pid != own && has_open(p.pid, &place.nodes))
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

/// (bus, device) of each device under `sysfs` (/sys/bus/usb/devices) with the target's ids,
/// and its serial when the target has one.
fn usb_devices(sysfs: &Path, target: &ReleaseTarget) -> Vec<(u32, u32)> {
    let Ok(entries) = std::fs::read_dir(sysfs) else {
        return Vec::new();
    };
    let read = |dir: &Path, name: &str| std::fs::read_to_string(dir.join(name)).ok();
    let mut found: Vec<(u32, u32)> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let dir = entry.path();
            let vid = parse_sysfs_hex(&read(&dir, "idVendor")?)?;
            let pid = parse_sysfs_hex(&read(&dir, "idProduct")?)?;
            if vid != target.vendor_id || pid != target.product_id {
                return None;
            }
            if let Some(serial) = target.serial() {
                if read(&dir, "serial").as_deref().map(str::trim) != Some(serial) {
                    return None;
                }
            }
            let bus: u32 = read(&dir, "busnum")?.trim().parse().ok()?;
            let dev: u32 = read(&dir, "devnum")?.trim().parse().ok()?;
            Some((bus, dev))
        })
        .collect();
    found.sort_unstable();
    found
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

    fn camera(vendor_id: u16, product_id: u16) -> ReleaseTarget {
        ReleaseTarget::for_model(vendor_id, product_id, None)
    }

    #[test]
    fn ioreg_device_owner() {
        let owner = owner_from_ioreg(IOREG_USB_PLANE, &camera(0x1234, 0x5678)).unwrap();
        assert_eq!(
            owner,
            Owner {
                text: "ptpcamerad (pid 523)".into(),
                process: Some((523, "ptpcamerad".into()))
            }
        );
        // A hub's kernel driver is not a holder worth naming.
        assert_eq!(
            owner_from_ioreg(IOREG_USB_PLANE, &camera(7516, 22529)),
            None
        );
        assert_eq!(
            owner_from_ioreg(IOREG_USB_PLANE, &camera(0x04b0, 0x0442)),
            None
        );
        assert_eq!(owner_from_ioreg("", &camera(0x1234, 0x5678)), None);
    }

    #[test]
    fn ioreg_owners_of_one_camera_among_two() {
        // A second camera of the same model sits at another location.
        let at = |io_location| ReleaseTarget {
            io_location: Some(io_location),
            ..camera(0x1234, 0x5678)
        };
        assert!(owner_from_ioreg(IOREG_USB_PLANE, &at(51_642_368)).is_some());
        assert_eq!(owner_from_ioreg(IOREG_USB_PLANE, &at(0x0310_0000)), None);
    }

    #[test]
    fn ioreg_interface_owners() {
        let audio = owner_from_ioreg(IOREG_INTERFACES, &camera(16700, 49211)).unwrap();
        assert_eq!(audio.text, "usbaudiod (pid 784)");
        // A driver bound to the camera's interface is named when no process is.
        let driver = owner_from_ioreg(IOREG_INTERFACES, &camera(0x1234, 0x5678)).unwrap();
        assert_eq!(
            driver,
            Owner {
                text: "AppleUSBStillImageDriver".into(),
                process: None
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
            parse_process_owner("pid 523, ptpcamerad"),
            Some((523, "ptpcamerad".into()))
        );
        assert_eq!(parse_process_owner("AppleUSB20Hub"), None);
        assert_eq!(parse_process_owner("pid x, y"), None);
    }

    #[test]
    fn macos_stops_only_its_own_camera_service() {
        let held_by = |text: &str, process: Option<(u32, &str)>| Owner {
            text: text.into(),
            process: process.map(|(pid, name)| (pid, name.to_string())),
        };
        let service = held_by("ptpcamerad (pid 523)", Some((523, "ptpcamerad")));
        assert_eq!(
            macos_plan(Some(&service)),
            MacosPlan::Stop {
                pid: 523,
                name: "ptpcamerad".into()
            }
        );
        let old = held_by("PTPCamera (pid 91)", Some((91, "PTPCamera")));
        assert!(matches!(
            macos_plan(Some(&old)),
            MacosPlan::Stop { pid: 91, .. }
        ));
        // Another app holding the camera is named and left alone.
        let editor = held_by("Photo Editor (pid 812)", Some((812, "Photo Editor")));
        assert_eq!(
            macos_plan(Some(&editor)),
            MacosPlan::LeaveAlone("Photo Editor (pid 812)".into())
        );
        // Nobody named: the camera service is what claims cameras.
        assert_eq!(macos_plan(None), MacosPlan::StopService);
        let driver = held_by("AppleUSBStillImageDriver", None);
        assert_eq!(macos_plan(Some(&driver)), MacosPlan::StopService);
        assert!(is_macos_camera_service("ptpcamerad") && !is_macos_camera_service("photolibraryd"));
    }

    #[test]
    fn without_a_user_nothing_is_stopped() {
        // No wider pgrep or killall: without the uid, macOS stops nothing at all.
        let release = macos_release(&camera(0x1234, 0x5678), None);
        assert!(!release.report.released);
        assert_eq!(release.report.actions, [NO_USER]);
    }

    #[test]
    fn the_current_user_is_known() {
        if cfg!(unix) {
            assert!(current_uid().is_some());
        }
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

    #[test]
    fn only_the_cameras_own_mounts_are_unmounted() {
        let place = |bus_device: Option<(u32, u32)>, serial: Option<&str>| LinuxPlace {
            bus_device,
            serial: serial.map(str::to_string),
            nodes: Vec::new(),
        };
        let uris: Vec<String> = camera_mounts(GIO_MOUNTS)
            .into_iter()
            .map(|m| m.uri)
            .collect();
        let picked = |place: &LinuxPlace| -> Vec<&str> {
            uris.iter()
                .map(String::as_str)
                .filter(|uri| mount_is_camera(uri, place))
                .collect()
        };
        // The camera on bus 1, device 7, with its serial: both of its mounts, not the phone.
        assert_eq!(
            picked(&place(Some((1, 7)), Some("00123456"))),
            [
                "gphoto2://Test_Camera_00123456/",
                "gphoto2://%5Busb%3A001%2C007%5D/"
            ]
        );
        // Another camera on the bus touches neither.
        assert!(picked(&place(Some((1, 8)), Some("OTHER"))).is_empty());
        assert!(picked(&place(None, None)).is_empty());
        assert!(mount_is_camera(
            "mtp://%5Busb%3A001%2C008%5D/",
            &place(Some((1, 8)), None)
        ));
        assert!(mount_is_camera(
            "mtp://Google_Pixel_8_ABC123/",
            &place(None, Some("ABC123"))
        ));
        assert!(!mount_is_camera(
            "mtp://Google_Pixel_8_XABC123/",
            &place(None, Some("ABC123"))
        ));
    }

    #[test]
    fn percent_decoding() {
        assert_eq!(percent_decoded("%5Busb%3A001%2C007%5D"), "[usb:001,007]");
        assert_eq!(percent_decoded("Plain_Name"), "Plain_Name");
        assert_eq!(percent_decoded("bad%zzescape%"), "bad%zzescape%");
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

        // The file manager's camera helpers are stopped; KDE's daemon and other apps aren't.
        assert!(stoppable(&gnome[1]));
        assert!(stoppable(&kde[1]));
        assert!(!stoppable(&kde[0]) && !stoppable(&kde[2]));
        assert!(!stoppable(&process(30, "darktable", "darktable")));
    }

    #[test]
    fn sysfs_devices() {
        let root = tempfile::tempdir().unwrap();
        let add = |name: &str, vid: &str, pid: &str, bus: &str, dev: &str, serial: Option<&str>| {
            let dir = root.path().join(name);
            std::fs::create_dir(&dir).unwrap();
            std::fs::write(dir.join("idVendor"), format!("{vid}\n")).unwrap();
            std::fs::write(dir.join("idProduct"), format!("{pid}\n")).unwrap();
            std::fs::write(dir.join("busnum"), format!("{bus}\n")).unwrap();
            std::fs::write(dir.join("devnum"), format!("{dev}\n")).unwrap();
            if let Some(serial) = serial {
                std::fs::write(dir.join("serial"), format!("{serial}\n")).unwrap();
            }
        };
        add("1-2", "1234", "abcd", "1", "7", Some("00123456"));
        add("1-3", "046d", "c077", "1", "8", None);
        // Interfaces and hubs without ids are ignored.
        std::fs::create_dir(root.path().join("1-2:1.0")).unwrap();
        let find = |serial: Option<&str>| {
            usb_devices(
                root.path(),
                &ReleaseTarget::for_model(0x1234, 0xabcd, serial.map(str::to_string)),
            )
        };
        assert_eq!(find(None), vec![(1, 7)]);
        assert_eq!(find(Some("00123456")), vec![(1, 7)]);
        assert!(find(Some("OTHER")).is_empty());
        // A second camera of the same model: the ids alone no longer single one out.
        add("2-1", "1234", "abcd", "2", "3", Some("OTHER"));
        assert_eq!(find(None), vec![(1, 7), (2, 3)]);
        assert_eq!(find(Some("OTHER")), vec![(2, 3)]);
        assert!(usb_devices(&root.path().join("missing"), &camera(0x1234, 0xabcd)).is_empty());
        assert_eq!(device_node(1, 7), PathBuf::from("/dev/bus/usb/001/007"));
        assert_eq!(parse_sysfs_hex("abcd\n"), Some(0xabcd));
        assert_eq!(parse_sysfs_hex("zz"), None);
    }

    #[test]
    fn permission_help_is_only_commands_matching_the_packaged_rule() {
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
        assert_eq!(
            help,
            format!(
                "echo '{rule}' | sudo tee /etc/udev/rules.d/60-openptp-camera-1234.rules > /dev/null && sudo udevadm control --reload-rules"
            )
        );
        // Paste-ready: one line, nothing but commands.
        assert!(!help.contains('\n'));
        for command in help.split(" && ") {
            assert!(
                command.starts_with("echo ") || command.starts_with("sudo "),
                "{command}"
            );
        }
        assert!(linux_permission_help(0xabcd).contains(r#"ATTR{idVendor}=="abcd""#));
        if cfg!(unix) {
            // It parses as shell.
            let checked = Command::new("/bin/sh")
                .args(["-n", "-c", &help])
                .status()
                .unwrap();
            assert!(checked.success());
        }

        // The explanation goes in the message instead.
        let message = linux_permission_message(0x04b0);
        assert!(
            message.contains("udev rule") && message.contains("04b0"),
            "{message}"
        );
        assert!(message.contains("unplug the camera"));
        for text in [&help, &message] {
            assert!(!text.contains('\u{2014}'));
        }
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
