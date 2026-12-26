use std::sync::Arc;

use tauri::{AppHandle, State};

use crate::backend::{
    Backend,
    api::ApiError,
    model::{
        CancelReceipt, DeviceGroup, DeviceProfile, FolderVersion, GroupRequest, History,
        HistoryDevice, HistoryFilter, HistoryPage, HistorySource, PairingInvitation, Peer, Preset, PresetRequest,
        Priority, ProfileChanges, QueueDirection, RequestDirection, RequestedFiles, Rules,
        SendReceipt, SendRequest, Settings, SettingsResult, Statistics,
        StatisticsQuery, View,
    },
};

#[tauri::command]
pub fn get_backend(backend: State<'_, Arc<Backend>>) -> View {
    backend.view()
}

#[tauri::command]
pub async fn restart_backend(
    backend: State<'_, Arc<Backend>>,
    app: AppHandle,
) -> Result<(), ApiError> {
    backend.start(app).await
}

#[tauri::command]
pub async fn get_peers(backend: State<'_, Arc<Backend>>) -> Result<Vec<Peer>, ApiError> {
    backend.api()?.peers().await
}

#[tauri::command]
pub async fn start_lan_pairing(
    backend: State<'_, Arc<Backend>>,
    fingerprint: String,
    address: String,
) -> Result<(), ApiError> {
    backend.api()?.start_lan_pairing(fingerprint, address).await
}

#[tauri::command]
pub async fn pairing_action(
    backend: State<'_, Arc<Backend>>,
    id: String,
    action: String,
    code: Option<String>,
) -> Result<(), ApiError> {
    backend.api()?.pairing_action(&id, action, code).await
}

#[tauri::command]
pub async fn get_pairing_code(backend: State<'_, Arc<Backend>>, id: String) -> Result<String, ApiError> {
    backend.api()?.pairing_code(&id).await
}

/// What the QR code of this device contains.
#[tauri::command]
pub async fn get_pairing_invitation(
    backend: State<'_, Arc<Backend>>,
) -> Result<PairingInvitation, ApiError> {
    backend.api()?.pairing_invitation().await
}

#[tauri::command]
pub async fn get_history(
    backend: State<'_, Arc<Backend>>,
    filter: HistoryFilter,
    page: HistoryPage,
) -> Result<History, ApiError> {
    backend.api()?.history(filter, page).await
}

#[tauri::command]
pub async fn get_history_devices(
    backend: State<'_, Arc<Backend>>,
) -> Result<Vec<HistoryDevice>, ApiError> {
    backend.api()?.history_devices().await
}

#[tauri::command]
pub async fn get_history_source(
    backend: State<'_, Arc<Backend>>,
    id: String,
) -> Result<HistorySource, ApiError> {
    backend.api()?.history_source(&id).await
}

#[tauri::command]
pub async fn delete_history_entry(
    backend: State<'_, Arc<Backend>>,
    id: String,
) -> Result<(), ApiError> {
    backend.api()?.delete_history_entry(&id).await
}

#[tauri::command]
pub async fn get_statistics(
    backend: State<'_, Arc<Backend>>,
    query: StatisticsQuery,
) -> Result<Statistics, ApiError> {
    backend.api()?.statistics(query).await
}

#[tauri::command]
pub async fn change_profile(
    backend: State<'_, Arc<Backend>>,
    fingerprint: String,
    changes: ProfileChanges,
) -> Result<DeviceProfile, ApiError> {
    backend.api()?.change_profile(&fingerprint, changes).await
}

#[tauri::command]
pub async fn save_group(
    backend: State<'_, Arc<Backend>>,
    group: GroupRequest,
) -> Result<DeviceGroup, ApiError> {
    backend.api()?.save_group(group).await
}

#[tauri::command]
pub async fn delete_group(backend: State<'_, Arc<Backend>>, id: String) -> Result<(), ApiError> {
    backend.api()?.delete_group(&id).await
}

#[tauri::command]
pub async fn connect_by_ip(
    backend: State<'_, Arc<Backend>>,
    address: String,
    expected: Option<String>,
) -> Result<String, ApiError> {
    backend.api()?.connect(&address, expected).await
}

