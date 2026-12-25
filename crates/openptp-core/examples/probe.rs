//! Read-only diagnostic: `cargo run -p openptp-core --example probe [-- --list N]`.
//! Lists PTP/MTP devices, opens the first camera, prints DeviceInfo (supported operations),
//! storages and the first N files. Never writes to or deletes from the camera. The output gets
//! pasted into public issues, so it says whether the camera has a serial number, never which.

use std::io::IsTerminal;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use mtp_rs::ptp::{DeviceInfo, DevicePropertyCode, EventCode, OperationCode};
use openptp_core::camera::ptp::PtpCamera;
use openptp_core::camera::{discovery, Camera, OpenOptions};
use openptp_core::model::{CameraFile, CameraSummary, CatalogProgress, FileFormat, StorageKind};
use openptp_core::{CoreError, ErrorKind};

const USAGE: &str = "OpenPTP probe: read-only camera diagnostics.

Usage: cargo run -p openptp-core --example probe -- [options]

Options:
  --id <id>        Open this camera (an id from the device list, e.g. usb-1a2b3c4d).
                   Default: the first device in the list.
  --list <n|all>   Print the first n files of the first media storage (default 20).
  --release        If macOS's ptpcamerad or the Linux file manager holds the camera,
                   stop it and retry.
  --read-test      Also fetch the first file's camera thumbnail and its first 64 KiB.
  -v, --verbose    Show debug logs from OpenPTP and mtp-rs (RUST_LOG overrides this).
  -h, --help       Show this help.

The probe never writes to or deletes from the camera.";

const READ_TEST_BYTES: u32 = 64 * 1024;

#[derive(Debug)]
struct Args {
    id: Option<String>,
    /// `None` prints every file.
    list: Option<usize>,
    release: bool,
    read_test: bool,
    verbose: bool,
}

/// `Ok(None)` when help was asked for.
fn parse_args(mut raw: impl Iterator<Item = String>) -> Result<Option<Args>, String> {
    let mut args = Args {
        id: None,
        list: Some(20),
        release: false,
        read_test: false,
        verbose: false,
    };
    while let Some(arg) = raw.next() {
        match arg.as_str() {
            "-h" | "--help" => return Ok(None),
            "--id" => args.id = Some(raw.next().ok_or("--id needs a camera id")?),
            "--list" => {
                let value = raw.next().ok_or("--list needs a number or \"all\"")?;
                args.list = if value == "all" {
                    None
                } else {
                    Some(
                        value
                            .parse()
                            .map_err(|_| format!("--list: {value:?} isn't a number"))?,
                    )
                };
            }
            "--release" => args.release = true,
            "--read-test" => args.read_test = true,
            "-v" | "--verbose" => args.verbose = true,
            other => return Err(format!("unknown option {other:?}")),
        }
    }
    Ok(Some(args))
}

#[tokio::main]
async fn main() -> ExitCode {
    let args = match parse_args(std::env::args().skip(1)) {
        Ok(Some(args)) => args,
        Ok(None) => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Err(message) => {
            eprintln!("probe: {message}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    init_logging(args.verbose);
    match run(&args).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            print_error(&err, &args);
            ExitCode::FAILURE
        }
    }
}

fn init_logging(verbose: bool) {
    let default = if verbose {
        "warn,openptp_core=debug,mtp_rs=debug"
    } else {
        "warn"
    };
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new(default));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .init();
}

async fn run(args: &Args) -> Result<(), CoreError> {
    println!("OpenPTP probe (read-only)\n");

    let cameras = discovery::list_cameras()?;
    print_devices(&cameras);
    let summary = pick_camera(&cameras, args.id.as_deref())?;

    println!("\nOpening {} ({})...", summary.model, summary.id);
    let opts = OpenOptions {
        release_system_hold: args.release,
        demo_dir: None,
    };
    let started = Instant::now();
    let camera = PtpCamera::open(summary, &opts).await?;
    println!("  Connected in {}", seconds(started.elapsed()));

    let outcome = inspect(&camera, args).await;
    camera.close().await?;
    println!("\nClosed the session. Nothing on the camera was changed.");
    outcome
}

