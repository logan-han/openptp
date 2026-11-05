//! Diagnostic for cameras that don't list DeleteObject among their supported operations.
//!
//! cargo run -p openptp-core --example delete_test -- --file NAME [--delete] [--initiator TEXT] [--proplist]
//!
//! Prints the camera's DeviceInfo, then looks for exactly one object named NAME (case-insensitive)
//! on every storage. Without --delete it only reads. With --delete it sends DeleteObject for that
//! one object, whatever the camera advertises, then checks whether the object is gone. It refuses
//! to delete unless exactly one object matches. --initiator first writes the MTP Session Initiator
//! Version Info property (0xD406), which Windows sets on connect, and shows whether the camera's
//! advertised operations change. --proplist times GetObjectPropList (read-only).

use std::process::ExitCode;
use std::time::{Duration, Instant};

use mtp_rs::ptp::{
    DeviceInfo, DevicePropertyCode, ObjectHandle, ObjectInfo, PropertyValue, PtpDevice, PtpError,
    PtpSession,
};

const DELETE_OBJECT: u16 = 0x100B;
const SESSION_INITIATOR_INFO: u16 = 0xD406;

struct Args {
    file: String,
    delete: bool,
    initiator: Option<String>,
    proplist: bool,
}

fn parse_args() -> Result<Args, String> {
    let mut raw = std::env::args().skip(1);
    let mut args = Args {
        file: String::new(),
        delete: false,
        initiator: None,
        proplist: false,
    };
    while let Some(arg) = raw.next() {
        match arg.as_str() {
            "--file" => args.file = raw.next().ok_or("--file needs a file name")?,
            "--delete" => args.delete = true,
            "--initiator" => args.initiator = Some(raw.next().ok_or("--initiator needs text")?),
            "--proplist" => args.proplist = true,
            other => return Err(format!("unknown option {other:?}")),
        }
    }
    if args.file.is_empty() {
        return Err("--file NAME is required (the exact name of a throwaway photo)".into());
    }
    Ok(args)
}

#[tokio::main]
async fn main() -> ExitCode {
    let args = match parse_args() {
        Ok(args) => args,
        Err(message) => {
            eprintln!("delete_test: {message}");
            return ExitCode::from(2);
        }
    };
    match run(&args).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("\ndelete_test: {message}");
            ExitCode::FAILURE
        }
    }
}

fn hex_ops(info: &DeviceInfo) -> Vec<String> {
    info.operations_supported
        .iter()
        .map(|op| format!("{:#06X}", u16::from(*op)))
        .collect()
}

fn lists(info: &DeviceInfo, code: u16) -> bool {
    info.operations_supported
        .iter()
        .any(|op| u16::from(*op) == code)
}

fn describe(err: &PtpError) -> String {
    match err {
        PtpError::Protocol { code, operation } => {
            format!(
                "camera answered {code:?} ({:#06X}) to {operation:?}",
                u16::from(*code)
            )
        }
        other => format!("{other}"),
    }
}

async fn run(args: &Args) -> Result<(), String> {
    let devices =
        PtpDevice::list_devices().map_err(|e| format!("listing USB devices failed: {e}"))?;
    if devices.is_empty() {
        return Err("no PTP/MTP camera is connected".into());
    }
    for d in &devices {
        println!(
            "Found {:04x}:{:04x} {} at location {:#x}",
            d.vendor_id,
            d.product_id,
            d.product.as_deref().unwrap_or("(no name)"),
            d.location_id
        );
    }
    let pick = devices
        .iter()
        .find(|d| d.vendor_id == 0x25fb)
        .unwrap_or(&devices[0]);
    let device = PtpDevice::open_by_location_with_timeout(pick.location_id, Duration::from_secs(10))
        .await
        .map_err(|e| {
            if e.is_exclusive_access() {
                "another process holds the camera (on macOS usually ptpcamerad: quit Image Capture and Photos, or run `killall ptpcamerad` and try again straight away)".to_string()
            } else {
                format!("couldn't open the camera: {e}")
            }
        })?;
    let session = device
        .open_session()
        .await
        .map_err(|e| format!("OpenSession failed: {}", describe(&e)))?;

    let info = session
        .get_device_info()
        .await
        .map_err(|e| format!("GetDeviceInfo failed: {}", describe(&e)))?;
    print_device_info(&info);

    let target = find_target(&session, &args.file).await?;

    if args.proplist {
        proplist_test(&session, target.0).await;
    }

    if let Some(text) = &args.initiator {
        initiator_test(&session, text).await;
    }

    if !args.delete {
        println!(
            "\nRead-only run: add --delete to send DeleteObject for {} (handle {:#010X}).",
            args.file, target.0
        );
        let _ = session.close().await;
        return Ok(());
    }

    println!(
        "\nSending DeleteObject for {} (handle {:#010X})...",
        target.1.filename, target.0
    );
    let started = Instant::now();
    match session.delete_object(ObjectHandle(target.0)).await {
        Ok(()) => println!("  DeleteObject: OK ({} ms)", started.elapsed().as_millis()),
        Err(e) => println!("  DeleteObject: {}", describe(&e)),
    }
    match session.get_object_info(ObjectHandle(target.0)).await {
        Ok(info) => println!(
            "  The object is still there: {} ({} bytes)",
            info.filename, info.size
        ),
        Err(e) => println!("  The object is gone (GetObjectInfo: {})", describe(&e)),
    }
    let _ = session.close().await;
    Ok(())
}

