//! OpenPTP core: talk to PTP/MTP cameras over USB, build the photo catalogue, move files to the
//! computer safely, and crop pictures. No UI code here; the Tauri app in `src-tauri` is a thin
//! shell over this crate.

pub mod cache;
pub mod camera;
pub mod cancel;
pub mod catalog;
pub mod demo;
pub mod editing;
pub mod error;
pub mod imaging;
pub mod media;
pub mod model;
pub mod naming;
pub mod settings;
pub mod transfer;

pub use cancel::CancelToken;
pub use error::{CoreError, CoreResult, ErrorKind};