async fn inspect(camera: &PtpCamera, args: &Args) -> Result<(), CoreError> {
    print_device_info(camera.device_info());

    let details = camera.details().await?;
    let caps = &details.capabilities;
    println!("\nCapabilities");
    println!("  Delete over USB:  {}", yes_no(caps.can_delete));
    println!("  Partial reads:    {}", yes_no(caps.can_partial_read));
    println!("  Thumbnails:       {}", yes_no(caps.can_thumbnail));
    println!("  Upload:           {}", yes_no(caps.can_upload));
    println!(
        "  Cache key:        {}",
        match &camera.summary().serial {
            Some(serial) => camera.cache_key().replace(serial.as_str(), "<serial>"),
            None => camera.cache_key(),
        }
    );
    match details.battery_percent {
        Some(percent) => println!("  Battery:          {percent}%"),
        None => println!("  Battery:          not reported"),
    }

    println!("\nStorages ({})", details.storages.len());
    for storage in &details.storages {
        let kind = match storage.kind {
            StorageKind::Internal => "internal",
            StorageKind::Removable => "removable",
            StorageKind::Other => "other",
        };
        println!(
            "  {:#010x}  {:<18} {:<9}  {} free of {}  {}  {}",
            storage.id,
            storage.label,
            kind,
            size(storage.free_bytes),
            size(storage.capacity_bytes),
            if storage.read_only {
                "read-only"
            } else {
                "writable"
            },
            if storage.is_media {
                "media"
            } else {
                "not media"
            },
        );
    }

    let Some(storage) = details.storages.iter().find(|s| s.is_media) else {
        println!("\nNo media storage to list (is a card inserted?).");
        return Ok(());
    };
    println!("\nFiles on {} ({:#010x})", storage.label, storage.id);
    let live = std::io::stderr().is_terminal();
    let progress = move |p: CatalogProgress| {
        if live {
            eprint!(
                "\r  Scanned {} objects in {} folders...",
                group(u64::from(p.scanned)),
                p.folders_scanned
            );
        }
    };
    let started = Instant::now();
    let files = camera.list_files(storage.id, &progress).await?;
    let elapsed = started.elapsed();
    if live {
        eprint!("\r{:60}\r", "");
    }
    print_listing(&files, elapsed, args.list);

    if args.read_test {
        if let Some(first) = files.first() {
            read_test(camera, first).await?;
        }
    }
    Ok(())
}

fn print_devices(cameras: &[CameraSummary]) {
    println!("USB devices ({})", cameras.len());
    for camera in cameras {
        println!(
            "  {}  {:04x}:{:04x}  {}  serial {}  {}{}",
            camera.id,
            camera.vendor_id,
            camera.product_id,
            camera.model,
            serial_note(camera.serial.as_deref()),
            camera.usb_speed.as_deref().unwrap_or("speed unknown"),
            if camera.slow_link {
                "  SLOW LINK: check the cable and port"
            } else {
                ""
            },
        );
    }
}

/// Whether there is a serial number, without giving it away.
fn serial_note(serial: Option<&str>) -> &'static str {
    match serial.map(str::trim) {
        None | Some("") => "none",
        Some(_) => "reported (hidden)",
    }
}

fn pick_camera(cameras: &[CameraSummary], id: Option<&str>) -> Result<CameraSummary, CoreError> {
    let picked = match id {
        Some(id) => cameras.iter().find(|c| c.id == id),
        None => cameras.first(),
    };
    picked.cloned().ok_or_else(|| match id {
        Some(id) => CoreError::new(
            ErrorKind::NotFound,
            format!("No device with id {id} is connected."),
        ),
        None => CoreError::new(ErrorKind::NotFound, "No PTP/MTP cameras are connected."),
    })
}

fn print_device_info(info: &DeviceInfo) {
    println!("\nDevice info");
    println!("  Manufacturer:     {}", info.manufacturer);
    println!("  Model:            {}", info.model);
    println!("  Firmware:         {}", info.device_version);
    println!(
        "  Serial:           {}",
        serial_note(Some(&info.serial_number))
    );
    println!(
        "  PTP version:      {}.{:02}",
        info.standard_version / 100,
        info.standard_version % 100
    );
    println!(
        "  Vendor extension: id {:#010x}, version {}, {:?}",
        info.vendor_extension_id, info.vendor_extension_version, info.vendor_extension_desc
    );
    println!("  Functional mode:  {:#06x}", info.functional_mode);

    println!("\nOperations ({})", info.operations_supported.len());
    for op in &info.operations_supported {
        let code = u16::from(*op);
        println!("  0x{code:04X}  {}", operation_name(*op));
    }
    println!("\nEvents ({})", info.events_supported.len());
    for event in &info.events_supported {
        let code = u16::from(*event);
        println!("  0x{code:04X}  {}", event_name(*event));
    }
    println!(
        "\nDevice properties ({})",
        info.device_properties_supported.len()
    );
    for code in &info.device_properties_supported {
        println!("  0x{code:04X}  {}", property_name(*code));
    }
    println!("\nCapture formats ({})", info.capture_formats.len());
    for format in &info.capture_formats {
        let code = u16::from(*format);
        println!("  0x{code:04X}  {}", format_name(code));
    }
    println!("\nPlayback formats ({})", info.playback_formats.len());
    for format in &info.playback_formats {
        let code = u16::from(*format);
        println!("  0x{code:04X}  {}", format_name(code));
    }
}

