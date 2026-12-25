//! The OpenPTP desktop app: a thin Tauri shell over `openptp-core`.
//!
//! [`run`] wires up logging, the shared [`state::AppState`], the USB hotplug watcher, the
//! `openptp://` media protocol, in-app updates ([`updates`]) and the commands, and closes the
//! camera cleanly when the app quits. With `OPENPTP_SELFTEST` set it also runs the end-to-end
//! self-test ([`selftest`]).

mod awake;
mod commands;
pub mod events;
mod logging;
mod panic_guard;
pub mod protocol;
pub mod selftest;
pub mod state;
mod system;
mod throttle;
pub mod updates;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use openptp_core::camera::discovery;
use openptp_core::settings::Settings;
use openptp_core::{CoreError, CoreResult};
use tauri::{App, AppHandle, Manager, RunEvent, Runtime};
use tracing::{debug, error, info, warn};

use crate::events::EventSink;
use crate::selftest::SelfTestState;
use crate::state::{AppPaths, AppState};
use crate::updates::Updates;

/// Upper bound on stopping transfers and closing the camera when the app quits.
const SHUTDOWN_LIMIT: Duration = Duration::from_secs(8);

/// Builds and runs the app.
pub fn run() {
    // First, while this is the only thread: on Linux it points the webview's storage into the
    // self-test's folder through the environment.
    let selftest = SelfTestState::from_env();
    let updates = Updates::detect(selftest.get().is_some());
    let mut builder = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_process::init());
    if updates.enabled() {
        builder = builder.plugin(tauri_plugin_updater::Builder::new().build());
    }
    let app = builder
        .register_asynchronous_uri_scheme_protocol(protocol::SCHEME, protocol::handle)
        .manage(selftest)
        .manage(updates)
        .setup(setup)
        .invoke_handler(tauri::generate_handler![
            commands::list_cameras,
            commands::connect_camera,
            commands::disconnect_camera,
            commands::camera_details,
            commands::load_catalog,
            commands::item_metadata,
            commands::start_transfer,
            commands::cancel_transfer,
            commands::delete_files,
            commands::crop_and_save,
            commands::open_original,
            commands::reveal_path,
            commands::get_settings,
            commands::save_settings,
            commands::diagnostics,
            updates::app_info,
            updates::log_update_problem,
            selftest::selftest_config,
            selftest::selftest_progress,
            selftest::selftest_files,
            selftest::selftest_finish,
        ])
        .build(tauri::generate_context!())
        .expect("error while starting OpenPTP");
    app.run(|app, event| {
        if let RunEvent::Exit = event {
            shut_down(app);
            selftest::clean_up(app);
        }
    });
}

fn setup(app: &mut App) -> Result<(), Box<dyn std::error::Error>> {
    let selftest = app.state::<SelfTestState>();
    let self_testing = selftest.get().is_some();
    // A self-test never touches the user's settings, cache, demo camera or logs.
    let paths = match selftest.paths() {
        Some(paths) => paths,
        None => app_paths(app.handle())?,
    };
    logging::init(&paths.log_dir);
    info!(
        version = %app.package_info().version,
        os = std::env::consts::OS,
        arch = std::env::consts::ARCH,
        "OpenPTP is starting"
    );
    app.state::<Updates>().log();
    selftest.begin();
    debug!(
        config = %paths.config_dir.display(),
        cache = %paths.cache_dir.display(),
        data = %paths.data_dir.display(),
        logs = %paths.log_dir.display(),
        "app folders"
    );
    for dir in [&paths.config_dir, &paths.data_dir] {
        if let Err(err) = std::fs::create_dir_all(dir) {
            warn!(dir = %dir.display(), error = %err, "couldn't create an app folder");
        }
    }
    let settings = Settings::load(&paths.settings_file());
    let mut state = open_state(paths, settings, events::tauri_sink(app.handle().clone()))?;
    if self_testing {
        // The self-test only ever works on the demo camera, whatever is plugged in meanwhile.
        state = state.only_demo_camera();
    }
    let limit_mb = state.settings().cache_limit_mb;
    tauri::async_runtime::spawn(state::prune_cache(Arc::clone(state.cache()), limit_mb));
    app.manage(state);
    if self_testing {
        info!("not watching for cameras: the self-test only uses the demo camera");
    } else {
        watch_cameras(app.state::<AppState>().inner());
    }
    Ok(())
}

