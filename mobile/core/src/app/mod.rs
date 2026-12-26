//! The state of the application and everything that the user interface can do with it.
mod connect;
mod file_requests;
mod folders;
mod groups;
mod incoming;
mod integrity;
mod link;
mod operations;
mod outgoing;
mod presets;
mod queue;
mod report;
mod service;
mod versions;

use std::collections::HashMap;
use std::fs;
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use onyx_engine::configuration::{self, Configuration};
use onyx_engine::events::{Event, plain_path};
use onyx_engine::host::{self, Host};
use onyx_engine::invitation::{Invitation, MAX_ADDRESSES, Unreadable};
use onyx_engine::resume_store::Store;
use onyx_engine::tls::{
    FILES_ALPN, FOLDER_ALPN, LINK_ALPN, RECEIPT_ALPN, REQUEST_ALPN, SELECTION_ALPN, UPDATE_ALPN,
};
use serde::Serialize;

use crate::identity::{Identity, hex, is_device_name, random_bytes};
use crate::network::{Ports, is_lan, now};
use crate::pairing::{self, Pairing};
use crate::platform::{Conditions, Notice, NoticeKind, Platform, SaveTarget};
use crate::profile::{LinkTests, Profile};
use crate::settings::Settings;
use crate::statistics::{Record, Statistics, Summary};
use crate::storage;
use crate::transfer::{Direction, FileStatus, Measured, Phase, Status, Transfer};
use crate::trust::{TrustStore, TrustedDevice};

pub use connect::Connection;
pub use file_requests::{FileRequest, RequestStatus, Side};
pub use folders::{Excluded, SelectedFolder, Skipped};
pub use groups::Group;
pub use incoming::Request;
pub use integrity::IntegrityCheck;
pub use link::{LinkState, LocalTest};
pub use operations::Operation;
pub use outgoing::{Document, Resent, SelectedFile};
pub use presets::{Prepared, Preset};
pub use report::SavedReport;
pub use versions::Version;
pub use onyx_engine::folder::exclusions::Rules;

const HISTORY: usize = 500;
/// The system limits how many documents an application can keep access to. This many of them
/// stay available for sending them again.
const KEPT_SOURCES: usize = 100;
/// How long a device counts as available after its last sign of life.
const PRESENCE: Duration = Duration::from_secs(16);
const MAX_OBSERVATIONS: usize = 256;

pub struct Config {
    /// A private directory of the application.
    pub data: PathBuf,
    /// Used until the user chooses another name.
    pub device_name: String,
    /// The version of this application, which paired devices learn in a connection check.
    pub app_version: String,
    /// The name and the version of the operating system.
    pub system: String,
    pub local: Ports,
    pub remote: Ports,
}

/// What another device has told about itself. Only a paired device can prove it later.
#[derive(Clone)]
struct Observation {
    name: String,
    address: SocketAddr,
    receiver: bool,
    /// Unknown if the device does not announce it.
    pairing: Option<bool>,
    at: Instant,
}