#[tauri::command]
pub async fn cancel_connection(backend: State<'_, Arc<Backend>>) -> Result<(), ApiError> {
    backend.api()?.cancel_connection().await
}

#[tauri::command]
pub async fn dismiss_connection(backend: State<'_, Arc<Backend>>) -> Result<(), ApiError> {
    backend.api()?.dismiss_connection().await
}

#[tauri::command]
pub async fn update_settings(
    backend: State<'_, Arc<Backend>>,
    settings: Settings,
) -> Result<SettingsResult, ApiError> {
    backend.api()?.update_settings(settings).await
}

#[tauri::command]
pub async fn restart_receiver(backend: State<'_, Arc<Backend>>) -> Result<(), ApiError> {
    backend.api()?.restart_receiver().await
}

#[tauri::command]
pub async fn discover_devices(backend: State<'_, Arc<Backend>>) -> Result<(), ApiError> {
    backend.api()?.discover().await
}

#[tauri::command]
pub async fn decide_request(
    backend: State<'_, Arc<Backend>>,
    id: String,
    accept: bool,
    base: Option<String>,
    files: Option<Vec<u32>>,
) -> Result<(), ApiError> {
    backend.api()?.decide(&id, accept, base, files).await
}

#[tauri::command]
pub async fn get_folder_versions(
    backend: State<'_, Arc<Backend>>,
    id: String,
) -> Result<Vec<FolderVersion>, ApiError> {
    backend.api()?.folder_versions(&id).await
}

#[tauri::command]
pub async fn change_request_location(
    backend: State<'_, Arc<Backend>>,
    id: String,
    directory: String,
) -> Result<(), ApiError> {
    backend.api()?.change_location(&id, &directory).await
}

#[tauri::command]
pub async fn inspect_files(
    paths: Vec<String>,
    exclusions: Option<Rules>,
) -> Result<Vec<crate::files::SelectedFile>, ApiError> {
    let exclusions = crate::files::compile(exclusions.unwrap_or_default())?;
    tauri::async_runtime::spawn_blocking(move || {
        paths
            .into_iter()
            .map(|path| crate::files::inspect(path, &exclusions))
            .collect()
    })
    .await
    .map_err(|_| ApiError::new("file_inspection", "Could not inspect the selected files."))
}

#[tauri::command]
pub async fn send_files(
    backend: State<'_, Arc<Backend>>,
    request: SendRequest,
) -> Result<SendReceipt, ApiError> {
    backend.api()?.send(request).await
}

#[tauri::command]
pub async fn cancel_session(
    backend: State<'_, Arc<Backend>>,
    id: String,
) -> Result<CancelReceipt, ApiError> {
    backend.api()?.cancel_session(&id).await
}

#[tauri::command]
pub async fn pause_session(backend: State<'_, Arc<Backend>>, id: String) -> Result<(), ApiError> {
    backend.api()?.pause_session(&id).await
}

#[tauri::command]
pub async fn resume_queued(backend: State<'_, Arc<Backend>>, id: String) -> Result<(), ApiError> {
    backend.api()?.resume_queued(&id).await
}

#[tauri::command]
pub async fn remove_queued(backend: State<'_, Arc<Backend>>, id: String) -> Result<(), ApiError> {
    backend.api()?.remove_queued(&id).await
}

#[tauri::command]
pub async fn clear_queue(backend: State<'_, Arc<Backend>>) -> Result<u64, ApiError> {
    backend.api()?.clear_queue().await
}

#[tauri::command]
pub async fn prioritize_queued(
    backend: State<'_, Arc<Backend>>,
    id: String,
    priority: Priority,
) -> Result<(), ApiError> {
    backend.api()?.prioritize_queued(&id, priority).await
}

#[tauri::command]
pub async fn move_queued(
    backend: State<'_, Arc<Backend>>,
    id: String,
    direction: QueueDirection,
) -> Result<(), ApiError> {
    backend.api()?.move_queued(&id, direction).await
}

#[tauri::command]
pub async fn cancel_operation(
    backend: State<'_, Arc<Backend>>,
    id: String,
) -> Result<(), ApiError> {
    backend.api()?.cancel_operation(&id).await
}

#[tauri::command]
pub async fn retry_operation(
    backend: State<'_, Arc<Backend>>,
    id: String,
    peer_id: String,
) -> Result<(), ApiError> {
    backend.api()?.retry_operation(&id, &peer_id).await
}

