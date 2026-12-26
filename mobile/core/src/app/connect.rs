//! Finding devices without announcements, which many networks do not forward.
use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::sync::{Arc, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use onyx_engine::discovery::{DISCOVERY_REQUEST, DiscoveredDevice, read_answer};
use serde::Serialize;

use super::{Core, Inner, PRESENCE};
use crate::network::parse_address;
use crate::pairing::{Unidentified, identify};

const PROBE_INTERVAL: Duration = Duration::from_secs(6);
const PROBE_TIME: Duration = Duration::from_millis(1500);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionStatus {
    Connecting,
    Paired,
    /// The device has proven its identity and can be paired.
    Unknown,
    /// The device answers, but does not accept pairing requests.
    PairingUnavailable,
    /// The address belongs to this phone.
    Own,
    Busy,
    Unavailable,
}

/// The result of a connection by address.
#[derive(Clone, Debug, Serialize)]
pub struct Connection {
    pub address: String,
    pub status: ConnectionStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fingerprint: Option<String>,
    #[serde(skip)]
    target: Option<Ipv4Addr>,
}

impl Connection {
    /// The name, the fingerprint and the address of a device that can be paired.
    pub(super) fn unknown_device(&self) -> Option<(String, String, Ipv4Addr)> {
        if self.status != ConnectionStatus::Unknown {
            return None;
        }
        Some((self.name.clone()?, self.fingerprint.clone()?, self.target?))
    }

    pub(super) fn paired(&mut self, fingerprint: &str) {
        if self.fingerprint.as_deref() == Some(fingerprint) {
            self.status = ConnectionStatus::Paired;
        }
    }
}

impl Core {
    /// Look for a device at an address that the user has entered.
    pub fn connect(&self, text: &str) -> Result<(), String> {
        let address = parse_address(text, self.0.config.remote.transfer)?;
        let connection = Connection {
            address: address.to_string(),
            status: ConnectionStatus::Connecting,
            name: None,
            fingerprint: None,
            target: Some(*address.ip()),
        };
        {
            let mut state = self.0.state();
            if is_connecting(state.connection.as_ref()) {
                return Err("Another connection is still being established.".to_owned());
            }
            state.connection = Some(connection.clone());
            self.0.touch(&mut state);
        }
        let inner = Arc::clone(&self.0);
        let started = thread::Builder::new()
            .name("onyx-connect".to_owned())
            .spawn(move || inner.find_at(address, connection));
        started.map(drop).map_err(|error| {
            self.close_connection();
            error.to_string()
        })
    }

    /// Cancel the search, or forget its result.
    pub fn close_connection(&self) {
        let mut state = self.0.state();
        state.connection = None;
        self.0.touch(&mut state);
    }
}

fn is_connecting(connection: Option<&Connection>) -> bool {
    connection.is_some_and(|connection| connection.status == ConnectionStatus::Connecting)
}

impl Inner {
    fn find_at(&self, address: SocketAddrV4, mut connection: Connection) {
        let cancelled = || !is_connecting(self.state().connection.as_ref());
        let target = SocketAddr::from((*address.ip(), self.config.remote.pairing));
        let found = match identify(target, &cancelled) {
            Ok(identity) => Some((identity.name, identity.fingerprint, true)),
            Err(Unidentified::Busy) => {
                connection.status = ConnectionStatus::Busy;
                None
            }
            // The device does not have to accept pairing requests to be used.
            Err(_) => {
                connection.status = ConnectionStatus::Unavailable;
                let responder = SocketAddr::from((*address.ip(), self.config.remote.responder));
                probe(&[responder], PROBE_TIME)
                    .into_iter()
                    .find(|device| device.address.ip() == IpAddr::V4(*address.ip()))
                    .map(|device| (device.name, device.peer_id, false))
            }
        };
        let mut state = self.state();
        if !is_connecting(state.connection.as_ref()) {
            return;
        }
        if let Some((name, fingerprint, proven)) = found {
            connection.status = if fingerprint == self.identity.fingerprint {
                ConnectionStatus::Own
            } else if state.is_paired(&fingerprint) {
                ConnectionStatus::Paired
            } else if proven {
                ConnectionStatus::Unknown
            } else {
                ConnectionStatus::PairingUnavailable
            };
            if connection.status == ConnectionStatus::Paired {
                self.remember_address(&mut state, &fingerprint, address.into());
            }
            connection.name = Some(name);
            connection.fingerprint = Some(fingerprint);
        }
        state.connection = Some(connection);
        self.touch(&mut state);
    }
}

/// Ask the responders at these addresses whether they are available.
fn probe(targets: &[SocketAddr], time: Duration) -> Vec<DiscoveredDevice> {
    let Ok(socket) = UdpSocket::bind("0.0.0.0:0") else {
        return Vec::new();
    };
    let deadline = Instant::now() + time;
    for target in targets {
        let _ = socket.send_to(DISCOVERY_REQUEST, target);
    }
    let mut devices = Vec::new();
    let mut buffer = [0; 1024];
    while devices.len() < targets.len() {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() || socket.set_read_timeout(Some(left)).is_err() {
            break;
        }
        // Windows reports an unreachable port here, which says nothing about the others.
        if let Ok((size, source)) = socket.recv_from(&mut buffer)
            && targets.contains(&source)
            && let Some(device) = read_answer(&buffer[..size], source)
        {
            devices.push(device);
        }
    }
    devices
}

/// Look for paired devices at their last addresses as long as the user sees the application.
pub(super) fn watch_known_devices(inner: Arc<Inner>) {
    loop {
        let targets: Vec<_> = {
            let state = inner.state();
            // Nothing has to be found while nobody looks.
            let state = inner
                .changed
                .wait_while(state, |state| {
                    !state.foreground || state.own_addresses.is_empty()
                })
                .unwrap_or_else(PoisonError::into_inner);
            let missing = state.addresses.iter().filter(|(fingerprint, _)| {
                state.observations.get(*fingerprint).is_none_or(|seen| {
                    seen.pairing.is_none() || seen.at.elapsed() > PRESENCE / 2
                })
            });
            missing
                .map(|(_, address)| SocketAddr::new(address.ip(), inner.config.remote.responder))
                .collect()
        };
        if !targets.is_empty() {
            for device in probe(&targets, PROBE_TIME) {
                // Only a device that is expected here is worth showing.
                if inner.state().is_paired(&device.peer_id) {
                    inner.observe(&device.name, device.address, &device.peer_id, true, None);
                }
            }
        }
        thread::sleep(PROBE_INTERVAL);
    }
}