/// The work of one outgoing transfer.
#[derive(Default)]
struct Job {
    pause: bool,
    cancel: bool,
    session: Option<u64>,
    /// All files of the session have been accepted together.
    batch: bool,
    /// The user has not asked for this attempt.
    automatic: bool,
    /// Some data has been transferred.
    moved: bool,
    obstacle: Option<queue::Obstacle>,
    /// How the engine ended the session.
    ended: Option<Status>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct ReceiverState {
    pub running: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// The measurement of the file that a transfer works on.
struct Meter {
    started: Instant,
    offset: u64,
    /// What was measured before this file.
    base: Measured,
}

struct State {
    revision: u64,
    /// Counts changes that only move a running transfer forward.
    progress: u64,
    history_revision: u64,
    settings: Settings,
    devices: Vec<TrustedDevice>,
    /// What the user has decided about paired devices, by their fingerprints.
    profiles: HashMap<String, Profile>,
    groups: Vec<Group>,
    /// The last address of a paired device.
    addresses: HashMap<String, SocketAddr>,
    /// When a paired device has last proven its identity.
    contacts: HashMap<String, String>,
    observations: HashMap<String, Observation>,
    connection: Option<Connection>,
    selection: Vec<SelectedFile>,
    /// How many items have been selected since the start.
    selections: u64,
    /// What the selected folders leave out.
    exclusions: Rules,
    /// Documents of another application that wait for a decision about the selection.
    shared: Vec<Document>,
    requests: Vec<Request>,
    file_requests: Vec<FileRequest>,
    link: LinkState,
    presets: Vec<Preset>,
    integrity: Option<IntegrityCheck>,
    transfers: Vec<Transfer>,
    history: Vec<Transfer>,
    /// What was sent to several devices at once, the newest first.
    operations: Vec<Operation>,
    /// Documents that nothing needs any more.
    released: Vec<String>,
    jobs: HashMap<String, Job>,
    retries: HashMap<String, queue::Retry>,
    meters: HashMap<String, Meter>,
    conditions: Conditions,
    /// The transfers of the running engine sessions.
    sessions: HashMap<u64, String>,
    receiver: ReceiverState,
    foreground: bool,
    hidden_since: Instant,
    /// Empty without a local network.
    own_addresses: Vec<IpAddr>,
}

#[derive(Serialize)]
pub struct DeviceView {
    /// The name that the user has chosen, or the one of the device.
    pub name: String,
    /// The name that the device gives itself.
    pub device_name: String,
    pub fingerprint: String,
    pub paired: bool,
    /// The device has been seen within the last seconds.
    pub online: bool,
    pub receiver_available: bool,
    pub pairing_available: Option<bool>,
    pub pairing_unconfirmed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
    /// When it has last proven its identity.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_contact: Option<String>,
    /// Missing if the device is not paired.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile: Option<Profile>,
}

/// Documents that another application has shared while a selection was prepared.
#[derive(Serialize)]
pub struct SharedView {
    pub count: usize,
    pub name: String,
}

/// The part of a running transfer that changes all the time.
#[derive(Serialize)]
pub struct Progress {
    pub id: String,
    pub speed: f64,
    pub measured: Option<Measured>,
    pub phase: Option<Phase>,
    pub files: Vec<FileProgress>,
}

#[derive(Serialize)]
pub struct FileProgress {
    pub index: usize,
    pub transferred: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub files_done: Option<u32>,
}

/// A point in the changes of the state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Revision {
    pub state: u64,
    /// Changes that `Core::progress` tells completely.
    pub progress: u64,
}

#[derive(Serialize)]
pub struct OwnDevice {
    pub name: String,
    pub fingerprint: String,
    pub addresses: Vec<String>,
    /// The content of the QR code with which another device can start pairing.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub invitation: Option<String>,
}

/// Everything that the user interface shows except the history.
#[derive(Serialize)]
pub struct Snapshot {
    pub revision: u64,
    pub history_revision: u64,
    pub device: OwnDevice,
    pub settings: Settings,
    pub receiver: ReceiverState,
    pub devices: Vec<DeviceView>,
    pub groups: Vec<Group>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub connection: Option<Connection>,
    pub pairing: pairing::Snapshot,
    pub selection: Vec<SelectedFile>,
    pub exclusions: Rules,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shared: Option<SharedView>,
    pub requests: Vec<Request>,
    /// Without those that the user has removed.
    pub file_requests: Vec<FileRequest>,
    pub link: LinkState,
    pub presets: Vec<Preset>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub integrity: Option<IntegrityCheck>,
    pub transfers: Vec<Transfer>,
    pub operations: Vec<Operation>,
}

struct Inner {
    config: Config,
    platform: Arc<dyn Platform>,
    identity: Arc<Identity>,
    trust: Arc<TrustStore>,
    pairing: OnceLock<Arc<Pairing>>,
    state: Mutex<State>,
    changed: Condvar,
    /// Received files that wait to be saved: the transfer and the index of the file.
    exports: Sender<(String, usize)>,
    /// The directory in which files arrive, in the form that the engine reports.
    inbox: PathBuf,
    /// Holds copies of documents that can be read only once.
    outbox: PathBuf,
    /// Holds the digests of received folders.
    records: PathBuf,
    /// The contents of selected folders and of those that are being sent.
    listings: Mutex<HashMap<String, Arc<folders::Listing>>>,
    statistics: Mutex<Statistics>,
    /// The platform has been asked to keep the process alive.
    working: AtomicBool,
}

/// The running application. There can be only one in a process.
#[derive(Clone)]
pub struct Core(Arc<Inner>);

impl Core {
    /// This reads and writes files and must not run on the main thread of the system.
    pub fn open(config: Config, platform: Arc<dyn Platform>) -> io::Result<Self> {
        let directory = |name: &str| -> io::Result<PathBuf> {
            let path = config.data.join(name);
            fs::create_dir_all(&path)?;
            let path = path.canonicalize()?;
            Ok(plain_path(&path).map_or(path, PathBuf::from))
        };
        let identity = Arc::new(Identity::open(&directory("identity")?, &*platform)?);
        let trust = Arc::new(TrustStore::open(&directory("peers")?)?);
        let resume = directory("resume")?;
        let (inbox, outbox) = (directory("inbox")?, directory("outbox")?);
        let records = directory("integrity")?;

        let mut settings: Settings =
            storage::read_json(&config.data.join("settings.json")).unwrap_or_default();
        if !is_device_name(&settings.device_name) {
            settings.device_name = device_name(&config.device_name);
        }
        let (exports, saving) = mpsc::channel();
        let history: Vec<Transfer> =
            storage::read_json(&config.data.join("history.json")).unwrap_or_default();
        let statistics = Statistics::open(config.data.join("statistics.jsonl"), &history);
        let devices = trust.list()?;
        let paired =
            |id: &str| devices.iter().any(|device| device.identity.fingerprint == id);
        let link = LinkState::open(link::read_results(&config.data, &paired));
        let file_requests = file_requests::read(&config.data, &paired);
        let groups = storage::read_json(&config.data.join("groups.json")).unwrap_or_default();
        let groups = groups::known_members(groups, &paired);
        let inner = Arc::new(Inner {
            listings: Mutex::default(),
            statistics: Mutex::new(statistics),
            working: AtomicBool::new(false),
            state: Mutex::new(State {
                revision: 1,
                progress: 0,
                history_revision: 1,
                devices,
                profiles: storage::read_json(&config.data.join("profiles.json"))
                    .unwrap_or_default(),
                groups,
                addresses: storage::read_json(&config.data.join("addresses.json"))
                    .unwrap_or_default(),
                contacts: storage::read_json(&config.data.join("contacts.json"))
                    .unwrap_or_default(),
                observations: HashMap::new(),
                connection: None,
                selection: Vec::new(),
                selections: 0,
                exclusions: Rules::default(),
                shared: Vec::new(),
                requests: Vec::new(),
                file_requests,
                link,
                presets: storage::read_json(&config.data.join("presets.json"))
                    .unwrap_or_default(),
                integrity: None,
                transfers: storage::read_json(&config.data.join("transfers.json"))
                    .unwrap_or_default(),
                history,
                operations: storage::read_json(&config.data.join("operations.json"))
                    .unwrap_or_default(),
                released: Vec::new(),
                jobs: HashMap::new(),
                retries: HashMap::new(),
                meters: HashMap::new(),
                conditions: Conditions::default(),
                sessions: HashMap::new(),
                receiver: ReceiverState::default(),
                foreground: true,
                hidden_since: Instant::now(),
                own_addresses: own_addresses(),
                settings,
            }),
            config,
            platform,
            identity,
            trust,
            pairing: OnceLock::new(),
            changed: Condvar::new(),
            exports,
            inbox,
            outbox,
            records,
        });
        let pairing = Pairing::new(
            Arc::clone(&inner.identity),
            Arc::clone(&inner.trust),
            Arc::new(PairingContext(Arc::clone(&inner))),
            inner.config.remote.pairing,
        );
        let _ = inner.pairing.set(pairing);

        let embedded = host::embed(Host {
            fingerprint: inner.identity.fingerprint.clone(),
            certificate_pem: inner.identity.certificate_pem.clone().into_bytes(),
            private_key_pem: inner.identity.private_key_pem.as_bytes().to_vec().into(),
            ca_pem: inner.identity.ca_pem.clone().into_bytes(),
            trust_directory: inner.trust.directory().to_owned(),
            resume_directory: resume,
            // Only the core knows where a folder is saved in the end.
            integrity_directory: None,
            app_version: inner.config.app_version.clone(),
            protocols: vec![
                UPDATE_ALPN,
                FOLDER_ALPN,
                SELECTION_ALPN,
                FILES_ALPN,
                LINK_ALPN,
                REQUEST_ALPN,
                RECEIPT_ALPN,
            ],
            open_source: {
                let inner = Arc::clone(&inner);
                Box::new(move |location| inner.open_source(location))
            },
            read_folder: {
                let inner = Arc::clone(&inner);
                Box::new(move |location, exclusions, check| {
                    inner.read_folder(location, exclusions, check)
                })
            },
            open_folder_file: {
                let inner = Arc::clone(&inner);
                Box::new(move |location, file| inner.open_folder_file(location, file))
            },
            open_base: {
                let inner = Arc::clone(&inner);
                Box::new(move |location, manifest, check| inner.open_base(location, manifest, check))
            },
            folder_verified: Box::new(folders::write_contents),
            report: {
                let inner = Arc::clone(&inner);
                Box::new(move |event| inner.handle(event))
            },
        });
        if !embedded {
            return Err(io::Error::other("The application is already running"));
        }
        inner.configure_engine();
        inner.recover();

        for (name, run) in [
            ("onyx-service", service::supervise as fn(Arc<Inner>)),
            ("onyx-probe", connect::watch_known_devices),
        ] {
            let inner = Arc::clone(&inner);
            thread::Builder::new().name(name.to_owned()).spawn(move || run(inner))?;
        }
        // Deleting large folders that nobody has continued can take a while.
        let cleaned = Arc::clone(&inner);
        thread::Builder::new().name("onyx-clean".to_owned()).spawn(move || {
            cleaned.remove_old_records();
            if let Ok(store) = Store::open() {
                store.clean();
            }
        })?;
        let exporter = Arc::clone(&inner);
        thread::Builder::new().name("onyx-export".to_owned()).spawn(move || {
            for (id, index) in saving {
                exporter.save_file(&id, index);
            }
        })?;
        Ok(Self(inner))
    }

