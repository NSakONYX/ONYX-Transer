#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod backend;
mod commands;
mod export;
// Only the size limit is needed here. The engine also knows the names of older versions.
#[allow(dead_code)]
#[path = "../../../engine/src/file_limits.rs"]
mod file_limits;
mod files;
// Only the scanner and the name rules are needed here. The engine also encodes and decodes manifests.
#[allow(dead_code)]
#[path = "../../../engine/src/folder.rs"]
mod folder;
mod identity;
mod launch;
mod location;
mod notifications;
mod tray;

use std::sync::Arc;
use tauri::{Manager, RunEvent, WindowEvent};

use backend::Backend;
use launch::SharedPaths;
use notifications::Notifications;
use tray::Tray;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let backend = Backend::new()?;
    let startup = Arc::clone(&backend);
    let app = tauri::Builder::default()
        // A second process ends here and leaves its arguments to the first one.
        .plugin(tauri_plugin_single_instance::init(launch::started_again))
        .manage(backend)
        .manage(SharedPaths::default())
        .manage(Tray::default())
        .manage(identity::PairingDraft::default())
        .manage(Notifications::default())
        .plugin(tauri_plugin_dialog::init())
        .setup(move |app| {
            let backend = Arc::clone(&startup);
            let app = app.handle().clone();
            launch::initialize(&app);
            tray::initialize(&app);
            notifications::initialize(&app);
            tauri::async_runtime::spawn(async move {
                let _ = backend.start(app).await;
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_backend,
            commands::restart_backend,
            commands::get_peers,
            commands::start_lan_pairing,
            commands::pairing_action,
            commands::get_pairing_code,
            commands::get_pairing_invitation,
            identity::get_identity,
            identity::export_identity,
            identity::import_identity,
            identity::pair_device,
            identity::remove_peer,
            commands::change_profile,
            commands::save_group,
            commands::delete_group,
            commands::connect_by_ip,
            commands::cancel_connection,
            commands::dismiss_connection,
            commands::get_history,
            commands::get_history_devices,
            commands::get_history_source,
            commands::delete_history_entry,
            export::export_history,
            commands::get_statistics,
            commands::update_settings,
            tray::has_tray,
            notifications::get_notification_permission,
            commands::restart_receiver,
            commands::discover_devices,
            commands::decide_request,
            commands::get_folder_versions,
            commands::change_request_location,
            location::open_location,
            launch::take_shared_paths,
            commands::inspect_files,
            commands::send_files,
            commands::cancel_session,
            commands::pause_session,
            commands::resume_queued,
            commands::remove_queued,
            commands::clear_queue,
            commands::prioritize_queued,
            commands::move_queued,
            commands::cancel_operation,
            commands::retry_operation,
            commands::remove_operation,
            commands::resume_transfer,
            commands::discard_transfer,
            commands::check_link,
            commands::cancel_link,
            export::export_link_report,
            commands::decide_link_request,
            commands::stop_link_serving,
            commands::start_local_test,
            commands::cancel_local_test,
            commands::create_file_request,
            commands::cancel_file_request,
            commands::decline_file_request,
            commands::send_for_request,
            commands::dismiss_file_request,
            commands::verify_transfer,
            commands::cancel_verification,
            commands::dismiss_verification,
            commands::save_preset,
            commands::delete_preset,
        ])
        .build(tauri::generate_context!())?;

    app.run(|app, event| {
        let backend = app.state::<Arc<Backend>>();
        match event {
            RunEvent::WindowEvent {
                label,
                event: WindowEvent::CloseRequested { api, .. },
                ..
            } if label == "main" && !backend.can_exit() => {
                api.prevent_close();
                backend.request_exit(app.clone());
            }
            RunEvent::WindowEvent {
                label,
                event: WindowEvent::Focused(focused),
                ..
            } if label == "main" => app.state::<Notifications>().set_focused(app, focused),
            RunEvent::WindowEvent {
                label,
                event: WindowEvent::Resized(_),
                ..
            } if label == "main" => tray::window_resized(app),
            // The Dock icon brings back a hidden window.
            #[cfg(target_os = "macos")]
            RunEvent::Reopen { .. } => tray::show_window(app),
            RunEvent::ExitRequested { api, .. } if !backend.can_exit() => {
                api.prevent_exit();
                backend.request_exit(app.clone());
            }
            _ => {}
        }
    });
    Ok(())
}
