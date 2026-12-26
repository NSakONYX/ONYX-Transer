//! What the user interface can ask for. The core blocks for a moment in many places, so
//! nothing here runs on the main thread.
use onyx_mobile_core::app::{Core, Prepared, Resent, Rules, SavedReport, Side};
use onyx_mobile_core::platform::SaveTarget;
use onyx_mobile_core::profile::Profile;
use onyx_mobile_core::settings::Settings;
use onyx_mobile_core::statistics::Summary;
use onyx_mobile_core::transfer::Transfer;
use serde::Serialize;
use tauri::State;
use tauri::async_runtime::spawn_blocking;
use tauri::ipc::Channel;

use crate::system::System;
use crate::{App, Background, NetworkInfo, Update};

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

/// Let the user select a folder. The core reads it before it can be sent.
#[tauri::command]
pub async fn pick_source_folder(app: State<'_, App>, system: State<'_, System>) -> Result<()> {
    let Some((uri, name)) = system.pick_source_folder().await? else {
        return Ok(());
    };
    with_core(app, move |core| core.add_folder(&uri, &name)).await
}

/// Decide about files that another application has shared: `add`, `replace` or `forget`.
#[tauri::command]
pub async fn answer_share(app: State<'_, App>, action: String) -> Result<Picked> {
    with_core(app, move |core| {
        Ok(Picked {
            refused: core.answer_share(&action),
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
pub async fn send(app: State<'_, App>, recipients: Vec<String>, update: bool) -> Result<()> {
    with_core(app, move |core| core.send(&recipients, update).map(drop)).await
}

/// Choose what the selected folders leave out.
#[tauri::command]
pub async fn set_exclusions(app: State<'_, App>, rules: Rules) -> Result<()> {
    with_core(app, move |core| core.set_exclusions(rules)).await
}

#[tauri::command]
pub async fn resend(app: State<'_, App>, id: String) -> Result<Resent> {
    with_core(app, move |core| core.resend(&id)).await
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
pub async fn answer(
    app: State<'_, App>,
    id: u64,
    accept: bool,
    files: Option<Vec<u32>>,
    base: Option<usize>,
) -> Result<()> {
    with_core(app, move |core| core.answer(id, accept, files, base)).await
}

/// Let the user pick an earlier version of an offered folder. Returns its position among the
/// versions of the request, or nothing if the user has changed their mind.
#[tauri::command]
pub async fn pick_version(
    app: State<'_, App>,
    system: State<'_, System>,
    id: u64,
) -> Result<Option<usize>> {
    let Some((uri, name)) = system.pick_source_folder().await? else {
        return Ok(None);
    };
    with_core(app, move |core| core.add_version(id, &uri, &name).map(Some)).await
}

// Several devices

#[tauri::command]
pub async fn retry_operation(app: State<'_, App>, id: String, recipient: Option<String>) -> Result<()> {
    with_core(app, move |core| core.retry_operation(&id, recipient.as_deref())).await
}

#[tauri::command]
pub async fn cancel_operation(app: State<'_, App>, id: String) -> Result<()> {
    with_core(app, move |core| {
        core.cancel_operation(&id);
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn dismiss_operation(app: State<'_, App>, id: String) -> Result<()> {
    with_core(app, move |core| {
        core.dismiss_operation(&id);
        Ok(())
    })
    .await
}

/// Create a group, or change the one with this identifier.
#[tauri::command]
pub async fn save_group(
    app: State<'_, App>,
    id: Option<String>,
    name: String,
    members: Vec<String>,
) -> Result<()> {
    with_core(app, move |core| core.save_group(id.as_deref(), &name, members)).await
}

#[tauri::command]
pub async fn delete_group(app: State<'_, App>, id: String) -> Result<()> {
    with_core(app, move |core| {
        core.delete_group(&id);
        Ok(())
    })
    .await
}

// Presets

#[tauri::command]
pub async fn save_exclusions(app: State<'_, App>, name: String, rules: Rules) -> Result<()> {
    with_core(app, move |core| core.save_exclusions(&name, rules)).await
}

/// Save the current selection and where it goes.
#[tauri::command]
pub async fn save_transfer(
    app: State<'_, App>,
    name: String,
    recipients: Vec<String>,
    update: bool,
) -> Result<()> {
    with_core(app, move |core| core.save_transfer(&name, recipients, update)).await
}

#[tauri::command]
pub async fn rename_preset(app: State<'_, App>, id: String, name: String) -> Result<()> {
    with_core(app, move |core| core.rename_preset(&id, &name)).await
}

#[tauri::command]
pub async fn delete_preset(app: State<'_, App>, id: String) -> Result<()> {
    with_core(app, move |core| {
        core.delete_preset(&id);
        Ok(())
    })
    .await
}

/// Select what a preset sends. The user still has to confirm it.
#[tauri::command]
pub async fn use_preset(app: State<'_, App>, id: String) -> Result<Prepared> {
    with_core(app, move |core| core.use_preset(&id)).await
}

// Files that one user asks another one for

#[tauri::command]
pub async fn request_files(app: State<'_, App>, fingerprint: String, text: String) -> Result<()> {
    with_core(app, move |core| core.request_files(&fingerprint, &text)).await
}

#[tauri::command]
pub async fn cancel_file_request(app: State<'_, App>, id: String) -> Result<()> {
    with_core(app, move |core| core.cancel_file_request(&id)).await
}

#[tauri::command]
pub async fn decline_file_request(app: State<'_, App>, id: String) -> Result<()> {
    with_core(app, move |core| core.decline_file_request(&id)).await
}

/// Send the current selection to the device that has asked for files.
#[tauri::command]
pub async fn answer_file_request(app: State<'_, App>, id: String, update: bool) -> Result<()> {
    with_core(app, move |core| core.answer_file_request(&id, update).map(drop)).await
}

#[tauri::command]
pub async fn dismiss_file_request(app: State<'_, App>, direction: Side, id: String) -> Result<()> {
    with_core(app, move |core| {
        core.dismiss_file_request(direction, &id);
        Ok(())
    })
    .await
}

// ONYX Link

#[tauri::command]
pub async fn check_link(app: State<'_, App>, fingerprint: String, test: bool) -> Result<()> {
    with_core(app, move |core| core.check_link(&fingerprint, test)).await
}

#[tauri::command]
pub async fn cancel_link_check(app: State<'_, App>) -> Result<()> {
    with_core(app, |core| {
        core.cancel_link_check();
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn answer_link_request(app: State<'_, App>, id: String, accept: bool) -> Result<()> {
    with_core(app, move |core| core.answer_link_request(&id, accept)).await
}

#[tauri::command]
pub async fn stop_serving(app: State<'_, App>) -> Result<()> {
    with_core(app, |core| {
        core.stop_serving();
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn test_storage(app: State<'_, App>) -> Result<()> {
    with_core(app, |core| core.test_storage()).await
}

#[tauri::command]
pub async fn cancel_storage_test(app: State<'_, App>) -> Result<()> {
    with_core(app, |core| {
        core.cancel_storage_test();
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn save_link_report(
    app: State<'_, App>,
    fingerprint: String,
    json: bool,
    anonymous: bool,
) -> Result<SavedReport> {
    with_core(app, move |core| core.save_link_report(&fingerprint, json, anonymous)).await
}

// Comparing received files with the digests of their transfer

#[tauri::command]
pub async fn verify(app: State<'_, App>, id: String) -> Result<()> {
    with_core(app, move |core| core.verify(&id)).await
}

#[tauri::command]
pub async fn cancel_verify(app: State<'_, App>) -> Result<()> {
    with_core(app, |core| {
        core.cancel_verify();
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn pair(app: State<'_, App>, fingerprint: String) -> Result<()> {
    with_core(app, move |core| core.pair(&fingerprint)).await
}

/// Start pairing with the device whose QR code contains this text.
#[tauri::command]
pub async fn pair_with_invitation(app: State<'_, App>, text: String) -> Result<()> {
    with_core(app, move |core| core.pair_with_invitation(&text)).await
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

#[tauri::command]
pub async fn update_profile(
    app: State<'_, App>,
    fingerprint: String,
    profile: Profile,
) -> Result<()> {
    with_core(app, move |core| core.update_profile(&fingerprint, profile)).await
}

/// The edges are seconds since the Unix epoch, because only the page knows the time zone.
#[tauri::command]
pub async fn get_statistics(app: State<'_, App>, edges: Vec<i64>) -> Result<Summary> {
    with_core(app, move |core| Ok(core.statistics(&edges))).await
}

#[tauri::command]
pub async fn clear_statistics(app: State<'_, App>) -> Result<()> {
    with_core(app, |core| {
        core.clear_statistics();
        Ok(())
    })
    .await
}

/// Let the user choose where received files are saved, for all devices or for one of them.
#[tauri::command]
pub async fn pick_folder(
    app: State<'_, App>,
    system: State<'_, System>,
    fingerprint: Option<String>,
) -> Result<()> {
    let Some(target) = system.pick_folder().await? else {
        return Ok(());
    };
    with_core(app, move |core| {
        let snapshot = core.snapshot();
        let Some(fingerprint) = fingerprint else {
            let mut settings = snapshot.settings;
            settings.save_target = target;
            return core.update_settings(settings);
        };
        let device = snapshot.devices.into_iter().find(|device| device.fingerprint == fingerprint);
        let mut profile = device.and_then(|device| device.profile).unwrap_or_default();
        profile.save_target = Some(target);
        core.update_profile(&fingerprint, profile)
    })
    .await
}

/// Show a received file in another application.
#[tauri::command]
pub async fn open_file(system: State<'_, System>, uri: String) -> Result<()> {
    system.open_file(uri).await
}

/// Show a received folder in a file manager.
#[tauri::command]
pub async fn show_folder(system: State<'_, System>, uri: String) -> Result<()> {
    system.show_folder(uri).await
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

/// What the system allows while the application is hidden.
#[tauri::command]
pub async fn get_background(system: State<'_, System>) -> Result<Background> {
    system.background().await
}

/// What the system tells about the local network.
#[tauri::command]
pub async fn get_network(system: State<'_, System>) -> Result<NetworkInfo> {
    system.network().await
}

/// Open a page of the system settings: `battery` or `notifications`.
#[tauri::command]
pub async fn open_system_settings(system: State<'_, System>, page: String) -> Result<()> {
    system.open_system_settings(&page).await
}

/// Let the user feel that something has worked, or that it has not.
#[tauri::command]
pub async fn haptic(system: State<'_, System>, kind: String) -> Result<()> {
    system.haptic(&kind).await;
    Ok(())
}