fn print_listing(files: &[CameraFile], elapsed: Duration, limit: Option<usize>) {
    let folders: std::collections::BTreeSet<&str> =
        files.iter().map(|f| f.folder.as_str()).collect();
    let total: u64 = files.iter().map(|f| f.size).sum();
    let rate = files.len() as f64 / elapsed.as_secs_f64().max(0.001);
    println!(
        "  {} files in {} folders, {}, listed in {} ({rate:.0} files/s)",
        group(files.len() as u64),
        folders.len(),
        size(total),
        seconds(elapsed)
    );
    let mut formats: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
    for file in files {
        *formats.entry(format!("{:?}", file.format)).or_default() += 1;
    }
    let counts: Vec<String> = formats
        .iter()
        .map(|(name, n)| format!("{} {name}", group(*n as u64)))
        .collect();
    if !counts.is_empty() {
        println!("  By format: {}", counts.join(", "));
    }

    let shown = limit.unwrap_or(files.len()).min(files.len());
    if shown == 0 {
        return;
    }
    println!(
        "\n  {:<16} {:<14} {:>10}  {:<25} {:<25} {:<6} Flags",
        "Folder", "File", "Size", "Captured", "Modified", "Format"
    );
    for file in &files[..shown] {
        let mut flags: Vec<String> = Vec::new();
        if file.protected {
            flags.push("protected".into());
        }
        if file.has_thumbnail {
            flags.push("thumb".into());
        }
        if let (Some(w), Some(h)) = (file.width, file.height) {
            flags.push(format!("{w}x{h}"));
        }
        println!(
            "  {:<16} {:<14} {:>10}  {:<25} {:<25} {:<6} {}",
            if file.folder.is_empty() {
                "/"
            } else {
                &file.folder
            },
            file.filename,
            size(file.size),
            file.captured_at.as_deref().unwrap_or("-"),
            file.modified_at.as_deref().unwrap_or("-"),
            format_label(file.format),
            flags.join(" ")
        );
    }
    if shown < files.len() {
        println!(
            "  ({} more not shown; use --list all)",
            group((files.len() - shown) as u64)
        );
    }
}

async fn read_test(camera: &PtpCamera, file: &CameraFile) -> Result<(), CoreError> {
    println!("\nRead test ({}/{})", file.folder, file.filename);
    let started = Instant::now();
    match camera.camera_thumbnail(file.handle).await? {
        Some(thumb) => println!(
            "  Camera thumbnail: {} bytes ({}) in {}",
            group(thumb.len() as u64),
            magic(&thumb),
            seconds(started.elapsed())
        ),
        None => println!("  Camera thumbnail: none"),
    }
    let started = Instant::now();
    match camera.read_range(file.handle, 0, READ_TEST_BYTES).await {
        Ok(head) => println!(
            "  First {} KiB: {} bytes ({}) in {}",
            READ_TEST_BYTES / 1024,
            group(head.len() as u64),
            magic(&head),
            seconds(started.elapsed())
        ),
        Err(err) if err.kind == ErrorKind::Unsupported => {
            println!("  Partial read: {}", err.message)
        }
        Err(err) => return Err(err),
    }
    Ok(())
}

fn print_error(err: &CoreError, args: &Args) {
    eprintln!("\nprobe: {}", err.message);
    if let Some(detail) = &err.detail {
        for line in detail.lines() {
            eprintln!("  {line}");
        }
    }
    match err.kind {
        ErrorKind::ExclusiveAccess if !args.release => {
            eprintln!("\nRun again with --release to stop the process holding the camera.");
        }
        ErrorKind::Timeout | ErrorKind::Protocol if !args.verbose => {
            eprintln!("\nRun again with --verbose for the full PTP exchange.");
        }
        _ => {}
    }
}

