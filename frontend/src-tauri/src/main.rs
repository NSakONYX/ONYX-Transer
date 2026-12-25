#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod backend;
mod commands;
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
mod location;
mod notifications;

use std::sync::Arc;
use tauri::{Manager, RunEvent, WindowEvent};

use backend::Backend;
use notifications::Notifications;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let backend = Backend::new()?;
    let startup = Arc::clone(&backend);
    let app = tauri::Builder::default()
        .manage(backend)
        .manage(identity::PairingDraft::default())
        .manage(Notifications::default())
        .plugin(tauri_plugin_dialog::init())
        .setup(move |app| {
            let backend = Arc::clone(&startup);
            let app = app.handle().clone();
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
            identity::get_identity,
            identity::export_identity,
            identity::import_identity,
            identity::pair_device,
            identity::remove_peer,
            commands::get_history,
            commands::update_settings,
            notifications::get_notification_permission,
            commands::restart_receiver,
            commands::discover_devices,
            commands::decide_request,
            commands::change_request_location,
            location::open_location,
            commands::inspect_files,
            commands::send_files,
            commands::cancel_session,
            commands::pause_session,
            commands::resume_queued,
            commands::remove_queued,
            commands::resume_transfer,
            commands::discard_transfer,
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
            RunEvent::ExitRequested { api, .. } if !backend.can_exit() => {
                api.prevent_exit();
                backend.request_exit(app.clone());
            }
            _ => {}
        }
    });
    Ok(())
}
