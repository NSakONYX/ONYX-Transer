//! The icon in the system tray, and the main window that can hide there.
//!
//! Closing the window still closes the app. Only the setting “Minimize to tray” lets a
//! minimized window disappear from the taskbar while transfers and the receiver go on.
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};

use tauri::{
    AppHandle, Manager,
    menu::{MenuBuilder, MenuItem, MenuItemBuilder},
    tray::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent},
};

use crate::backend::{
    Backend,
    model::{QueueState, Snapshot, TransferStatus, View},
};
use crate::notifications::Notifications;

const NAME: &str = "ONYX Transfer";
const IDLE: &str = "No active transfers";

/// What the icon shows about transfers.
struct Shown {
    icon: TrayIcon,
    status: MenuItem<tauri::Wry>,
    text: String,
}

#[derive(Default)]
pub struct Tray {
    shown: Mutex<Option<Shown>>,
    available: AtomicBool,
    hides_window: AtomicBool,
}

impl Tray {
    pub fn update(&self, view: &View) {
        // The last known choice stays valid while the backend is reconnecting.
        let Some(snapshot) = &view.snapshot else { return };
        self.hides_window
            .store(snapshot.settings.minimize_to_tray, Ordering::Relaxed);
        let text = summary(snapshot);
        let changed = {
            let mut shown = self.shown.lock().unwrap_or_else(PoisonError::into_inner);
            shown.as_mut().filter(|shown| shown.text != text).map(|shown| {
                shown.text.clone_from(&text);
                (shown.icon.clone(), shown.status.clone())
            })
        };
        // These calls wait for the main thread, so the lock must be free.
        if let Some((icon, status)) = changed {
            let _ = status.set_text(&text);
            let _ = icon.set_tooltip(Some(if text == IDLE {
                NAME.to_owned()
            } else {
                format!("{NAME} – {text}")
            }));
        }
    }

    /// Whether a minimized window should disappear. Without an icon it could get lost.
    fn hides_window(&self) -> bool {
        self.available.load(Ordering::Relaxed) && self.hides_window.load(Ordering::Relaxed)
    }
}

fn summary(snapshot: &Snapshot) -> String {
    let active = snapshot
        .transfers
        .iter()
        .filter(|transfer| transfer.status == TransferStatus::Active)
        .count();
    let waiting = snapshot
        .queue
        .iter()
        .filter(|item| item.state == QueueState::Queued)
        .count();
    let plural = if active == 1 { "" } else { "s" };
    match (active, waiting) {
        (0, 0) => IDLE.to_owned(),
        (_, 0) => format!("{active} active transfer{plural}"),
        (0, _) => format!("{waiting} waiting in the queue"),
        _ => format!("{active} active transfer{plural}, {waiting} waiting"),
    }
}

/// Add the icon. The app also works without one, for example on a desktop without a tray.
pub fn initialize(app: &AppHandle) {
    // The library for Linux trays panics if the system does not have AppIndicator.
    let built = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| build(app)));
    match built {
        Ok(Ok(shown)) => {
            let tray = app.state::<Tray>();
            *tray.shown.lock().unwrap_or_else(PoisonError::into_inner) = Some(shown);
            tray.available.store(true, Ordering::Relaxed);
        }
        Ok(Err(error)) => eprintln!("Could not add the tray icon: {error}"),
        Err(_) => eprintln!("The tray icon needs the AppIndicator library."),
    }
}

fn build(app: &AppHandle) -> tauri::Result<Shown> {
    let status = MenuItemBuilder::new(IDLE).enabled(false).build(app)?;
    let mut menu = MenuBuilder::new(app)
        .item(&status)
        .separator()
        .text("open", format!("Open {NAME}"));
    // Wayland does not tell an app that its window was minimized.
    if cfg!(target_os = "linux") {
        menu = menu.text("hide", "Hide window");
    }
    let menu = menu.separator().text("quit", "Quit").build()?;
    let mut icon = TrayIconBuilder::with_id("main")
        .tooltip(NAME)
        .menu(&menu)
        .show_menu_on_left_click(cfg!(target_os = "macos"))
        .on_menu_event(|app, event| match event.id().as_ref() {
            "open" => show_window(app),
            "hide" => hide_window(app),
            "quit" => app.state::<Arc<Backend>>().request_exit(app.clone()),
            _ => {}
        })
        .on_tray_icon_event(|icon, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
                && !cfg!(target_os = "macos")
            {
                show_window(icon.app_handle());
            }
        });
    if let Some(image) = app.default_window_icon() {
        icon = icon.icon(image.clone());
    }
    Ok(Shown {
        icon: icon.build(app)?,
        status,
        text: IDLE.to_owned(),
    })
}

pub fn show_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

fn hide_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.hide();
    }
    // Requests now need a notification.
    app.state::<Notifications>().set_focused(app, false);
}

/// The size of the window has changed, which includes minimizing it.
pub fn window_resized(app: &AppHandle) {
    if app.state::<Tray>().hides_window()
        && app
            .get_webview_window("main")
            .is_some_and(|window| window.is_minimized().unwrap_or(false))
    {
        hide_window(app);
    }
}

#[tauri::command]
pub fn has_tray(tray: tauri::State<'_, Tray>) -> bool {
    tray.available.load(Ordering::Relaxed)
}
