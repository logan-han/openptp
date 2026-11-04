//! Turning `mtp-rs` failures into [`CoreError`]: a plain sentence for the user in `message`,
//! the technical part (PTP response code, USB error) in `detail`.

use mtp_rs::ptp::{OperationCode, PtpError, ResponseCode, UsbError};

use crate::error::{CoreError, ErrorKind};

pub(crate) const DISCONNECTED: &str = "The camera was disconnected.";
pub(crate) const NOT_RESPONDING: &str =
    "The camera isn't responding. Switch it off and on again, or unplug and reconnect it.";
pub(crate) const PERMISSION_DENIED: &str = "Your user isn't allowed to access the camera over USB.";
pub(crate) const TIMED_OUT: &str = "The camera didn't respond in time.";
pub(crate) const BUSY: &str = "The camera is busy. Try again in a moment.";
pub(crate) const WRITE_PROTECTED: &str = "This file is protected on the camera.";
pub(crate) const FILE_GONE: &str = "The file is no longer on the camera.";
pub(crate) const CANT_DELETE: &str = "This camera doesn't allow deleting files over USB.";
const CAMERA_CANCELLED: &str = "The camera cancelled the transfer.";
const SESSION_CLOSED: &str = "The camera closed the connection. Connect to it again.";
const LINK_FAILED: &str = "Communication with the camera failed.";

/// What the user is told when another process holds the USB interface.
pub(crate) fn exclusive_access_message() -> &'static str {
    if cfg!(target_os = "macos") {
        "macOS's Image Capture service (ptpcamerad) is using the camera."
    } else if cfg!(target_os = "linux") {
        "Another app, usually the file manager, has the camera open."
    } else {
        "Another app is using the camera."
    }
}

pub(crate) fn disconnected() -> CoreError {
    CoreError::new(ErrorKind::Disconnected, DISCONNECTED)
}

pub(crate) fn exclusive_access() -> CoreError {
    CoreError::new(ErrorKind::ExclusiveAccess, exclusive_access_message())
}

/// The exclusive-access error for `holder` ("name (pid N)", several joined by ", "): the
/// system's camera service or the file manager gets the usual sentence, another app is named.
pub(crate) fn exclusive_access_by(holder: Option<&str>) -> CoreError {
    let app = holder
        .into_iter()
        .flat_map(|text| text.split(", "))
        .find_map(|one| {
            let (name, _) = one.split_once(" (pid ")?;
            let name = name.trim();
            (!name.is_empty() && !is_system_holder(name)).then_some(name)
        });
    match app {
        Some(name) => CoreError::new(
            ErrorKind::ExclusiveAccess,
            format!("{name} is using the camera. Quit it, then connect again."),
        ),
        None => exclusive_access(),
    }
}

/// The services that claim cameras for the system: macOS Image Capture, and the helpers of
/// the GNOME and KDE file managers.
fn is_system_holder(name: &str) -> bool {
    crate::camera::release::is_macos_camera_service(name)
        || matches!(
            name,
            "gvfsd-gphoto2" | "gvfsd-mtp" | "kioworker" | "kioslave5" | "kiod5" | "kiod6"
        )
}

pub(crate) fn permission_denied() -> CoreError {
    CoreError::new(ErrorKind::PermissionDenied, PERMISSION_DENIED)
}

pub(crate) fn not_responding() -> CoreError {
    CoreError::new(ErrorKind::Timeout, NOT_RESPONDING)
}

pub(crate) fn cant_delete() -> CoreError {
    CoreError::unsupported(CANT_DELETE)
        .with_detail("DeleteObject (0x100B) isn't in the camera's supported operations")
}

pub(crate) fn no_partial_reads() -> CoreError {
    CoreError::unsupported("This camera can't read part of a file over USB.").with_detail(
        "Neither GetPartialObject (0x101B) nor GetPartialObject64 (0x95C1) is supported",
    )
}

pub(crate) fn partial_read_too_far(offset: u64) -> CoreError {
    CoreError::unsupported("This camera can't read that far into a file over USB.").with_detail(
        format!("Offset {offset} needs GetPartialObject64 (0x95C1), which the camera lacks"),
    )
}

