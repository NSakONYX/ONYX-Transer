//! The mobile application: a window with the user interface, the core that does the work, and
//! the functions of the operating system that both need.
#[cfg(target_os = "android")]
mod bridge;
mod commands;
#[cfg_attr(target_os = "android", path = "android.rs")]
#[cfg_attr(not(target_os = "android"), path = "preview.rs")]
mod system;

use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use onyx_mobile_core::app::{Config, Core, Document, Progress, Revision, Snapshot};
use onyx_mobile_core::settings::Theme;
use serde::{Deserialize, Serialize};
use tauri::ipc::Channel;
use tauri::{Manager, Wry};

use system::System;

/// More updates than this are not visible.
const UPDATE_INTERVAL: Duration = Duration::from_millis(100);
/// How often the numbers of running transfers change on the screen.
const PROGRESS_INTERVAL: Duration = Duration::from_millis(400);

/// What the operating system reports to the application.
pub enum SystemEvent {
    Network,
    Visible(bool),
    /// Another application has shared documents, and some without access to them.
    Shared { documents: Vec<Document>, denied: usize },
    /// The user has pressed a notification that leads to something.
    Open(String),
    /// The user has pressed a button of a notification.
    Action(String),
}

/// What the system allows the application to do while it is hidden.
#[derive(Serialize, Deserialize)]
pub struct Background {
    pub notifications: bool,
    /// The system does not save energy by stopping the network of the application.
    pub unrestricted: bool,
}

/// What the system tells about the local network. It does not know everything on every device.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct NetworkInfo {
    /// `wifi` or `ethernet`.
    pub kind: Option<String>,
    pub megahertz: Option<u32>,
    /// The nominal speeds of the Wi-Fi, which no transfer reaches.
    pub send_mbps: Option<u32>,
    pub receive_mbps: Option<u32>,
}

/// What the user interface receives.
#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Update {
    State { state: Box<Snapshot> },
    /// Only the numbers of running transfers have changed.
    Progress { transfers: Vec<Progress> },
    /// Shared documents have been added to the selection.
    Shared { added: usize, refused: usize, denied: usize },
    /// Show what a notification leads to, or `selection`.
    Open { target: String },
    /// The application cannot work.
    Broken { message: String },
}

#[derive(Default)]
struct Shared {
    core: Option<Result<Core, String>>,
    /// The user interface. A reloaded page replaces the previous one.
    listener: Option<Channel<Update>>,
    /// What happened before the page was ready.
    pending: Vec<Update>,
    visible: bool,
    /// The page has not seen the current state yet.
    outdated: bool,
}

