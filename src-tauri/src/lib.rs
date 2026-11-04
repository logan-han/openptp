mod commands;
mod events;
mod protocol;
mod state;

/// Builds and runs the app. The tauri-shell agent owns this file: logging, state setup,
/// hotplug watcher, the `grab://` protocol and the command list below.
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .invoke_handler(tauri::generate_handler![
            commands::list_cameras,
            commands::connect_camera,
            commands::disconnect_camera,
            commands::camera_details,
            commands::release_system_hold,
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
        ])
        .run(tauri::generate_context!())
        .expect("error while running GRab");
}
