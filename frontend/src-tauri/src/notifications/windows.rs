use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use tauri::AppHandle;
use windows::{
    Data::Xml::Dom::XmlDocument,
    Foundation::TypedEventHandler,
    UI::Notifications::{
        NotificationSetting, ToastNotification, ToastNotificationManager, ToastNotifier,
    },
    core::{HSTRING, Result},
};

use super::Permission;

const GROUP: &str = "requests";
// Windows ignores toasts from an application without a Start menu shortcut.
// Development builds borrow the identity of PowerShell, which always has one.
const DEVELOPMENT_ID: &str =
    r"{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\WindowsPowerShell\v1.0\powershell.exe";

static SHOWN: Mutex<Option<HashMap<String, ToastNotification>>> = Mutex::new(None);

fn shown() -> MutexGuard<'static, Option<HashMap<String, ToastNotification>>> {
    SHOWN.lock().unwrap_or_else(PoisonError::into_inner)
}

fn application_id(app: &AppHandle) -> HSTRING {
    if tauri::is_dev() {
        DEVELOPMENT_ID.into()
    } else {
        app.config().identifier.as_str().into()
    }
}

fn notifier(app: &AppHandle) -> Result<ToastNotifier> {
    ToastNotificationManager::CreateToastNotifierWithId(&application_id(app))
}

pub fn initialize(app: &AppHandle) {
    // Requests from an earlier run that ended unexpectedly have expired.
    let _ = ToastNotificationManager::History()
        .and_then(|history| history.RemoveGroupWithId(&GROUP.into(), &application_id(app)));
}

fn content(title: &str, body: &str) -> Result<XmlDocument> {
    let document = XmlDocument::new()?;
    document.LoadXml(&HSTRING::from(
        "<toast><visual><binding template='ToastGeneric'><text/><text/></binding></visual></toast>",
    ))?;
    let texts = document.GetElementsByTagName(&"text".into())?;
    for (index, text) in [title, body].into_iter().enumerate() {
        texts
            .Item(index as u32)?
            .AppendChild(&document.CreateTextNode(&text.into())?)?;
    }
    Ok(document)
}

fn toast(app: &AppHandle, id: &str, title: &str, body: &str) -> Result<ToastNotification> {
    let toast = ToastNotification::CreateToastNotification(&content(title, body)?)?;
    toast.SetGroup(&GROUP.into())?;
    toast.SetExpiresOnReboot(true)?;
    let app = app.clone();
    let id = id.to_owned();
    toast.Activated(&TypedEventHandler::new(move |_, _| {
        super::open(&app, &id);
        Ok(())
    }))?;
    Ok(toast)
}

pub fn show(app: &AppHandle, id: String, title: &str, body: &str) {
    let result = toast(app, &id, title, body).and_then(|toast| {
        notifier(app)?.Show(&toast)?;
        Ok(toast)
    });
    match result {
        Ok(toast) => {
            shown().get_or_insert_default().insert(id, toast);
        }
        Err(error) => eprintln!("Could not show a notification: {error}"),
    }
}

pub fn withdraw(app: &AppHandle, id: String) {
    let toast = shown().as_mut().and_then(|shown| shown.remove(&id));
    if let Some(toast) = toast {
        // Hiding also removes the toast from the notification center.
        let _ = notifier(app).and_then(|notifier| notifier.Hide(&toast));
    }
}

pub fn permission(app: &AppHandle) -> Permission {
    let Ok(notifier) = notifier(app) else {
        return Permission::Unavailable;
    };
    match notifier.Setting() {
        // Windows has no setting for an application before its first toast.
        Ok(NotificationSetting::Enabled) | Err(_) => Permission::Allowed,
        Ok(_) => Permission::Blocked,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_toast_has_escaped_text_and_no_buttons() {
        let xml = content("Request", "a <b> & c").unwrap().GetXml().unwrap().to_string();
        assert!(xml.contains("<text>Request</text><text>a &lt;b&gt; &amp; c</text>"), "{xml}");
        assert!(!xml.contains("<action"));
    }
}