    pub fn snapshot(&self) -> Snapshot {
        self.0.snapshot()
    }

    /// Wait until something has changed since the given revision. Returns the current one.
    pub fn wait_for_change(&self, revision: Revision, timeout: Duration) -> Revision {
        let state = self.0.state();
        self.0
            .changed
            .wait_timeout_while(state, timeout, |state| state.current() == revision)
            .unwrap_or_else(PoisonError::into_inner)
            .0
            .current()
    }

    /// How far the running transfers are. This is much smaller than a snapshot.
    pub fn progress(&self) -> Vec<Progress> {
        let state = self.0.state();
        let running = state.transfers.iter().filter(|transfer| transfer.status.is_running());
        running
            .map(|transfer| Progress {
                id: transfer.id.clone(),
                speed: transfer.speed,
                measured: transfer.measured,
                phase: transfer.phase,
                files: transfer
                    .files
                    .iter()
                    .enumerate()
                    .filter(|(_, file)| file.status == FileStatus::Active)
                    .map(|(index, file)| FileProgress {
                        index,
                        transferred: file.transferred,
                        files_done: file.folder.as_ref().map(|folder| folder.files_done),
                    })
                    .collect(),
            })
            .collect()
    }

    /// Wake everyone who waits for a change, for example a new page that has no state yet.
    pub fn refresh(&self) {
        self.0.touch(&mut self.0.state());
    }

    /// Finished transfers, the newest first.
    pub fn history(&self) -> Vec<Transfer> {
        self.0.state().history.clone()
    }

    /// Forget finished transfers. Received files stay where they are.
    pub fn clear_history(&self, id: Option<&str>) {
        let mut state = self.0.state();
        let (kept, removed) = std::mem::take(&mut state.history)
            .into_iter()
            .partition::<Vec<_>, _>(|transfer| id.is_some_and(|id| transfer.id != id));
        state.history = kept;
        for transfer in &removed {
            onyx_engine::integrity::remove_record(&self.0.records, &transfer.id);
        }
        let sources = removed.into_iter().flat_map(|transfer| transfer.files);
        state.released.extend(sources.filter_map(|file| file.source));
        self.0.save_history(&mut state);
        self.0.forget_operations(&mut state);
        self.0.touch(&mut state);
        drop(state);
        self.0.release_unused();
    }

    /// What was transferred between the edges, which are seconds since the Unix epoch. One
    /// part of a chart lies between every two of them.
    pub fn statistics(&self, edges: &[i64]) -> Summary {
        let mut summary = self.0.statistics().summary(edges);
        let state = self.0.state();
        for device in &mut summary.devices {
            // A device that is not paired any more keeps the name it had.
            if state.is_paired(&device.fingerprint) {
                device.name = state.peer_name(&device.fingerprint);
            }
        }
        summary
    }

    pub fn clear_statistics(&self) {
        self.0.statistics().clear();
    }

