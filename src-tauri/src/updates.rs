//! In-app updates: whether this copy may update itself, and the commands the UI uses besides
//! the updater plugin's own.
//!
//! The updater plugin (`tauri-plugin-updater`) reads `latest.json` from the newest GitHub
//! release, then downloads, verifies and installs the update; the UI drives it
//! (`src/lib/backend/tauri.ts`) and restarts the app through `tauri-plugin-process`. The plugin
//! is only registered when [`Updates::detect`] finds no reason to leave it out:
//!
//! - the self-test, which must never reach the network or replace the app it is testing;
//! - development builds (debug builds and `tauri dev`), which aren't a release;
//! - Flatpak, which updates the app itself, and whose `/app` is read-only;
//! - a copy that doesn't run from a package a release ships (the macOS .app, the AppImage,
//!   the .deb or the .rpm), such as a build from source: on Linux the updater would write the
//!   AppImage over its program, and a distribution's package is updated by its package manager.

use std::ffi::OsString;
use std::path::Path;

use openptp_core::CoreError;
use serde::Serialize;
use tauri::{AppHandle, State};
use tracing::{info, warn};

/// Why this copy doesn't update itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum UpdatesOff {
    /// Started with `OPENPTP_SELFTEST`.
    SelfTest,
    /// A debug build, or `tauri dev`.
    Development,
    /// Running in a Flatpak, which delivers its own updates.
    Flatpak,
    /// Not running from a package a release ships.
    Unpackaged,
}

/// The kind of release package this copy runs from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Package {
    /// The macOS app (from the disk image or Homebrew).
    App,
    AppImage,
    Deb,
    Rpm,
}

/// What `app_info` tells the UI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppInfo {
    pub version: String,
    /// The package this copy runs from; `None` for a build from source.
    pub package: Option<Package>,
    /// Why this copy doesn't update itself; `None` when it does.
    pub updates_off: Option<UpdatesOff>,
}

/// What [`Updates::detect`] looks at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Conditions {
    pub self_test: bool,
    pub development: bool,
    pub flatpak: bool,
    pub package: Option<Package>,
}

/// Managed by Tauri: decided once, when the app starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Updates {
    pub package: Option<Package>,
    pub off: Option<UpdatesOff>,
}

impl Updates {
    /// Look at this process: `self_test` says whether the self-test is running.
    pub fn detect(self_test: bool) -> Updates {
        Updates::decide(Conditions {
            self_test,
            development: cfg!(debug_assertions) || tauri::is_dev(),
            flatpak: in_flatpak(),
            package: current_package(),
        })
    }

    /// The first reason that applies, in the order the module documentation lists them.
    pub fn decide(conditions: Conditions) -> Updates {
        let off = if conditions.self_test {
            Some(UpdatesOff::SelfTest)
        } else if conditions.development {
            Some(UpdatesOff::Development)
        } else if conditions.flatpak {
            Some(UpdatesOff::Flatpak)
        } else if conditions.package.is_none() {
            Some(UpdatesOff::Unpackaged)
        } else {
            None
        };
        Updates {
            package: conditions.package,
            off,
        }
    }

    /// Whether the updater plugin runs.
    pub fn enabled(&self) -> bool {
        self.off.is_none()
    }

    /// One line in the log at startup. Call after logging is set up.
    pub fn log(&self) {
        match self.off {
            None => info!(package = ?self.package, "in-app updates are on"),
            Some(reason) => info!(?reason, package = ?self.package, "in-app updates are off"),
        }
    }
}

/// Flatpak sets `FLATPAK_ID` and mounts `/.flatpak-info` in every sandbox.
fn in_flatpak() -> bool {
    flatpak_signs(
        std::env::var_os("FLATPAK_ID"),
        Path::new("/.flatpak-info").exists(),
    )
}

fn flatpak_signs(flatpak_id: Option<OsString>, info_file: bool) -> bool {
    flatpak_id.is_some_and(|id| !id.is_empty()) || info_file
}

