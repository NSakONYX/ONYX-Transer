fn main() {
    let commands = &[
        "get_backend",
        "restart_backend",
        "get_peers",
        "get_history",
        "discover_devices",
        "start_receiver",
        "stop_receiver",
        "decide_request",
    ];
    tauri_build::try_build(
        tauri_build::Attributes::new()
            .app_manifest(tauri_build::AppManifest::new().commands(commands)),
    )
    .expect("failed to build Tauri application metadata");
}