    /// Change what the user has decided about a paired device.
    pub fn update_profile(&self, fingerprint: &str, profile: Profile) -> Result<(), String> {
        let profile = profile.check()?;
        let mut state = self.0.state();
        let device =
            state.devices.iter().find(|device| device.identity.fingerprint == fingerprint);
        match device {
            None => return Err("This device is not paired any more.".to_owned()),
            Some(device) if device.pairing_unconfirmed && profile.auto_accept => {
                return Err("The pairing of this device is not confirmed.".to_owned());
            }
            _ => {}
        }
        let old = state.profiles.insert(fingerprint.to_owned(), profile);
        self.0.save_profiles(&state);
        let released = old.and_then(|profile| profile.save_target);
        state.released.extend(released.and_then(uri_of));
        self.0.touch(&mut state);
        drop(state);
        self.0.release_unused();
        Ok(())
    }

    /// Take documents of another application. They wait for a decision if the user has
    /// already prepared something else. Returns how many were added and refused.
    pub fn share(&self, documents: Vec<Document>) -> Option<(usize, usize)> {
        let offered = documents.len();
        {
            let mut state = self.0.state();
            if !state.selection.is_empty() && offered > 0 {
                state.shared = documents;
                self.0.touch(&mut state);
                return None;
            }
        }
        let refused = self.add_files(documents);
        Some((offered - refused, refused))
    }

    /// Decide about shared documents: `add`, `replace` or anything else to forget them.
    /// Returns how many could not be added.
    pub fn answer_share(&self, action: &str) -> usize {
        let documents = {
            let mut state = self.0.state();
            self.0.touch(&mut state);
            std::mem::take(&mut state.shared)
        };
        if action == "replace" {
            self.deselect(None);
        }
        if matches!(action, "add" | "replace") { self.add_files(documents) } else { 0 }
    }

    /// Do what a button in a notification says.
    pub fn act(&self, action: &str) {
        match action.split_once(':') {
            Some(("cancel", id)) => self.cancel(id),
            Some(("pause", id)) => self.pause(id),
            Some(("decline", id)) => {
                if let Ok(id) = id.parse() {
                    let _ = self.answer(id, false, None, None);
                }
            }
            Some(("decline_link", id)) => {
                let _ = self.answer_link_request(id, false);
            }
            Some(("decline_files", id)) => {
                let _ = self.decline_file_request(id);
            }
            None if action == "cancel_link" => {
                self.cancel_link_check();
                self.cancel_storage_test();
                self.stop_serving();
            }
            None if action == "cancel_verify" => self.cancel_verify(),
            None if action == "stop_receiver" => {
                let mut settings = self.0.state().settings.clone();
                settings.keep_receiver = false;
                if let Err(error) = self.update_settings(settings) {
                    eprintln!("{error}");
                }
            }
            _ => eprintln!("Unknown action: {action}"),
        }
    }

    pub fn update_settings(&self, mut settings: Settings) -> Result<(), String> {
        settings.device_name = settings.device_name.trim().to_owned();
        if !is_device_name(&settings.device_name) {
            return Err("Use 1 to 64 letters, digits, dots, dashes or underscores.".to_owned());
        }
        settings.check()?;
        storage::write_json(&self.0.config.data.join("settings.json"), &settings)
            .map_err(|error| format!("The settings could not be saved: {error}"))?;
        let mut state = self.0.state();
        let old = std::mem::replace(&mut state.settings, settings);
        state.released.extend(uri_of(old.save_target));
        if !state.settings.automatic_discovery {
            state.observations.retain(|_, seen| seen.pairing.is_none());
        }
        self.0.touch(&mut state);
        drop(state);
        self.0.configure_engine();
        self.0.release_unused();
        Ok(())
    }

    /// Tell the core whether the user sees the application.
    pub fn set_foreground(&self, foreground: bool) {
        let mut state = self.0.state();
        if state.foreground != foreground {
            state.foreground = foreground;
            state.hidden_since = Instant::now();
            self.0.touch(&mut state);
        }
    }

    /// Whether the process has to stay when the user removes the application from the screen.
    pub fn is_working(&self) -> bool {
        self.0.working.load(Ordering::Relaxed)
    }

    /// Tell the core that the phone has joined or left a network.
    pub fn network_changed(&self) {
        self.0.check_network();
    }

    /// Remove the trust in a device. Its transfers end.
    pub fn remove_device(&self, fingerprint: &str) -> Result<(), String> {
        if self.0.pairing().is_committing(fingerprint) {
            return Err("The pairing with this device is still being saved.".to_owned());
        }
        self.0
            .trust
            .remove(fingerprint)
            .map_err(|error| format!("The trust could not be removed: {error}"))?;
        let checking = self
            .0
            .state()
            .link
            .current
            .as_ref()
            .is_some_and(|check| check.peer_id == fingerprint);
        if checking {
            self.cancel_link_check();
        }
        self.0.stop_link(fingerprint);
        let running: Vec<_> = {
            let mut state = self.0.state();
            state.addresses.remove(fingerprint);
            self.0.save_addresses(&state);
            state.contacts.remove(fingerprint);
            self.0.store("contacts.json", &state.contacts);
            self.0.forget_link(&mut state, fingerprint);
            self.0.forget_requests(&mut state, fingerprint);
            self.0.forget_member(&mut state, fingerprint);
            // Auto-Accept ends with the trust. A new pairing starts without it.
            if let Some(profile) = state.profiles.remove(fingerprint) {
                self.0.save_profiles(&state);
                state.released.extend(profile.save_target.and_then(uri_of));
            }
            self.0.reload_devices(&mut state);
            self.0.touch(&mut state);
            let transfers = state.transfers.iter();
            // Nothing can continue without the trust. Only what has arrived already is kept,
            // until the user has saved it.
            transfers
                .filter(|transfer| {
                    transfer.peer_id == fingerprint
                        && !matches!(transfer.status, Status::Saving | Status::Unsaved)
                })
                .map(|transfer| transfer.id.clone())
                .collect()
        };
        for id in running {
            self.cancel(&id);
        }
        for request in self.snapshot().requests {
            if request.peer_id == fingerprint {
                let _ = self.answer(request.id, false, None, None);
            }
        }
        self.0.release_unused();
        Ok(())
    }