fn print_device_info(info: &DeviceInfo) {
    println!("\nDeviceInfo");
    println!("  Model:            {} {}", info.manufacturer, info.model);
    println!("  Firmware:         {}", info.device_version);
    println!(
        "  Vendor extension: {:#010X} v{} {:?}",
        info.vendor_extension_id, info.vendor_extension_version, info.vendor_extension_desc
    );
    println!("  Functional mode:  {:#06X}", info.functional_mode);
    println!(
        "  Operations ({}):  {}",
        info.operations_supported.len(),
        hex_ops(info).join(" ")
    );
    println!(
        "  Lists DeleteObject (0x100B): {}",
        lists(info, DELETE_OBJECT)
    );
    println!(
        "  Lists GetObjectPropList (0x9805): {}",
        lists(info, 0x9805)
    );
    let props: Vec<String> = info
        .device_properties_supported
        .iter()
        .map(|p| format!("{p:#06X}"))
        .collect();
    println!("  Device properties ({}): {}", props.len(), props.join(" "));
    let events: Vec<String> = info
        .events_supported
        .iter()
        .map(|e| format!("{:#06X}", u16::from(*e)))
        .collect();
    println!("  Events ({}): {}", events.len(), events.join(" "));
}

/// Read every object's info and return the one object whose name matches, newest first so the
/// throwaway shot is found early (the full scan still runs to make sure the name is unique).
async fn find_target(session: &PtpSession, name: &str) -> Result<(u32, ObjectInfo), String> {
    let storages = session
        .get_storage_ids()
        .await
        .map_err(|e| format!("GetStorageIDs failed: {}", describe(&e)))?;
    let mut matches: Vec<(u32, ObjectInfo)> = Vec::new();
    for storage in storages {
        let mut handles = session
            .get_object_handles(storage, None, None)
            .await
            .map_err(|e| format!("GetObjectHandles failed: {}", describe(&e)))?;
        handles.sort_by_key(|h| std::cmp::Reverse(h.0));
        println!(
            "\nStorage {:#010X}: {} objects listed; looking for {name}...",
            storage.0,
            handles.len()
        );
        let started = Instant::now();
        for (i, handle) in handles.iter().enumerate() {
            match session.get_object_info(*handle).await {
                Ok(info) if info.filename.eq_ignore_ascii_case(name) => {
                    println!(
                        "  Match: handle {:#010X}, {} bytes, created {:?}, protection {:?}, parent {:#010X}, format {:?}",
                        handle.0, info.size, info.created, info.protection_status, info.parent.0, info.format
                    );
                    matches.push((handle.0, info));
                }
                Ok(_) => {}
                Err(e) => println!(
                    "  Couldn't read handle {:#010X}: {}",
                    handle.0,
                    describe(&e)
                ),
            }
            if (i + 1) % 250 == 0 {
                println!(
                    "  ...{} read in {:.1} s",
                    i + 1,
                    started.elapsed().as_secs_f32()
                );
            }
        }
        println!(
            "  Read {} objects in {:.1} s",
            handles.len(),
            started.elapsed().as_secs_f32()
        );
    }
    match matches.len() {
        1 => Ok(matches.remove(0)),
        0 => Err(format!("no object is named {name}; nothing was changed")),
        n => Err(format!(
            "{n} objects are named {name}; refusing to touch any of them"
        )),
    }
}

async fn proplist_test(session: &PtpSession, handle: u32) {
    println!("\nGetObjectPropList (read-only)");
    let started = Instant::now();
    match session
        .get_object_prop_list(ObjectHandle(handle), None, None, 0, 0)
        .await
    {
        Ok(data) => println!(
            "  One object: {} bytes in {} ms",
            data.len(),
            started.elapsed().as_millis()
        ),
        Err(e) => println!("  One object: {}", describe(&e)),
    }
    let started = Instant::now();
    match session
        .get_object_prop_list(ObjectHandle::ALL, None, None, 0, 0)
        .await
    {
        Ok(data) => println!(
            "  Every object: {} bytes in {} ms",
            data.len(),
            started.elapsed().as_millis()
        ),
        Err(e) => println!("  Every object: {}", describe(&e)),
    }
}

async fn initiator_test(session: &PtpSession, text: &str) {
    let code = DevicePropertyCode::from(SESSION_INITIATOR_INFO);
    println!("\nSession Initiator Version Info (0xD406)");
    match session.get_device_prop_value(code).await {
        Ok(raw) => println!("  Current raw value: {} bytes", raw.len()),
        Err(e) => println!("  Reading it: {}", describe(&e)),
    }
    match session
        .set_device_prop_value_typed(code, &PropertyValue::String(text.to_string()))
        .await
    {
        Ok(()) => println!("  Set to {text:?}: OK"),
        Err(e) => println!("  Setting it: {}", describe(&e)),
    }
    match session.get_device_info().await {
        Ok(info) => println!(
            "  DeviceInfo now lists DeleteObject: {} ({} operations)",
            lists(&info, DELETE_OBJECT),
            info.operations_supported.len()
        ),
        Err(e) => println!("  Re-reading DeviceInfo: {}", describe(&e)),
    }
}
