use std::sync::Arc;

use tauri::{AppHandle, State};

use crate::backend::{
    Backend,
    api::ApiError,
    model::{History, Peer, View},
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