/// "GeneralError (0x2002)", or just the hex for vendor codes the library doesn't name.
pub(crate) fn response_code_name(code: ResponseCode) -> String {
    let raw = u16::from(code);
    match code {
        ResponseCode::Unknown(_) => format!("response 0x{raw:04X}"),
        named => format!("{named:?} (0x{raw:04X})"),
    }
}

/// "GetObjectInfo (0x1008)", or just the hex for vendor operations.
pub(crate) fn operation_name(operation: OperationCode) -> String {
    let raw = u16::from(operation);
    match operation {
        OperationCode::Unknown(_) => format!("operation 0x{raw:04X}"),
        named => format!("{named:?} (0x{raw:04X})"),
    }
}

/// Map a PTP response code the camera sent for `operation`.
fn from_response(code: ResponseCode, operation: OperationCode) -> CoreError {
    let detail = format!(
        "{} during {}",
        response_code_name(code),
        operation_name(operation)
    );
    let (kind, message) = match code {
        ResponseCode::DeviceBusy => (ErrorKind::Busy, BUSY),
        ResponseCode::InvalidObjectHandle => (ErrorKind::NotFound, FILE_GONE),
        ResponseCode::InvalidParentObject => (
            ErrorKind::NotFound,
            "That folder is no longer on the camera.",
        ),
        ResponseCode::InvalidStorageId => (
            ErrorKind::NotFound,
            "That storage isn't available on the camera any more.",
        ),
        ResponseCode::NoThumbnailPresent => (
            ErrorKind::NotFound,
            "The camera has no thumbnail for this file.",
        ),
        ResponseCode::ObjectWriteProtected
        | ResponseCode::StoreReadOnly
        | ResponseCode::AccessDenied => (ErrorKind::WriteProtected, WRITE_PROTECTED),
        ResponseCode::OperationNotSupported | ResponseCode::ParameterNotSupported => {
            (ErrorKind::Unsupported, "The camera doesn't support this.")
        }
        ResponseCode::SessionNotOpen => (ErrorKind::Disconnected, SESSION_CLOSED),
        // The camera called this transaction off. OpenPTP's own cancels never get here (they
        // stop between transactions, or `mtp-rs` takes the reply), so this isn't the user
        // cancelling: the file fails and a job carries on with the next one.
        ResponseCode::TransactionCancelled => (ErrorKind::Protocol, CAMERA_CANCELLED),
        ResponseCode::StoreFull | ResponseCode::ObjectTooLarge => {
            (ErrorKind::Protocol, "The camera's storage is full.")
        }
        _ => (ErrorKind::Protocol, "The camera reported an error."),
    };
    CoreError::new(kind, message).with_detail(detail)
}

/// A failure the OS reported for a USB operation. `mtp-rs` keeps the USB error kind private and
/// sorts it only when converting to its neutral error, so classify through that conversion.
fn from_usb(usb: UsbError) -> CoreError {
    let detail = format!("USB error: {usb}");
    match mtp_rs::Error::from(PtpError::Usb(usb)) {
        mtp_rs::Error::ExclusiveAccess => exclusive_access().with_detail(detail),
        mtp_rs::Error::PermissionDenied => permission_denied().with_detail(detail),
        mtp_rs::Error::Disconnected => disconnected().with_detail(detail),
        mtp_rs::Error::Unsupported => {
            CoreError::unsupported("This computer can't talk to the camera over USB this way.")
                .with_detail(detail)
        }
        _ => CoreError::new(ErrorKind::Protocol, LINK_FAILED).with_detail(detail),
    }
}

