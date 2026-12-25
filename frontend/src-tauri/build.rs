fn main() {
    let commands = &[
        "get_backend",
        "restart_backend",
        "get_peers",
        "start_lan_pairing",
        "pairing_action",
        "get_pairing_code",
        "get_identity",
        "export_identity",
        "import_identity",
        "pair_device",
        "remove_peer",
        "get_history",
        "update_settings",
        "get_notification_permission",
        "restart_receiver",
        "discover_devices",
        "decide_request",
        "change_request_location",
        "open_location",
        "inspect_files",
        "send_files",
        "cancel_session",
        "pause_session",
        "resume_queued",
        "remove_queued",
        "resume_transfer",
        "discard_transfer",
    ];
    tauri_build::try_build(
        tauri_build::Attributes::new()
            .app_manifest(tauri_build::AppManifest::new().commands(commands)),
    )
    .expect("failed to build Tauri application metadata");
}
