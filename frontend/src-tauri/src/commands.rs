use std::sync::Arc;

use tauri::{AppHandle, State};

use crate::backend::{
    Backend,
    api::ApiError,
    model::{History, Peer, SendReceipt, SendRequest, View},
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
pub async fn get_history(
    backend: State<'_, Arc<Backend>>,
    offset: u32,
) -> Result<History, ApiError> {
    backend.api()?.history(offset).await
}

#[tauri::command]
pub async fn discover_devices(backend: State<'_, Arc<Backend>>) -> Result<(), ApiError> {
    backend.api()?.discover().await
}

#[tauri::command]
pub async fn start_receiver(backend: State<'_, Arc<Backend>>) -> Result<(), ApiError> {
    backend.api()?.start_receiver().await
}

#[tauri::command]
pub async fn stop_receiver(backend: State<'_, Arc<Backend>>) -> Result<(), ApiError> {
    backend.api()?.stop_receiver().await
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