    /// Ask a device that has been found to pair with this one.
    pub fn pair(&self, fingerprint: &str) -> Result<(), String> {
        let (name, address) = {
            let state = self.0.state();
            let connected = state.connection.as_ref().and_then(Connection::unknown_device);
            let connected = connected.filter(|(_, other, _)| other == fingerprint);
            match (state.observations.get(fingerprint), connected) {
                (_, Some((name, _, address))) => (name, address),
                (Some(seen), None) => match seen.address.ip() {
                    IpAddr::V4(address) => (seen.name.clone(), address),
                    IpAddr::V6(_) => return Err("This device cannot be paired.".to_owned()),
                },
                _ => return Err("This device is not available any more.".to_owned()),
            }
        };
        self.0.pairing().start(&name, fingerprint, vec![address])
    }

    /// Ask the device whose QR code the user has scanned to pair with this one. The code
    /// only says where it is and which identity it has to prove.
    pub fn pair_with_invitation(&self, text: &str) -> Result<(), String> {
        let invitation = Invitation::parse(text).map_err(|unreadable| {
            match unreadable {
                Unreadable::Foreign => "This is not a pairing code of ONYX Transfer.",
                Unreadable::Newer => {
                    "This code comes from a newer version. Update ONYX Transfer on this phone."
                }
                Unreadable::Damaged => "This pairing code is damaged.",
            }
            .to_owned()
        })?;
        if invitation.fingerprint == self.0.identity.fingerprint {
            return Err("This is the code of this phone. Scan the one of the other device.".to_owned());
        }
        let own = self.0.state().own_ipv4();
        if own.is_empty() {
            return Err("Connect this phone to the same network as the other device.".to_owned());
        }
        let addresses = invitation.nearest(&own);
        self.0.pairing().start(&invitation.name, &invitation.fingerprint, addresses)
    }

    pub fn answer_pairing(&self, id: &str, action: &str, code: Option<&str>) -> Result<(), String> {
        self.0.pairing().act(id, action, code)
    }

    /// The code that the user has to enter on the other device.
    pub fn pairing_code(&self, id: &str) -> Result<String, String> {
        self.0.pairing().code(id)
    }

    pub fn dismiss_pairing(&self, id: &str) {
        self.0.pairing().dismiss(id);
    }
}

impl Inner {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn pairing(&self) -> &Arc<Pairing> {
        self.pairing.get().expect("set before the core is returned")
    }

    /// Something that the user can see has changed.
    fn touch(&self, state: &mut State) {
        state.revision += 1;
        self.changed.notify_all();
    }

    /// Only the progress of a running transfer has changed.
    fn touch_progress(&self, state: &mut State) {
        state.progress += 1;
        self.changed.notify_all();
    }

    fn statistics(&self) -> MutexGuard<'_, Statistics> {
        self.statistics.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn release_unused(&self) {
        let released = std::mem::take(&mut self.state().released);
        self.release(released);
    }

    fn new_id() -> io::Result<String> {
        Ok(hex(&random_bytes::<16>()?))
    }

    fn configure_engine(&self) {
        let settings = self.state().settings.clone();
        let configuration = Configuration {
            device_name: settings.device_name,
            receive_directory: self.inbox.clone(),
            bandwidth_limit: settings.receive_limit,
            // The call below tells it to the engine.
            opposite_limit: None,
        };
        configuration::replace_with_send_limit(configuration, settings.send_limit);
    }

    fn store(&self, name: &str, value: &impl Serialize) {
        if let Err(error) = storage::write_json(&self.config.data.join(name), value) {
            eprintln!("Could not save {name}: {error}");
        }
    }

    fn save_transfers(&self, state: &State) {
        self.store("transfers.json", &state.transfers);
    }

    fn save_history(&self, state: &mut State) {
        state.history.truncate(HISTORY);
        state.history_revision += 1;
        self.store("history.json", &state.history);
    }

    fn save_profiles(&self, state: &State) {
        self.store("profiles.json", &state.profiles);
    }

    fn save_addresses(&self, state: &State) {
        self.store("addresses.json", &state.addresses);
    }

    /// Remember where a device could be reached. It has to prove its identity every time.
    fn remember_address(&self, state: &mut State, fingerprint: &str, address: SocketAddr) {
        if is_lan(address.ip())
            && state.addresses.get(fingerprint) != Some(&address)
            && state.is_paired(fingerprint)
        {
            state.addresses.insert(fingerprint.to_owned(), address);
            self.save_addresses(state);
        }
    }

    /// The device has just proven its identity.
    fn contact(&self, state: &mut State, fingerprint: &str) {
        if state.contacted(fingerprint) {
            self.store("contacts.json", &state.contacts);
        }
    }

    fn reload_devices(&self, state: &mut State) {
        match self.trust.list() {
            Ok(devices) => state.devices = devices,
            Err(error) => eprintln!("Could not read the paired devices: {error}"),
        }
    }

    /// Put a finished transfer into the history.
    fn archive(&self, state: &mut State, mut transfer: Transfer) {
        transfer.finished_at = Some(now());
        transfer.speed = 0.0;
        transfer.wait = None;
        transfer.phase = None;
        transfer.leave_queue();
        for file in &mut transfer.files {
            file.resume_key = None;
            file.copy = None;
            file.directory = None;
            // The earlier version has only been compared.
            state.released.extend(file.folder.as_mut().and_then(|folder| folder.base.take()));
        }
        if let Some(record) = Record::of(&transfer) {
            self.statistics().add(record);
        }
        state.history.retain(|other| other.id != transfer.id);
        state.history.insert(0, transfer);
        state.forget_old_sources();
        self.save_history(state);
    }