/// The release package this process runs from. The Tauri bundler marks the program inside each
/// Linux package with the package's kind; a macOS app is a folder the program sits in.
fn current_package() -> Option<Package> {
    #[cfg(target_os = "macos")]
    {
        std::env::current_exe()
            .ok()
            .filter(|exe| in_app_bundle(exe))
            .map(|_| Package::App)
    }
    #[cfg(target_os = "linux")]
    {
        use tauri::utils::config::BundleType;
        match tauri::utils::platform::bundle_type() {
            Some(BundleType::AppImage) => Some(Package::AppImage),
            Some(BundleType::Deb) => Some(Package::Deb),
            Some(BundleType::Rpm) => Some(Package::Rpm),
            _ => None,
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        None
    }
}

/// `<something>.app/Contents/MacOS/<program>`: the only place the updater can replace the app
/// from.
#[cfg(any(target_os = "macos", test))]
fn in_app_bundle(exe: &Path) -> bool {
    let mut folders = exe.ancestors().skip(1);
    let (Some(macos), Some(contents), Some(app)) = (folders.next(), folders.next(), folders.next())
    else {
        return false;
    };
    macos.file_name() == Some("MacOS".as_ref())
        && contents.file_name() == Some("Contents".as_ref())
        && app.extension() == Some("app".as_ref())
}

/// The version, the package and whether this copy updates itself.
#[tauri::command]
pub async fn app_info(app: AppHandle, updates: State<'_, Updates>) -> Result<AppInfo, CoreError> {
    Ok(AppInfo {
        version: app.package_info().version.to_string(),
        package: updates.package,
        updates_off: updates.off,
    })
}

/// The longest stage name and problem [`log_update_problem`] writes.
const STAGE_LIMIT: usize = 40;
const PROBLEM_LIMIT: usize = 2000;

/// Write a problem the UI ran into while checking for or installing an update to the log. The
/// daily check stays quiet in the UI, so the log is the only place its problems show.
#[tauri::command]
pub async fn log_update_problem(stage: String, problem: String) -> Result<(), CoreError> {
    warn!(
        stage = %clip(&stage, STAGE_LIMIT),
        problem = %clip(&problem, PROBLEM_LIMIT),
        "update problem"
    );
    Ok(())
}

/// At most `limit` characters of `text`, on one line.
fn clip(text: &str, limit: usize) -> String {
    let one_line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match one_line.char_indices().nth(limit) {
        Some((end, _)) => format!("{}…", &one_line[..end]),
        None => one_line,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RELEASE: Conditions = Conditions {
        self_test: false,
        development: false,
        flatpak: false,
        package: Some(Package::AppImage),
    };

    #[test]
    fn a_release_package_updates_itself() {
        for package in [Package::App, Package::AppImage, Package::Deb, Package::Rpm] {
            let updates = Updates::decide(Conditions {
                package: Some(package),
                ..RELEASE
            });
            assert_eq!(updates.off, None);
            assert!(updates.enabled());
            assert_eq!(updates.package, Some(package));
        }
    }

    #[test]
    fn the_self_test_development_builds_flatpak_and_source_builds_never_do() {
        let off = |conditions: Conditions| Updates::decide(conditions).off;
        assert_eq!(
            off(Conditions {
                self_test: true,
                ..RELEASE
            }),
            Some(UpdatesOff::SelfTest)
        );
        assert_eq!(
            off(Conditions {
                development: true,
                ..RELEASE
            }),
            Some(UpdatesOff::Development)
        );
        assert_eq!(
            off(Conditions {
                flatpak: true,
                ..RELEASE
            }),
            Some(UpdatesOff::Flatpak)
        );
        assert_eq!(
            off(Conditions {
                package: None,
                ..RELEASE
            }),
            Some(UpdatesOff::Unpackaged)
        );
        // A Flatpak made from the .deb still carries the .deb's mark.
        assert_eq!(
            off(Conditions {
                flatpak: true,
                package: Some(Package::Deb),
                ..RELEASE
            }),
            Some(UpdatesOff::Flatpak)
        );
        // The self-test says so first, whatever else applies.
        assert_eq!(
            off(Conditions {
                self_test: true,
                development: true,
                flatpak: true,
                package: None,
            }),
            Some(UpdatesOff::SelfTest)
        );
    }

    #[test]
    fn flatpak_is_recognised_by_its_id_or_its_info_file() {
        assert!(flatpak_signs(Some("life.han.openptp".into()), false));
        assert!(flatpak_signs(None, true));
        assert!(!flatpak_signs(Some(OsString::new()), false));
        assert!(!flatpak_signs(None, false));
    }

    #[test]
    fn only_a_program_inside_an_app_bundle_counts_as_the_macos_app() {
        assert!(in_app_bundle(Path::new(
            "/Applications/OpenPTP.app/Contents/MacOS/openptp"
        )));
        assert!(in_app_bundle(Path::new(
            "/Users/sam/Applications/OpenPTP.app/Contents/MacOS/openptp"
        )));
        assert!(!in_app_bundle(Path::new(
            "/Users/sam/openptp/target/release/openptp"
        )));
        assert!(!in_app_bundle(Path::new(
            "/Applications/OpenPTP/Contents/MacOS/openptp"
        )));
        assert!(!in_app_bundle(Path::new("/Contents/MacOS/openptp")));
        assert!(!in_app_bundle(Path::new("openptp")));
    }

    #[test]
    fn app_info_is_camel_case_for_the_ui() {
        let info = AppInfo {
            version: "0.2.0".into(),
            package: Some(Package::AppImage),
            updates_off: Some(UpdatesOff::SelfTest),
        };
        assert_eq!(
            serde_json::to_value(&info).unwrap(),
            serde_json::json!({ "version": "0.2.0", "package": "appimage", "updatesOff": "selfTest" })
        );
        let none = AppInfo {
            version: "0.2.0".into(),
            package: None,
            updates_off: None,
        };
        assert_eq!(
            serde_json::to_value(&none).unwrap(),
            serde_json::json!({ "version": "0.2.0", "package": null, "updatesOff": null })
        );
    }

    #[test]
    fn logged_problems_are_one_short_line() {
        assert_eq!(
            clip("error sending request\n  for url", 100),
            "error sending request for url"
        );
        assert_eq!(clip("abcdef", 3), "abc…");
        assert_eq!(clip("ééé", 2), "éé…");
        assert_eq!(clip("", 5), "");
    }
}