#[tauri::command]
pub async fn remove_operation(
    backend: State<'_, Arc<Backend>>,
    id: String,
) -> Result<(), ApiError> {
    backend.api()?.remove_operation(&id).await
}

#[tauri::command]
pub async fn resume_transfer(
    backend: State<'_, Arc<Backend>>,
    id: String,
) -> Result<SendReceipt, ApiError> {
    backend.api()?.resume_transfer(&id).await
}

#[tauri::command]
pub async fn discard_transfer(backend: State<'_, Arc<Backend>>, id: String) -> Result<(), ApiError> {
    backend.api()?.discard_transfer(&id).await
}

#[tauri::command]
pub async fn check_link(
    backend: State<'_, Arc<Backend>>,
    fingerprint: String,
    test: bool,
) -> Result<(), ApiError> {
    backend.api()?.check_link(&fingerprint, test).await
}

#[tauri::command]
pub async fn cancel_link(
    backend: State<'_, Arc<Backend>>,
    fingerprint: String,
) -> Result<(), ApiError> {
    backend.api()?.cancel_link(&fingerprint).await
}

#[tauri::command]
pub async fn decide_link_request(
    backend: State<'_, Arc<Backend>>,
    id: String,
    accept: bool,
) -> Result<(), ApiError> {
    backend.api()?.decide_link_request(&id, accept).await
}

#[tauri::command]
pub async fn stop_link_serving(
    backend: State<'_, Arc<Backend>>,
) -> Result<(), ApiError> {
    backend.api()?.stop_link_serving().await
}

#[tauri::command]
pub async fn start_local_test(
    backend: State<'_, Arc<Backend>>,
) -> Result<(), ApiError> {
    backend.api()?.start_local_test().await
}

#[tauri::command]
pub async fn cancel_local_test(
    backend: State<'_, Arc<Backend>>,
) -> Result<(), ApiError> {
    backend.api()?.cancel_local_test().await
}

#[tauri::command]
pub async fn create_file_request(
    backend: State<'_, Arc<Backend>>,
    peer_id: String,
    text: String,
) -> Result<(), ApiError> {
    backend.api()?.create_file_request(&peer_id, &text).await
}

#[tauri::command]
pub async fn cancel_file_request(
    backend: State<'_, Arc<Backend>>,
    id: String,
) -> Result<(), ApiError> {
    backend.api()?.cancel_file_request(&id).await
}

#[tauri::command]
pub async fn decline_file_request(
    backend: State<'_, Arc<Backend>>,
    id: String,
) -> Result<(), ApiError> {
    backend.api()?.decline_file_request(&id).await
}

#[tauri::command]
pub async fn send_for_request(
    backend: State<'_, Arc<Backend>>,
    id: String,
    files: RequestedFiles,
) -> Result<(), ApiError> {
    backend.api()?.send_for_request(&id, files).await
}

#[tauri::command]
pub async fn dismiss_file_request(
    backend: State<'_, Arc<Backend>>,
    direction: RequestDirection,
    id: String,
) -> Result<(), ApiError> {
    backend.api()?.dismiss_file_request(direction, &id).await
}

#[tauri::command]
pub async fn verify_transfer(
    backend: State<'_, Arc<Backend>>,
    id: String,
) -> Result<(), ApiError> {
    backend.api()?.verify_transfer(&id).await
}

#[tauri::command]
pub async fn cancel_verification(
    backend: State<'_, Arc<Backend>>,
) -> Result<(), ApiError> {
    backend.api()?.cancel_verification().await
}

#[tauri::command]
pub async fn dismiss_verification(
    backend: State<'_, Arc<Backend>>,
) -> Result<(), ApiError> {
    backend.api()?.dismiss_verification().await
}

#[tauri::command]
pub async fn save_preset(
    backend: State<'_, Arc<Backend>>,
    preset: PresetRequest,
) -> Result<Preset, ApiError> {
    backend.api()?.save_preset(preset).await
}

#[tauri::command]
pub async fn delete_preset(
    backend: State<'_, Arc<Backend>>,
    id: String,
) -> Result<(), ApiError> {
    backend.api()?.delete_preset(&id).await
}