    /// Tell the user about something, unless they are looking at it.
    fn notify_hidden(&self, notice: &Notice) {
        let wanted = {
            let state = self.state();
            state.settings.notifications && !state.foreground
        };
        if wanted {
            self.platform.notify(notice);
        }
    }

    /// All reports of the engine arrive here, on the threads that do the work.
    fn handle(self: &Arc<Self>, event: &Event<'_>) {
        match event {
            Event::ServerStarted { .. } => {
                let mut state = self.state();
                state.receiver = ReceiverState {
                    running: true,
                    error: None,
                };
                self.touch(&mut state);
            }
            Event::DeviceFound {
                name,
                address,
                peer_id,
                receiver_available,
                pairing_available,
            } => {
                if let Ok(address) = address.parse() {
                    self.observe(name, address, peer_id, *receiver_available, *pairing_available);
                }
            }
            Event::SessionStarted {
                session_id,
                direction: onyx_engine::events::Direction::Send,
                ..
            } => self.sending_started(*session_id),
            Event::SessionFinished {
                session_id,
                cancelled,
                paused,
            } => self.session_finished(*session_id, *cancelled, *paused),
            Event::SessionAwaitingReceiver {
                session_id,
                awaiting,
            } => self.batch_awaiting(*session_id, *awaiting),
            Event::FilesSelected { session_id, skipped, .. } => {
                self.files_selected(*session_id, skipped);
            }
            Event::IncomingRequest { .. } => self.offered(event),
            Event::FileRequest { request_id, peer_id, message } => {
                self.message_received(*request_id, peer_id, message);
            }
            Event::LinkRequest { .. } | Event::LinkReport { .. } | Event::LinkServing { .. } => {
                self.link_event(event);
            }
            Event::RequestClosed {
                request_id,
                decision,
            } => {
                if !self.link_request_closed(*request_id) {
                    self.request_closed(*request_id, decision);
                }
            }
            Event::TransferAwaitingReceiver { transfer } => self.file_awaiting(transfer),
            Event::TransferStarted {
                transfer,
                offset,
                files_done,
                reused_bytes,
            } => {
                let resumed = *offset > reused_bytes.unwrap_or_default();
                self.file_started(transfer, *offset, *files_done, resumed);
            }
            Event::TransferSteps { transfer, steps } => self.steps_known(transfer, steps),
            Event::TransferProgress {
                transfer,
                transferred_bytes,
                speed_bps,
                files_done,
                ..
            } => self.file_progress(transfer, *transferred_bytes, *speed_bps, *files_done),
            Event::TransferPhase {
                transfer,
                phase,
                done_bytes,
                total_bytes,
            } => self.phase_changed(transfer, phase, *done_bytes, *total_bytes),
            Event::FolderCompared { transfer, summary } => {
                self.folder_compared(transfer, summary);
            }
            Event::Error { context, .. } => self.not_offered(context),
            Event::TransferCompleted {
                transfer,
                sha256,
                location,
            } => self.file_completed(transfer, *sha256, *location),
            Event::TransferPaused { transfer } => {
                self.file_ended(transfer, "The transfer was paused.", true);
            }
            Event::TransferInterrupted { transfer, message } => {
                self.file_ended(transfer, message, true);
            }
            Event::TransferFailed { transfer, message } => {
                self.file_ended(transfer, message, false);
            }
            Event::TransferCancelled { transfer } => {
                self.file_ended(transfer, "The transfer was cancelled.", false);
            }
            _ => {}
        }
    }

    fn check_network(&self) {
        let addresses = own_addresses();
        let mut state = self.state();
        if state.own_addresses != addresses {
            // What was found belongs to another network.
            state.observations.clear();
            // Devices that were missing there can be here.
            state.retries.clear();
            state.own_addresses = addresses;
            self.touch(&mut state);
        }
    }

    fn observe(
        &self,
        name: &str,
        address: SocketAddr,
        fingerprint: &str,
        receiver: bool,
        pairing: Option<bool>,
    ) {
        if fingerprint == self.identity.fingerprint || !is_lan(address.ip()) {
            return;
        }
        let mut state = self.state();
        let previous = state.observations.get(fingerprint);
        if previous.is_none() && state.observations.len() >= MAX_OBSERVATIONS {
            return;
        }
        // Every announcement comes in an old and in a new form. The old one says less.
        let pairing = pairing.or_else(|| previous.and_then(|seen| seen.pairing));
        let visible = previous.is_none_or(|seen| {
            (seen.name.as_str(), seen.address, seen.receiver, seen.pairing)
                != (name, address, receiver, pairing)
        });
        state.observations.insert(
            fingerprint.to_owned(),
            Observation {
                name: name.to_owned(),
                address,
                receiver,
                pairing,
                at: Instant::now(),
            },
        );
        if visible {
            self.remember_address(&mut state, fingerprint, address);
            self.touch(&mut state);
        }
    }

    /// Continue where the previous run of the application has ended.
    fn recover(self: &Arc<Self>) {
        let store = Store::open().ok();
        let resumable: HashMap<String, u64> = store
            .iter()
            .flat_map(Store::list)
            .map(|metadata| (metadata.key, metadata.offset))
            .collect();
        let mut state = self.state();
        let transfers = std::mem::take(&mut state.transfers);
        let mut exports = Vec::new();
        for mut transfer in transfers {
            match transfer.direction {
                Direction::Send => transfer.recover_sending(&resumable),
                Direction::Receive => transfer.recover_receiving(&resumable),
            }
            if transfer.status == Status::Saving {
                exports.extend(transfer.received_indexes().map(|index| (transfer.id.clone(), index)));
            }
            match transfer.status {
                Status::Completed | Status::Cancelled | Status::Declined => {
                    self.archive(&mut state, transfer);
                }
                Status::Failed if transfer.direction == Direction::Receive => {
                    self.archive(&mut state, transfer);
                }
                _ => state.transfers.push(transfer),
            }
        }
        self.save_transfers(&state);
        self.forget_operations(&mut state);
        self.remove_leftovers(&state, store.as_ref());
        drop(state);
        for export in exports {
            let _ = self.exports.send(export);
        }
    }