fn operation_name(op: OperationCode) -> String {
    match op {
        OperationCode::Unknown(_) => "vendor operation".to_string(),
        named => format!("{named:?}"),
    }
}

fn event_name(event: EventCode) -> String {
    match u16::from(event) {
        0xC801 => "ObjectPropChanged (MTP)".to_string(),
        0xC802 => "ObjectPropDescChanged (MTP)".to_string(),
        0xC803 => "ObjectReferencesChanged (MTP)".to_string(),
        _ => match event {
            EventCode::Unknown(_) => "vendor event".to_string(),
            named => format!("{named:?}"),
        },
    }
}

fn property_name(code: u16) -> String {
    match code {
        0xD401 => "SynchronizationPartner (MTP)".to_string(),
        0xD402 => "DeviceFriendlyName (MTP)".to_string(),
        0xD403 => "Volume (MTP)".to_string(),
        0xD404 => "SupportedFormatsOrdered (MTP)".to_string(),
        0xD405 => "DeviceIcon (MTP)".to_string(),
        0xD406 => "SessionInitiatorVersionInfo (MTP)".to_string(),
        0xD407 => "PerceivedDeviceType (MTP)".to_string(),
        _ => match DevicePropertyCode::from(code) {
            DevicePropertyCode::Unknown(_) => "vendor property".to_string(),
            named => format!("{named:?}"),
        },
    }
}

/// Object format names as the PTP 1.1 and MTP 1.1 specs number them.
fn format_name(code: u16) -> &'static str {
    match code {
        0x3000 => "Undefined",
        0x3001 => "Association (folder)",
        0x3002 => "Script",
        0x3003 => "Executable",
        0x3004 => "Text",
        0x3005 => "HTML",
        0x3006 => "DPOF",
        0x3007 => "AIFF",
        0x3008 => "WAV",
        0x3009 => "MP3",
        0x300A => "AVI",
        0x300B => "MPEG",
        0x300C => "ASF",
        0x300D => "QuickTime",
        0x3800 => "Unknown image",
        0x3801 => "EXIF/JPEG",
        0x3802 => "TIFF/EP",
        0x3803 => "FlashPix",
        0x3804 => "BMP",
        0x3805 => "CIFF",
        0x3807 => "GIF",
        0x3808 => "JFIF",
        0x3809 => "PCD",
        0x380A => "PICT",
        0x380B => "PNG",
        0x380D => "TIFF",
        0x380E => "TIFF/IT",
        0x380F => "JPEG 2000",
        0x3810 => "JPEG 2000 extended",
        0x3811 => "DNG",
        0x3812 => "HEIF",
        0xB901 => "WMA",
        0xB902 => "OGG",
        0xB903 => "AAC",
        0xB904 => "Audible",
        0xB906 => "FLAC",
        0xB981 => "WMV",
        0xB982 => "MP4",
        0xB983 => "MP2",
        0xB984 => "3GP",
        _ => "vendor format",
    }
}

fn format_label(format: FileFormat) -> &'static str {
    match format {
        FileFormat::Jpeg => "JPEG",
        FileFormat::Dng => "DNG",
        FileFormat::Raw => "RAW",
        FileFormat::Heif => "HEIF",
        FileFormat::Tiff => "TIFF",
        FileFormat::Png => "PNG",
        FileFormat::Video => "video",
        FileFormat::Audio => "audio",
        FileFormat::Other => "other",
    }
}

fn magic(bytes: &[u8]) -> String {
    match bytes {
        [0xFF, 0xD8, ..] => "JPEG".to_string(),
        [b'I', b'I', 0x2A, 0x00, ..] | [b'M', b'M', 0x00, 0x2A, ..] => "TIFF/DNG".to_string(),
        [0x89, b'P', b'N', b'G', ..] => "PNG".to_string(),
        [_, _, _, _, b'f', b't', b'y', b'p', ..] => "ISO media (MOV/MP4/HEIF)".to_string(),
        [] => "empty".to_string(),
        other => {
            let head: Vec<String> = other.iter().take(4).map(|b| format!("{b:02x}")).collect();
            format!("starts {}", head.join(" "))
        }
    }
}

fn yes_no(value: bool) -> &'static str {
    if value {
        "yes"
    } else {
        "no"
    }
}

fn seconds(elapsed: Duration) -> String {
    format!("{:.2} s", elapsed.as_secs_f64())
}

/// Decimal units, as file managers show them.
fn size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "kB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1000.0 && unit < UNITS.len() - 1 {
        value /= 1000.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// 1910 as "1,910".
fn group(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}