impl Shared {
    fn is_watched(&self) -> bool {
        self.listener.is_some() && self.visible
    }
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
        self.change(|shared| {
            shared.listener = Some(channel);
            shared.outdated = true;
        });
        if let Ok(core) = self.core() {
            // Wakes the thread that sends the state.
            core.refresh();
        }
    }

    /// The page is gone, but the application can still be working.
    #[cfg(target_os = "android")]
    fn page_closed(&self) {
        self.change(|shared| shared.listener = None);
    }

    /// Whether the application has something to do without a page. This never waits.
    #[cfg(target_os = "android")]
    fn is_working(&self) -> bool {
        self.change(|shared| shared.core.clone())
            .is_some_and(|core| core.is_ok_and(|core| core.is_working()))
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
                self.change(|shared| {
                    shared.visible = visible;
                    shared.outdated |= visible;
                });
                core.set_foreground(visible);
            }
            SystemEvent::Shared { documents, denied } => {
                let update = match core.share(documents) {
                    Some((added, refused)) => Update::Shared { added, refused, denied },
                    // The state asks the user what to do with them.
                    None => Update::Open { target: "selection".to_owned() },
                };
                self.show(core, update);
            }
            SystemEvent::Open(target) => self.show(core, Update::Open { target }),
            SystemEvent::Action(id) => {
                // This arrives on the main thread, which the core needs for its answer.
                let core = core.clone();
                thread::spawn(move || core.act(&id));
            }
        }
    }

    fn show(&self, core: &Core, update: Update) {
        self.change(|shared| shared.pending.push(update));
        core.refresh();
    }

    /// Wait until somebody sees the page. Returns whether it needs the whole state.
    fn wait_for_page(&self) -> bool {
        let (shared, changed) = &*self.shared;
        let shared = shared.lock().unwrap_or_else(PoisonError::into_inner);
        let mut shared = changed
            .wait_while(shared, |shared| !shared.is_watched())
            .unwrap_or_else(PoisonError::into_inner);
        std::mem::take(&mut shared.outdated)
    }

    /// Open the core and keep the user interface up to date. This never returns.
    fn run(&self, system: &System) {
        let opened = system.info().and_then(|info| {
            Core::open(
                Config {
                    data: info.data_directory,
                    device_name: info.device_name,
                    app_version: env!("CARGO_PKG_VERSION").to_owned(),
                    system: info.system,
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

        let mut seen = Revision::default();
        let mut reported = Instant::now();
        let mut theme = None;
        loop {
            // A hidden page does not need every step. It gets the state when it is visible.
            let outdated = self.wait_for_page();
            let current = if outdated {
                core.wait_for_change(Revision::default(), Duration::ZERO)
            } else {
                core.wait_for_change(seen, Duration::from_secs(3600))
            };
            if outdated || current.state != seen.state {
                let state = Box::new(core.snapshot());
                if theme != Some(state.settings.theme) {
                    theme = Some(state.settings.theme);
                    system.set_appearance(state.settings.theme == Theme::Light);
                }
                self.send(Update::State { state });
                for update in self.change(|shared| std::mem::take(&mut shared.pending)) {
                    self.send(update);
                }
                seen = current;
            } else if current != seen && reported.elapsed() >= PROGRESS_INTERVAL {
                reported = Instant::now();
                self.send(Update::Progress { transfers: core.progress() });
                seen = current;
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
            commands::pick_source_folder,
            commands::answer_share,
            commands::deselect,
            commands::set_exclusions,
            commands::send,
            commands::pause,
            commands::resume,
            commands::resend,
            commands::cancel,
            commands::save_again,
            commands::answer,
            commands::pick_version,
            commands::retry_operation,
            commands::cancel_operation,
            commands::dismiss_operation,
            commands::save_group,
            commands::delete_group,
            commands::save_exclusions,
            commands::save_transfer,
            commands::rename_preset,
            commands::delete_preset,
            commands::use_preset,
            commands::request_files,
            commands::cancel_file_request,
            commands::decline_file_request,
            commands::answer_file_request,
            commands::dismiss_file_request,
            commands::check_link,
            commands::cancel_link_check,
            commands::answer_link_request,
            commands::stop_serving,
            commands::test_storage,
            commands::cancel_storage_test,
            commands::save_link_report,
            commands::verify,
            commands::cancel_verify,
            commands::pair,
            commands::pair_with_invitation,
            commands::answer_pairing,
            commands::get_pairing_code,
            commands::dismiss_pairing,
            commands::remove_device,
            commands::connect,
            commands::close_connection,
            commands::update_settings,
            commands::update_profile,
            commands::get_statistics,
            commands::clear_statistics,
            commands::pick_folder,
            commands::open_file,
            commands::show_folder,
            commands::share_files,
            commands::show_saved,
            commands::request_notifications,
            commands::get_background,
            commands::get_network,
            commands::open_system_settings,
            commands::haptic,
        ])
        .build(tauri::generate_context!())
        .expect("the application could not start")
        .run(|handle, event| {
            #[cfg(target_os = "android")]
            stay(handle, event);
            #[cfg(not(target_os = "android"))]
            let _ = (handle, event);
        });
}

/// The user can remove the application from the recent apps while it transfers files, or while
/// its receiver stays available. The notification then remains, and it can stop the work.
#[cfg(target_os = "android")]
fn stay(handle: &tauri::AppHandle, event: tauri::RunEvent) {
    match event {
        tauri::RunEvent::ExitRequested { code: None, api, .. } => {
            let app = handle.state::<App>();
            app.page_closed();
            if app.is_working() {
                api.prevent_exit();
            }
        }
        // The user has opened the application again.
        tauri::RunEvent::ActivityRequested { activity_id, .. } => {
            let created = handle.config().app.windows.first().map(|config| {
                tauri::WebviewWindowBuilder::from_config(handle, config)?
                    .activity_id(activity_id)
                    .build()
            });
            if let Some(Err(error)) = created {
                eprintln!("The window could not be opened: {error}");
            }
        }
        _ => {}
    }
}