    /// Delete private files that no transfer refers to any more.
    fn remove_leftovers(&self, state: &State, store: Option<&Store>) {
        // Without the list of transfers, a received file would look like a leftover.
        if self.config.data.join("transfers.damaged").exists() {
            return;
        }
        let mut used: Vec<PathBuf> = Vec::new();
        for file in state.transfers.iter().flat_map(|transfer| &transfer.files) {
            used.extend(file.directory.clone());
            used.extend(file.copy.as_deref().and_then(Path::parent).map(Path::to_owned));
        }
        for metadata in store.iter().flat_map(|store| store.list()) {
            used.push(plain_path(&metadata.location).map_or(metadata.location, PathBuf::from));
        }
        for directory in [&self.inbox, &self.outbox] {
            for entry in fs::read_dir(directory).into_iter().flatten().flatten() {
                if !used.contains(&entry.path())
                    && let Err(error) = fs::remove_dir_all(entry.path())
                {
                    eprintln!("Could not remove old files: {error}");
                }
            }
        }
    }

    fn snapshot(&self) -> Snapshot {
        // The pairing has its own lock and is never asked while the state is locked.
        let pairing = self.pairing().snapshot();
        let state = self.state();
        Snapshot {
            revision: state.revision,
            history_revision: state.history_revision,
            device: OwnDevice {
                name: state.settings.device_name.clone(),
                fingerprint: self.identity.fingerprint.clone(),
                addresses: state.own_addresses.iter().map(IpAddr::to_string).collect(),
                invitation: state.invitation(&self.identity.fingerprint),
            },
            settings: state.settings.clone(),
            receiver: state.receiver.clone(),
            devices: state.device_views(),
            groups: state.groups.clone(),
            connection: state.connection.clone(),
            pairing,
            selection: state.selection.clone(),
            exclusions: state.exclusions.clone(),
            shared: state.shared.first().map(|first| SharedView {
                count: state.shared.len(),
                name: first.name.clone(),
            }),
            requests: state.requests.clone(),
            file_requests: state
                .file_requests
                .iter()
                .filter(|request| !request.hidden)
                .cloned()
                .collect(),
            link: state.link.clone(),
            presets: state.presets.clone(),
            integrity: state.integrity.clone(),
            transfers: state.transfers.clone(),
            operations: state.operations.clone(),
        }
    }
}

impl State {
    fn own_ipv4(&self) -> Vec<Ipv4Addr> {
        let address = |address: &IpAddr| match address {
            IpAddr::V4(address) => Some(*address),
            IpAddr::V6(_) => None,
        };
        self.own_addresses.iter().filter_map(address).collect()
    }

    /// A code that nobody can use is not shown.
    fn invitation(&self, fingerprint: &str) -> Option<String> {
        let mut addresses = self.own_ipv4();
        addresses.truncate(MAX_ADDRESSES);
        let useful = self.settings.incoming_pairing && !addresses.is_empty();
        useful.then(|| {
            let (fingerprint, name) = (fingerprint.to_owned(), self.settings.device_name.clone());
            Invitation { fingerprint, name, addresses }.encode()
        })
    }

    fn current(&self) -> Revision {
        Revision {
            state: self.revision,
            progress: self.progress,
        }
    }

    /// Whether files are saved in this folder.
    fn saves_to(&self, uri: &str) -> bool {
        let profiles = self.profiles.values().filter_map(|profile| profile.save_target.as_ref());
        let running = self.transfers.iter().filter_map(|transfer| transfer.target.as_ref());
        profiles
            .chain(running)
            .chain([&self.settings.save_target])
            .any(|target| matches!(target, SaveTarget::Folder { uri: other, .. } if other == uri))
    }

    /// Keep the access only to what was sent most recently.
    fn forget_old_sources(&mut self) {
        let mut kept = 0;
        for transfer in &mut self.history {
            kept += transfer.files.iter().filter(|file| file.source.is_some()).count();
            if kept > KEPT_SOURCES {
                let sources = transfer.files.iter_mut().filter_map(|file| file.source.take());
                self.released.extend(sources);
            }
        }
    }

    fn is_paired(&self, fingerprint: &str) -> bool {
        self.devices.iter().any(|device| device.identity.fingerprint == fingerprint)
    }

    /// Whether both devices have confirmed the pairing.
    fn is_confirmed(&self, fingerprint: &str) -> bool {
        self.devices.iter().any(|device| {
            device.identity.fingerprint == fingerprint && !device.pairing_unconfirmed
        })
    }

    fn known_address(&self, fingerprint: &str) -> Option<SocketAddr> {
        let seen = self.observations.get(fingerprint).map(|seen| seen.address);
        seen.or_else(|| self.addresses.get(fingerprint).copied())
    }

    /// Returns whether the time is worth saving.
    fn contacted(&mut self, fingerprint: &str) -> bool {
        self.is_paired(fingerprint)
            && self.contacts.insert(fingerprint.to_owned(), now()).is_none_or(|last| {
                // The time to the minute is enough after a restart.
                last.get(..16) != now().get(..16)
            })
    }

    /// Files are on their way in one of the directions.
    fn is_transferring(&self) -> bool {
        self.transfers.iter().any(|transfer| transfer.status.is_running())
    }

