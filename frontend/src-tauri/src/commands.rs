use std::sync::Arc;

use tauri::{AppHandle, State};

use crate::backend::{
    Backend,
    api::ApiError,
    model::{
        CancelReceipt, History, HistoryQuery, Peer, SendReceipt, SendRequest, Settings,
        SettingsResult, View,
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

#[tauri::command]
pub async fn get_history(
    backend: State<'_, Arc<Backend>>,
    query: HistoryQuery,
) -> Result<History, ApiError> {
    backend.api()?.history(query).await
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
) -> Result<(), ApiError> {
    backend.api()?.decide(&id, accept).await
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
) -> Result<Vec<crate::files::SelectedFile>, ApiError> {
    tauri::async_runtime::spawn_blocking(move || {
        paths.into_iter().map(crate::files::inspect).collect()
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
