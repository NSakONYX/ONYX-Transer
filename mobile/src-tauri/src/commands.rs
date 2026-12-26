//! What the user interface can ask for. The core blocks for a moment in many places, so
//! nothing here runs on the main thread.
use onyx_mobile_core::app::Core;
use onyx_mobile_core::platform::SaveTarget;
use onyx_mobile_core::settings::Settings;
use onyx_mobile_core::transfer::Transfer;
use serde::Serialize;
use tauri::State;
use tauri::async_runtime::spawn_blocking;
use tauri::ipc::Channel;

use crate::system::System;
use crate::{App, Update};

type Result<T> = std::result::Result<T, String>;

async fn with_core<T: Send + 'static>(
    app: State<'_, App>,
    run: impl FnOnce(Core) -> Result<T> + Send + 'static,
) -> Result<T> {
    let app = app.inner().clone();
    spawn_blocking(move || run(app.core()?)).await.map_err(|error| error.to_string())?
}

/// Receive the state now and after every change.
#[tauri::command]
pub async fn listen(app: State<'_, App>, system: State<'_, System>, updates: Channel<Update>) -> Result<()> {
    system.page_ready().await;
    let app = app.inner().clone();
    spawn_blocking(move || app.listen(updates)).await.map_err(|error| error.to_string())
}

#[tauri::command]
pub async fn get_history(app: State<'_, App>) -> Result<Vec<Transfer>> {
    with_core(app, |core| Ok(core.history())).await
}

#[tauri::command]
pub async fn clear_history(app: State<'_, App>, id: Option<String>) -> Result<()> {
    with_core(app, move |core| {
        core.clear_history(id.as_deref());
        Ok(())
    })
    .await
}

#[derive(Serialize)]
pub struct Picked {
    refused: usize,
}

/// Let the user select documents. `media` shows only pictures and videos.
#[tauri::command]
pub async fn pick_files(
    app: State<'_, App>,
    system: State<'_, System>,
    media: bool,
) -> Result<Picked> {
    let documents = system.pick_files(media).await?;
    with_core(app, move |core| {
        Ok(Picked {
            refused: core.add_files(documents),
        })
    })
    .await
}

#[tauri::command]
pub async fn deselect(app: State<'_, App>, id: Option<u64>) -> Result<()> {
    with_core(app, move |core| {
        core.deselect(id);
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn send(app: State<'_, App>, fingerprint: String) -> Result<()> {
    with_core(app, move |core| core.send(&fingerprint).map(drop)).await
}

#[tauri::command]
pub async fn pause(app: State<'_, App>, id: String) -> Result<()> {
    with_core(app, move |core| {
        core.pause(&id);
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn resume(app: State<'_, App>, id: String) -> Result<()> {
    with_core(app, move |core| core.resume(&id)).await
}

#[tauri::command]
pub async fn cancel(app: State<'_, App>, id: String) -> Result<()> {
    with_core(app, move |core| {
        core.cancel(&id);
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn save_again(app: State<'_, App>, id: String) -> Result<()> {
    with_core(app, move |core| {
        core.save_again(&id);
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn answer(app: State<'_, App>, id: u64, accept: bool) -> Result<()> {
    with_core(app, move |core| {
        core.answer(id, accept);
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn pair(app: State<'_, App>, fingerprint: String) -> Result<()> {
    with_core(app, move |core| core.pair(&fingerprint)).await
}

#[tauri::command]
pub async fn answer_pairing(
    app: State<'_, App>,
    id: String,
    action: String,
    code: Option<String>,
) -> Result<()> {
    with_core(app, move |core| core.answer_pairing(&id, &action, code.as_deref())).await
}

#[tauri::command]
pub async fn get_pairing_code(app: State<'_, App>, id: String) -> Result<String> {
    with_core(app, move |core| core.pairing_code(&id)).await
}

#[tauri::command]
pub async fn dismiss_pairing(app: State<'_, App>, id: String) -> Result<()> {
    with_core(app, move |core| {
        core.dismiss_pairing(&id);
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn remove_device(app: State<'_, App>, fingerprint: String) -> Result<()> {
    with_core(app, move |core| core.remove_device(&fingerprint)).await
}

#[tauri::command]
pub async fn connect(app: State<'_, App>, address: String) -> Result<()> {
    with_core(app, move |core| core.connect(&address)).await
}

#[tauri::command]
pub async fn close_connection(app: State<'_, App>) -> Result<()> {
    with_core(app, |core| {
        core.close_connection();
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn update_settings(app: State<'_, App>, settings: Settings) -> Result<()> {
    with_core(app, move |core| core.update_settings(settings)).await
}

/// Let the user choose where received files are saved.
#[tauri::command]
pub async fn pick_folder(app: State<'_, App>, system: State<'_, System>) -> Result<()> {
    let Some(target) = system.pick_folder().await? else {
        return Ok(());
    };
    with_core(app, move |core| {
        let mut settings = core.snapshot().settings;
        settings.save_target = target;
        core.update_settings(settings)
    })
    .await
}

/// Show a received file in another application.
#[tauri::command]
pub async fn open_file(system: State<'_, System>, uri: String) -> Result<()> {
    system.open_file(uri).await
}

/// Give received files to another application.
#[tauri::command]
pub async fn share_files(system: State<'_, System>, uris: Vec<String>) -> Result<()> {
    system.share_files(uris).await
}

#[tauri::command]
pub async fn show_saved(app: State<'_, App>, system: State<'_, System>) -> Result<()> {
    let target: SaveTarget =
        with_core(app, |core| Ok(core.snapshot().settings.save_target)).await?;
    system.show_saved(target).await
}

/// Ask for the permission to show notifications, unless the user has already decided.
#[tauri::command]
pub async fn request_notifications(system: State<'_, System>) -> Result<bool> {
    system.request_notifications().await
}
