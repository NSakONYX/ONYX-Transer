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
        "restart_receiver",
        "discover_devices",
        "start_receiver",
        "stop_receiver",
        "decide_request",
        "inspect_files",
        "send_files",
        "cancel_session",
        "resume_transfer",
        "discard_transfer",
    ];
    tauri_build::try_build(
        tauri_build::Attributes::new()
            .app_manifest(tauri_build::AppManifest::new().commands(commands)),
    )
    .expect("failed to build Tauri application metadata");
}