    fn peer_name(&self, fingerprint: &str) -> String {
        self.devices
            .iter()
            .find(|device| device.identity.fingerprint == fingerprint)
            .map_or_else(
                || "Unknown device".to_owned(),
                |device| {
                    let profile = self.profiles.get(fingerprint);
                    let alias = profile.and_then(|profile| profile.alias.clone());
                    alias.unwrap_or_else(|| device.identity.name.clone())
                },
            )
    }

    fn transfer(&mut self, id: &str) -> Option<&mut Transfer> {
        self.transfers.iter_mut().find(|transfer| transfer.id == id)
    }

    /// Whether the application has to keep running after the user has left it.
    fn is_busy(&self) -> bool {
        !self.requests.is_empty()
            || self.is_transferring()
            || self.has_next()
            || self.link.is_active()
            || !self.link.requests.is_empty()
            || self.integrity.is_some()
    }

    fn device_views(&self) -> Vec<DeviceView> {
        let paired = self.devices.iter().map(|device| {
            let fingerprint = &device.identity.fingerprint;
            let seen = self.observations.get(fingerprint);
            let address = seen
                .map(|seen| seen.address)
                .or_else(|| self.addresses.get(fingerprint).copied());
            DeviceView {
                name: self.peer_name(fingerprint),
                device_name: device.identity.name.clone(),
                profile: Some(self.profiles.get(fingerprint).cloned().unwrap_or_default()),
                fingerprint: fingerprint.clone(),
                paired: true,
                online: seen.is_some(),
                receiver_available: seen.is_some_and(|seen| seen.receiver),
                pairing_available: seen.and_then(|seen| seen.pairing),
                pairing_unconfirmed: device.pairing_unconfirmed,
                address: address.map(|address| address.to_string()),
                last_contact: self.contacts.get(fingerprint).cloned(),
            }
        });
        let mut nearby: Vec<_> = self
            .observations
            .iter()
            .filter(|(fingerprint, _)| !self.is_paired(fingerprint))
            .map(|(fingerprint, seen)| DeviceView {
                name: seen.name.clone(),
                device_name: seen.name.clone(),
                profile: None,
                fingerprint: fingerprint.clone(),
                paired: false,
                online: true,
                receiver_available: seen.receiver,
                pairing_available: seen.pairing,
                pairing_unconfirmed: false,
                address: Some(seen.address.to_string()),
                last_contact: None,
            })
            .collect();
        nearby.sort_by(|a, b| (&a.name, &a.fingerprint).cmp(&(&b.name, &b.fingerprint)));
        let mut paired: Vec<_> = paired.collect();
        // Sorting keeps the order of devices that do not differ in this.
        paired.sort_by_key(|device| {
            !device.profile.as_ref().is_some_and(|profile| profile.favorite)
        });
        paired.into_iter().chain(nearby).collect()
    }
}

fn uri_of(target: SaveTarget) -> Option<String> {
    match target {
        SaveTarget::Downloads => None,
        SaveTarget::Folder { uri, .. } => Some(uri),
    }
}

/// Turn the name that the system gives a phone into one that fits into announcements.
fn device_name(name: &str) -> String {
    let words = name.split(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')));
    let words: Vec<_> = words.filter(|word| !word.is_empty()).collect();
    let name: String = words.join("-").chars().take(64).collect();
    if is_device_name(&name) { name } else { "Phone".to_owned() }
}

/// The addresses under which other devices can reach this one.
fn own_addresses() -> Vec<IpAddr> {
    let mut addresses: Vec<_> = if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter(|interface| match &interface.addr {
            // The mobile network has no broadcast.
            if_addrs::IfAddr::V4(address) => {
                address.broadcast.is_some() && !address.ip.is_loopback() && is_lan(address.ip.into())
            }
            if_addrs::IfAddr::V6(_) => false,
        })
        .map(|interface| interface.ip())
        .collect();
    addresses.sort();
    addresses.dedup();
    addresses
}

struct PairingContext(Arc<Inner>);

impl pairing::Context for PairingContext {
    fn device_name(&self) -> String {
        self.0.state().settings.device_name.clone()
    }

    fn changed(&self) {
        self.0.touch(&mut self.0.state());
    }

    fn trust_changed(&self, fingerprint: &str, address: IpAddr) {
        let mut state = self.0.state();
        self.0.reload_devices(&mut state);
        // Every pairing is a new decision. It must not bring back an old permission.
        if state.profiles.get_mut(fingerprint).is_some_and(|profile| {
            let tests = std::mem::take(&mut profile.link_tests);
            std::mem::replace(&mut profile.auto_accept, false) || tests != LinkTests::Ask
        }) {
            self.0.save_profiles(&state);
        }
        let address = SocketAddr::new(address, self.0.config.remote.transfer);
        if !state.observations.contains_key(fingerprint) {
            self.0.remember_address(&mut state, fingerprint, address);
        }
        if let Some(connection) = &mut state.connection {
            connection.paired(fingerprint);
        }
        self.0.touch(&mut state);
    }

    fn requested(&self, name: &str) {
        self.0.notify_hidden(&Notice {
            key: "pairing".to_owned(),
            kind: NoticeKind::Request,
            title: "Pairing request".to_owned(),
            text: format!("{name} wants to pair with this phone."),
            open: "pairing".to_owned(),
            actions: Vec::new(),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_phone_gets_a_name_that_others_accept() {
        for (name, expected) in [
            ("Pixel 8 Pro", "Pixel-8-Pro"),
            ("Galaxy S24 (Zażółć)", "Galaxy-S24-Za-"),
            ("手机", "Phone"),
        ] {
            assert_eq!(device_name(name).trim_end_matches('-'), expected.trim_end_matches('-'));
        }
        assert!(is_device_name(&device_name(&"x y".repeat(60))));
    }
}
