//! The state of the application and everything that the user interface can do with it.
mod connect;
mod incoming;
mod outgoing;
mod service;

use std::collections::HashMap;
use std::fs;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use onyx_engine::configuration::{self, Configuration};
use onyx_engine::events::{Event, plain_path};
use onyx_engine::host::{self, Host};
use onyx_engine::resume_store::Store;
use onyx_engine::tls::{FILES_ALPN, RECEIPT_ALPN};
use serde::Serialize;

use crate::identity::{Identity, hex, is_device_name, random_bytes};
use crate::network::{Ports, is_lan, now};
use crate::pairing::{self, Pairing};
use crate::platform::Platform;
use crate::settings::Settings;
use crate::storage;
use crate::transfer::{Direction, Status, Transfer};
use crate::trust::{TrustStore, TrustedDevice};

pub use connect::Connection;
pub use incoming::Request;
pub use outgoing::{Document, SelectedFile};

const HISTORY: usize = 500;
/// How long a device counts as available after its last sign of life.
const PRESENCE: Duration = Duration::from_secs(16);
const MAX_OBSERVATIONS: usize = 256;

pub struct Config {
    /// A private directory of the application.
    pub data: PathBuf,
    /// Used until the user chooses another name.
    pub device_name: String,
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
    /// How the engine ended the session.
    ended: Option<Status>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct ReceiverState {
    pub running: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

struct State {
    revision: u64,
    history_revision: u64,
    settings: Settings,
    devices: Vec<TrustedDevice>,
    /// The last address of a paired device.
    addresses: HashMap<String, SocketAddr>,
    observations: HashMap<String, Observation>,
    connection: Option<Connection>,
    selection: Vec<SelectedFile>,
    requests: Vec<Request>,
    transfers: Vec<Transfer>,
    history: Vec<Transfer>,
    jobs: HashMap<String, Job>,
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
    pub name: String,
    pub fingerprint: String,
    pub paired: bool,
    /// The device has been seen within the last seconds.
    pub online: bool,
    pub receiver_available: bool,
    pub pairing_available: Option<bool>,
    pub pairing_unconfirmed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
}

#[derive(Serialize)]
pub struct OwnDevice {
    pub name: String,
    pub fingerprint: String,
    pub addresses: Vec<String>,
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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub connection: Option<Connection>,
    pub pairing: pairing::Snapshot,
    pub selection: Vec<SelectedFile>,
    pub requests: Vec<Request>,
    pub transfers: Vec<Transfer>,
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

        let mut settings: Settings =
            storage::read_json(&config.data.join("settings.json")).unwrap_or_default();
        if !is_device_name(&settings.device_name) {
            settings.device_name = device_name(&config.device_name);
        }
        let (exports, saving) = mpsc::channel();
        let inner = Arc::new(Inner {
            state: Mutex::new(State {
                revision: 1,
                history_revision: 1,
                devices: trust.list()?,
                addresses: storage::read_json(&config.data.join("addresses.json"))
                    .unwrap_or_default(),
                observations: HashMap::new(),
                connection: None,
                selection: Vec::new(),
                requests: Vec::new(),
                transfers: storage::read_json(&config.data.join("transfers.json"))
                    .unwrap_or_default(),
                history: storage::read_json(&config.data.join("history.json")).unwrap_or_default(),
                jobs: HashMap::new(),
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
            // Folders are not supported yet. Other devices learn this before they send one.
            protocols: vec![FILES_ALPN, RECEIPT_ALPN],
            open_source: {
                let inner = Arc::clone(&inner);
                Box::new(move |location| inner.open_source(location))
            },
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
    pub fn wait_for_change(&self, revision: u64, timeout: Duration) -> u64 {
        let state = self.0.state();
        self.0
            .changed
            .wait_timeout_while(state, timeout, |state| state.revision == revision)
            .unwrap_or_else(PoisonError::into_inner)
            .0
            .revision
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
        state.history.retain(|transfer| id.is_some_and(|id| transfer.id != id));
        self.0.save_history(&mut state);
        self.0.touch(&mut state);
    }

    pub fn update_settings(&self, mut settings: Settings) -> Result<(), String> {
        settings.device_name = settings.device_name.trim().to_owned();
        if !is_device_name(&settings.device_name) {
            return Err("Use 1 to 64 letters, digits, dots, dashes or underscores.".to_owned());
        }
        storage::write_json(&self.0.config.data.join("settings.json"), &settings)
            .map_err(|error| format!("The settings could not be saved: {error}"))?;
        let mut state = self.0.state();
        state.settings = settings;
        if !state.settings.automatic_discovery {
            state.observations.retain(|_, seen| seen.pairing.is_none());
        }
        self.0.touch(&mut state);
        drop(state);
        self.0.configure_engine();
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
        let running: Vec<_> = {
            let mut state = self.0.state();
            state.addresses.remove(fingerprint);
            self.0.save_addresses(&state);
            self.0.reload_devices(&mut state);
            self.0.touch(&mut state);
            let transfers = state.transfers.iter();
            transfers
                .filter(|transfer| transfer.peer_id == fingerprint && transfer.status.is_running())
                .map(|transfer| transfer.id.clone())
                .collect()
        };
        for id in running {
            self.cancel(&id);
        }
        for request in self.snapshot().requests {
            if request.peer_id == fingerprint {
                self.answer(request.id, false);
            }
        }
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
        self.0.pairing().start(&name, fingerprint, address)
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

    fn new_id() -> io::Result<String> {
        Ok(hex(&random_bytes::<16>()?))
    }

    fn configure_engine(&self) {
        configuration::replace(Configuration {
            device_name: self.state().settings.device_name.clone(),
            receive_directory: self.inbox.clone(),
            bandwidth_limit: None,
        });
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
        for file in &mut transfer.files {
            file.resume_key = None;
            file.source = None;
            file.copy = None;
            file.directory = None;
        }
        state.history.retain(|other| other.id != transfer.id);
        state.history.insert(0, transfer);
        self.save_history(state);
    }

    /// Tell the user about something, unless they are looking at it.
    fn notify_hidden(&self, title: &str, text: &str) {
        let wanted = {
            let state = self.state();
            state.settings.notifications && !state.foreground
        };
        if wanted {
            self.platform.notify(title, text);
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
            Event::IncomingRequest { .. } => self.offered(event),
            Event::RequestClosed {
                request_id,
                decision,
            } => self.request_closed(*request_id, decision),
            Event::TransferAwaitingReceiver { transfer } => self.file_awaiting(transfer),
            Event::TransferStarted {
                transfer, offset, ..
            } => self.file_started(transfer, *offset),
            Event::TransferProgress {
                transfer,
                transferred_bytes,
                speed_bps,
                ..
            } => self.file_progress(transfer, *transferred_bytes, *speed_bps),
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
            },
            settings: state.settings.clone(),
            receiver: state.receiver.clone(),
            devices: state.device_views(),
            connection: state.connection.clone(),
            pairing,
            selection: state.selection.clone(),
            requests: state.requests.clone(),
            transfers: state.transfers.clone(),
        }
    }
}

impl State {
    fn is_paired(&self, fingerprint: &str) -> bool {
        self.devices.iter().any(|device| device.identity.fingerprint == fingerprint)
    }

    fn peer_name(&self, fingerprint: &str) -> String {
        self.devices
            .iter()
            .find(|device| device.identity.fingerprint == fingerprint)
            .map_or_else(|| "Unknown device".to_owned(), |device| device.identity.name.clone())
    }

    fn transfer(&mut self, id: &str) -> Option<&mut Transfer> {
        self.transfers.iter_mut().find(|transfer| transfer.id == id)
    }

    /// Whether the application has to keep running after the user has left it.
    fn is_busy(&self) -> bool {
        !self.requests.is_empty()
            || self.transfers.iter().any(|transfer| transfer.status.is_running())
    }

    fn device_views(&self) -> Vec<DeviceView> {
        let paired = self.devices.iter().map(|device| {
            let fingerprint = &device.identity.fingerprint;
            let seen = self.observations.get(fingerprint);
            let address = seen
                .map(|seen| seen.address)
                .or_else(|| self.addresses.get(fingerprint).copied());
            DeviceView {
                name: device.identity.name.clone(),
                fingerprint: fingerprint.clone(),
                paired: true,
                online: seen.is_some(),
                receiver_available: seen.is_some_and(|seen| seen.receiver),
                pairing_available: seen.and_then(|seen| seen.pairing),
                pairing_unconfirmed: device.pairing_unconfirmed,
                address: address.map(|address| address.to_string()),
            }
        });
        let mut nearby: Vec<_> = self
            .observations
            .iter()
            .filter(|(fingerprint, _)| !self.is_paired(fingerprint))
            .map(|(fingerprint, seen)| DeviceView {
                name: seen.name.clone(),
                fingerprint: fingerprint.clone(),
                paired: false,
                online: true,
                receiver_available: seen.receiver,
                pairing_available: seen.pairing,
                pairing_unconfirmed: false,
                address: Some(seen.address.to_string()),
            })
            .collect();
        nearby.sort_by(|a, b| (&a.name, &a.fingerprint).cmp(&(&b.name, &b.fingerprint)));
        paired.chain(nearby).collect()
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
        self.0.notify_hidden("Pairing request", &format!("{name} wants to pair with this phone."));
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