impl From<PtpError> for CoreError {
    fn from(err: PtpError) -> Self {
        let text = err.to_string();
        match err {
            PtpError::Protocol { code, operation } => from_response(code, operation),
            PtpError::Usb(usb) => from_usb(usb),
            PtpError::Io(io) if io.kind() == std::io::ErrorKind::PermissionDenied => {
                permission_denied().with_detail(text)
            }
            PtpError::Io(_) => CoreError::new(ErrorKind::Protocol, LINK_FAILED).with_detail(text),
            PtpError::InvalidData { .. } => CoreError::new(
                ErrorKind::Protocol,
                "The camera sent a reply OpenPTP couldn't understand.",
            )
            .with_detail(text),
            PtpError::Timeout => CoreError::new(ErrorKind::Timeout, TIMED_OUT).with_detail(text),
            PtpError::Disconnected => disconnected().with_detail(text),
            PtpError::SessionNotOpen => {
                CoreError::new(ErrorKind::Disconnected, SESSION_CLOSED).with_detail(text)
            }
            PtpError::NoDevice => {
                CoreError::new(ErrorKind::NotFound, DISCONNECTED).with_detail(text)
            }
            PtpError::Cancelled => CoreError::cancelled().with_detail(text),
            PtpError::StringTooLong { .. } => {
                CoreError::invalid_input("That name is too long for the camera.").with_detail(text)
            }
            // The library reset a wedged device, so this session is gone; reconnecting fixes it.
            PtpError::DeviceReset => CoreError::new(
                ErrorKind::Disconnected,
                "The camera stopped responding and was reset. Connect to it again.",
            )
            .with_detail(text),
            _ => CoreError::new(ErrorKind::Protocol, LINK_FAILED).with_detail(text),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn protocol(code: ResponseCode, operation: OperationCode) -> CoreError {
        CoreError::from(PtpError::Protocol { code, operation })
    }

    #[test]
    fn busy_and_missing_objects() {
        let busy = protocol(ResponseCode::DeviceBusy, OperationCode::GetObjectInfo);
        assert_eq!(busy.kind, ErrorKind::Busy);
        assert_eq!(busy.message, BUSY);

        let gone = protocol(
            ResponseCode::InvalidObjectHandle,
            OperationCode::DeleteObject,
        );
        assert_eq!(gone.kind, ErrorKind::NotFound);
        assert_eq!(gone.message, FILE_GONE);

        let storage = protocol(
            ResponseCode::InvalidStorageId,
            OperationCode::GetObjectHandles,
        );
        assert_eq!(storage.kind, ErrorKind::NotFound);
    }

    #[test]
    fn protection_codes_are_write_protected() {
        for code in [
            ResponseCode::ObjectWriteProtected,
            ResponseCode::StoreReadOnly,
            ResponseCode::AccessDenied,
        ] {
            let err = protocol(code, OperationCode::DeleteObject);
            assert_eq!(err.kind, ErrorKind::WriteProtected, "{code:?}");
            assert_eq!(err.message, WRITE_PROTECTED);
        }
    }

    #[test]
    fn other_response_codes_carry_name_and_hex() {
        let err = protocol(ResponseCode::GeneralError, OperationCode::GetObjectInfo);
        assert_eq!(err.kind, ErrorKind::Protocol);
        assert_eq!(err.message, "The camera reported an error.");
        assert_eq!(
            err.detail.as_deref(),
            Some("GeneralError (0x2002) during GetObjectInfo (0x1008)")
        );

        let vendor = protocol(ResponseCode::from(0xA001), OperationCode::from(0x9101));
        assert_eq!(vendor.kind, ErrorKind::Protocol);
        assert_eq!(
            vendor.detail.as_deref(),
            Some("response 0xA001 during operation 0x9101")
        );
    }

    #[test]
    fn unsupported_and_session_codes() {
        let err = protocol(ResponseCode::OperationNotSupported, OperationCode::GetThumb);
        assert_eq!(err.kind, ErrorKind::Unsupported);

        let closed = protocol(ResponseCode::SessionNotOpen, OperationCode::GetStorageIds);
        assert_eq!(closed.kind, ErrorKind::Disconnected);
        assert!(closed.is_disconnect());
    }

    #[test]
    fn a_cancel_from_the_camera_is_a_camera_error() {
        // Only the user's own cancel may stop a job; this one fails the file in hand.
        let cancelled = protocol(
            ResponseCode::TransactionCancelled,
            OperationCode::GetPartialObject,
        );
        assert!(!cancelled.is_cancelled());
        assert_eq!(cancelled.kind, ErrorKind::Protocol);
        assert_eq!(cancelled.message, "The camera cancelled the transfer.");
        assert_eq!(
            cancelled.detail.as_deref(),
            Some("TransactionCancelled (0x201F) during GetPartialObject (0x101B)")
        );
        assert!(!super::super::walk::is_fatal(&cancelled));
        assert!(!crate::media::ends_pipeline(&cancelled));
    }

    #[test]
    fn transport_failures() {
        let timeout = CoreError::from(PtpError::Timeout);
        assert_eq!(timeout.kind, ErrorKind::Timeout);
        assert_eq!(timeout.message, TIMED_OUT);

        let gone = CoreError::from(PtpError::Disconnected);
        assert_eq!(gone.kind, ErrorKind::Disconnected);
        assert_eq!(gone.message, DISCONNECTED);

        let reset = CoreError::from(PtpError::DeviceReset);
        assert!(reset.is_disconnect());

        let missing = CoreError::from(PtpError::NoDevice);
        assert_eq!(missing.kind, ErrorKind::NotFound);
        assert_eq!(missing.message, DISCONNECTED);

        let session = CoreError::from(PtpError::SessionNotOpen);
        assert!(session.is_disconnect());

        assert!(CoreError::from(PtpError::Cancelled).is_cancelled());
    }

    #[test]
    fn io_permission_errors_are_permission_denied() {
        let denied = CoreError::from(PtpError::Io(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "Access denied",
        )));
        assert_eq!(denied.kind, ErrorKind::PermissionDenied);
        assert_eq!(denied.message, PERMISSION_DENIED);

        let stall = CoreError::from(PtpError::Io(std::io::Error::other("endpoint stalled")));
        assert_eq!(stall.kind, ErrorKind::Protocol);
        assert!(stall.detail.unwrap().contains("endpoint stalled"));
    }

    #[test]
    fn unreadable_replies_and_long_names() {
        let garbled = CoreError::from(PtpError::invalid_data("Transaction ID mismatch"));
        assert_eq!(garbled.kind, ErrorKind::Protocol);
        assert!(garbled.detail.unwrap().contains("Transaction ID mismatch"));

        let long = CoreError::from(PtpError::StringTooLong { units: 300 });
        assert_eq!(long.kind, ErrorKind::InvalidInput);
    }

    #[test]
    fn exclusive_access_names_another_app_holding_the_camera() {
        let usual = exclusive_access_message();
        for holder in [
            None,
            Some("ptpcamerad (pid 523)"),
            Some("gvfsd-gphoto2 (pid 11), kioworker (pid 21)"),
            // A kernel driver isn't an app to quit.
            Some("AppleUSBStillImageDriver"),
        ] {
            let err = exclusive_access_by(holder);
            assert_eq!(err.kind, ErrorKind::ExclusiveAccess);
            assert_eq!(err.message, usual, "{holder:?}");
        }
        let err = exclusive_access_by(Some("Photo Editor (pid 812)"));
        assert_eq!(err.kind, ErrorKind::ExclusiveAccess);
        assert_eq!(
            err.message,
            "Photo Editor is using the camera. Quit it, then connect again."
        );
        let mixed = exclusive_access_by(Some("kiod6 (pid 22), darktable (pid 900)"));
        assert!(mixed.message.starts_with("darktable is using the camera"));
    }

    #[test]
    fn exclusive_access_message_names_the_platform_holder() {
        let message = exclusive_access_message();
        if cfg!(target_os = "macos") {
            assert!(message.contains("ptpcamerad"));
        } else if cfg!(target_os = "linux") {
            assert!(message.contains("file manager"));
        }
        assert_eq!(exclusive_access().kind, ErrorKind::ExclusiveAccess);
    }

    #[test]
    fn messages_avoid_em_dashes() {
        for message in [
            DISCONNECTED,
            NOT_RESPONDING,
            PERMISSION_DENIED,
            TIMED_OUT,
            BUSY,
            WRITE_PROTECTED,
            FILE_GONE,
            CANT_DELETE,
            CAMERA_CANCELLED,
            SESSION_CLOSED,
            LINK_FAILED,
            exclusive_access_message(),
        ] {
            assert!(!message.contains('\u{2014}'), "{message}");
            assert!(message.ends_with('.'), "{message}");
        }
    }
}
