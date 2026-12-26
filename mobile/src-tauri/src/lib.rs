//! The mobile application: a window with the user interface, the core that does the work, and
//! the functions of the operating system that both need.
mod commands;
#[cfg_attr(target_os = "android", path = "android.rs")]
#[cfg_attr(not(target_os = "android"), path = "preview.rs")]
mod system;

use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread;
use std::time::Duration;

use onyx_mobile_core::app::{Config, Core, Document, Snapshot};
use onyx_mobile_core::settings::Theme;
use serde::Serialize;
use tauri::ipc::Channel;
use tauri::{Manager, Wry};

use system::System;

/// More updates than this are not visible.
const UPDATE_INTERVAL: Duration = Duration::from_millis(100);

/// What the operating system reports to the application.
pub enum SystemEvent {
    Network,
    Visible(bool),
    /// Another application has shared documents.
    Shared(Vec<Document>),
}

/// What the user interface receives.
#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Update {
    State { state: Box<Snapshot> },
    /// Shared documents have been added to the selection.
    Shared { added: usize, refused: usize },
    /// The application cannot work.
    Broken { message: String },
}

#[derive(Default)]
struct Shared {
    core: Option<Result<Core, String>>,
    /// The user interface. A reloaded page replaces the previous one.
    listener: Option<Channel<Update>>,
    /// Documents that arrived before the page was ready.
    shared: Option<(usize, usize)>,
    visible: bool,
}

/// The parts of the application that outlive a page.
#[derive(Clone, Default)]
pub struct App {
    shared: Arc<(Mutex<Shared>, Condvar)>,
}

impl App {
    fn change<T>(&self, change: impl FnOnce(&mut Shared) -> T) -> T {
        let (shared, changed) = &*self.shared;
        let result = change(&mut shared.lock().unwrap_or_else(PoisonError::into_inner));
        changed.notify_all();
        result
    }

    /// Wait until the core has started.
    pub fn core(&self) -> Result<Core, String> {
        let (shared, changed) = &*self.shared;
        let shared = shared.lock().unwrap_or_else(PoisonError::into_inner);
        let shared = changed
            .wait_while(shared, |shared| shared.core.is_none())
            .unwrap_or_else(PoisonError::into_inner);
        shared.core.clone().unwrap_or_else(|| Err("The app has not started.".to_owned()))
    }

    pub fn listen(&self, channel: Channel<Update>) {
        self.change(|shared| shared.listener = Some(channel));
        if let Ok(core) = self.core() {
            // Wakes the thread that sends the state.
            core.refresh();
        }
    }

    fn send(&self, update: Update) {
        let listener = self.change(|shared| shared.listener.clone());
        if let Some(listener) = listener
            && let Err(error) = listener.send(update)
        {
            eprintln!("The user interface did not take an update: {error}");
        }
    }

    fn handle(&self, core: &Core, event: SystemEvent) {
        match event {
            SystemEvent::Network => core.network_changed(),
            SystemEvent::Visible(visible) => {
                self.change(|shared| shared.visible = visible);
                core.set_foreground(visible);
            }
            SystemEvent::Shared(documents) => {
                let offered = documents.len();
                let refused = core.add_files(documents);
                self.change(|shared| shared.shared = Some((offered - refused, refused)));
                core.refresh();
            }
        }
    }

    /// Open the core and keep the user interface up to date. This never returns.
    fn run(&self, system: &System) {
        let opened = system.info().and_then(|info| {
            Core::open(
                Config {
                    data: info.data_directory,
                    device_name: info.device_name,
                    local: system::PORTS,
                    remote: system::PORTS,
                },
                system.platform(),
            )
            .map_err(|error| error.to_string())
        });
        self.change(|shared| {
            shared.visible = true;
            shared.core = Some(opened.clone());
        });
        let core = match opened {
            Ok(core) => core,
            Err(message) => {
                eprintln!("The application could not start: {message}");
                loop {
                    self.send(Update::Broken { message: message.clone() });
                    thread::sleep(Duration::from_secs(1));
                }
            }
        };
        {
            let (app, core) = (self.clone(), core.clone());
            system.watch(move |event| app.handle(&core, event));
        }

        let mut revision = 0;
        let mut theme = None;
        loop {
            revision = core.wait_for_change(revision, Duration::from_secs(3600));
            let (ready, shared) = self.change(|shared| {
                let ready = shared.listener.is_some() && shared.visible;
                (ready, if ready { shared.shared.take() } else { None })
            });
            // A hidden page does not need every step. It gets the state when it is visible.
            if ready {
                let state = Box::new(core.snapshot());
                if theme != Some(state.settings.theme) {
                    theme = Some(state.settings.theme);
                    system.set_appearance(state.settings.theme == Theme::Light);
                }
                self.send(Update::State { state });
                if let Some((added, refused)) = shared {
                    self.send(Update::Shared { added, refused });
                }
            }
            thread::sleep(UPDATE_INTERVAL);
        }
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::<Wry>::new()
        .plugin(system::init())
        .setup(|handle| {
            let app = App::default();
            handle.manage(app.clone());
            let system = handle.state::<System>().inner().clone();
            thread::Builder::new().name("onyx-app".to_owned()).spawn(move || app.run(&system))?;
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::listen,
            commands::get_history,
            commands::clear_history,
            commands::pick_files,
            commands::deselect,
            commands::send,
            commands::pause,
            commands::resume,
            commands::cancel,
            commands::save_again,
            commands::answer,
            commands::pair,
            commands::answer_pairing,
            commands::get_pairing_code,
            commands::dismiss_pairing,
            commands::remove_device,
            commands::connect,
            commands::close_connection,
            commands::update_settings,
            commands::pick_folder,
            commands::open_file,
            commands::share_files,
            commands::show_saved,
            commands::request_notifications,
        ])
        .run(tauri::generate_context!())
        .expect("the application could not start");
}