fn app_paths<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<AppPaths> {
    let path = app.path();
    Ok(AppPaths {
        config_dir: path.app_config_dir()?,
        cache_dir: path.app_cache_dir()?,
        data_dir: path.app_data_dir()?,
        log_dir: path.app_log_dir()?,
    })
}

/// The state over the usual folders, or with the cache in a temporary folder when the cache
/// folder can't be used, so a broken cache never stops the app from starting.
fn open_state(paths: AppPaths, settings: Settings, events: EventSink) -> CoreResult<AppState> {
    match AppState::new(paths.clone(), settings.clone(), Arc::clone(&events)) {
        Ok(state) => Ok(state),
        Err(err) => {
            error!(
                error = %err,
                detail = ?err.detail,
                "couldn't use the cache folder; using a temporary one"
            );
            let cache_dir =
                private_temp_dir("openptp-cache-", &std::env::temp_dir()).map_err(|io| {
                    CoreError::io(
                        "Couldn't create a temporary folder for OpenPTP's cache.",
                        io,
                    )
                })?;
            let fallback = AppPaths { cache_dir, ..paths };
            AppState::new(fallback, settings, events)
        }
    }
}

/// A new folder below `parent` that only this user can open, named `prefix` and random
/// characters. It is always created here, never an existing folder (or a link to one) taken
/// over: in a temporary folder other users share, a folder someone else made first, with a
/// name they guessed, could feed this app files of their choosing. It stays after the app quits.
pub(crate) fn private_temp_dir(prefix: &str, parent: &std::path::Path) -> std::io::Result<PathBuf> {
    let mut builder = tempfile::Builder::new();
    builder.prefix(prefix);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(std::fs::Permissions::from_mode(0o700));
    }
    Ok(builder.tempdir_in(parent)?.keep())
}

/// On every USB arrival or departure: a fresh camera list for the UI, and the connection
/// dropped if its camera has gone.
fn watch_cameras(state: &AppState) {
    let link = state.link().clone();
    let on_change: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
        let link = link.clone();
        tauri::async_runtime::spawn(async move {
            link.refresh_cameras(state::list_usb_cameras).await;
        });
    });
    // The watcher spawns its task on the current runtime; setup runs on the main thread.
    let runtime = tauri::async_runtime::handle();
    let _runtime_context = runtime.inner().enter();
    match discovery::watch_cameras(on_change) {
        Ok(handle) => {
            state.set_hotplug(handle);
            debug!("watching for cameras");
        }
        Err(err) => warn!(
            error = %err,
            detail = ?err.detail,
            "couldn't watch for cameras; the list only refreshes on request"
        ),
    }
}

/// Close the camera session cleanly, then flush the log.
fn shut_down(app: &AppHandle) {
    let app = app.clone();
    // A thread of its own, so blocking on the runtime is fine whatever thread delivers Exit.
    let closer = std::thread::spawn(move || {
        let Some(state) = app.try_state::<AppState>() else {
            return true;
        };
        tauri::async_runtime::block_on(async {
            tokio::time::timeout(SHUTDOWN_LIMIT, state.shutdown())
                .await
                .is_ok()
        })
    });
    match closer.join() {
        Ok(true) => {}
        Ok(false) => warn!("closing the camera took too long; quitting anyway"),
        Err(_) => error!("closing the camera failed with a panic"),
    }
    info!("OpenPTP stopped");
    logging::flush();
}
