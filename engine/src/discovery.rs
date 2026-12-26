mod multicast;

use std::collections::HashMap;
use std::io;
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use if_addrs::{IfAddr, get_if_addrs};

use crate::configuration;
use crate::events::{Event, emit};
use crate::host;

pub const DISCOVERY_PORT: u16 = 7879;
const DISCOVERY_TIMEOUT: Duration = Duration::from_secs(2);
/// How long the responder outlives the receiver that it answers for.
const RESPONDER_POLL: Duration = Duration::from_millis(500);
const MAX_DEVICES: usize = 256;
const MAX_PACKETS_PER_POLL: usize = 64;

/// Asks the responder of a single device whether its receiver is available.
pub const DISCOVERY_REQUEST: &[u8] = b"ONX4_DISCOVER";
const RESPONSE_PREFIX: &str = "ONX4_DEVICE";
const ANNOUNCEMENT_PREFIX: &str = "ONX5_DEVICE";
const PAIRING_ANNOUNCEMENT_PREFIX: &str = "ONX6_DEVICE";

#[derive(Debug)]
pub struct DiscoveredDevice {
    pub name: String,
    pub address: SocketAddr,
    pub peer_id: String,
    pub receiver_available: bool,
    pub pairing_available: Option<bool>,
}

impl DiscoveredDevice {
    pub fn emit(&self) {
        emit(Event::DeviceFound {
            name: &self.name,
            address: &self.address.to_string(),
            peer_id: &self.peer_id,
            receiver_available: self.receiver_available,
            pairing_available: self.pairing_available,
        });
    }
}

pub(crate) fn get_device_name() -> String {
    let name: String = configuration::current()
        .device_name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        .take(64)
        .collect();

    if name.is_empty() {
        String::from("ONYX-Device")
    } else {
        name
    }
}

pub fn start_discovery_responder(
    tcp_port: u16,
    discovery_port: u16,
    accepting: Arc<AtomicBool>,
) -> io::Result<JoinHandle<()>> {
    let socket = UdpSocket::bind(("0.0.0.0", discovery_port))?;
    socket.set_read_timeout(Some(RESPONDER_POLL))?;

    let peer_id = local_identity()?;

    thread::Builder::new()
        .name(String::from("onyx-discovery"))
        .spawn(move || {
            let mut buffer = [0u8; 1024];

            while accepting.load(Ordering::Relaxed) {
                match socket.recv_from(&mut buffer) {
                    Ok((bytes_read, address)) => {
                        if &buffer[..bytes_read] != DISCOVERY_REQUEST
                            || !accepting.load(Ordering::Relaxed)
                        {
                            continue;
                        }
                        // The device name can change while the receiver runs.
                        let response = format!(
                            "{RESPONSE_PREFIX}|{}|{tcp_port}|{peer_id}",
                            get_device_name(),
                        );
                        if let Err(error) = socket.send_to(response.as_bytes(), address) {
                            eprintln!("Discovery response error: {}", error);
                        }
                    }

                    Err(error) => {
                        if matches!(
                            error.kind(),
                            io::ErrorKind::Interrupted
                                | io::ErrorKind::WouldBlock
                                | io::ErrorKind::TimedOut
                        ) {
                            continue;
                        }

                        eprintln!("Discovery error: {}", error);
                        break;
                    }
                }
            }
        })
}

pub(crate) fn valid_peer_id(peer_id: &str) -> bool {
    peer_id.len() == 64
        && peer_id
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
}

pub(crate) fn local_identity() -> io::Result<String> {
    host::fingerprint()
        .ok()
        .filter(|id| valid_peer_id(id))
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Invalid device identity"))
}

pub(crate) fn ipv4_interfaces() -> io::Result<Vec<(Option<u32>, if_addrs::Ifv4Addr)>> {
    Ok(get_if_addrs()?
        .into_iter()
        .filter(|interface| interface.is_oper_up())
        .filter_map(|interface| match interface.addr {
            // Announcements must not reach the mobile network, which has no broadcast.
            IfAddr::V4(address) if cfg!(target_os = "android") && address.broadcast.is_none() => {
                None
            }
            IfAddr::V4(address) => Some((interface.index, address)),
            IfAddr::V6(_) => None,
        })
        .collect())
}

/// What this device tells others about itself.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Presence {
    pub tcp_port: u16,
    pub receiver_available: bool,
    pub pairing_available: bool,
}

/// Announce this device and report others as long as `running` allows it.
pub fn advertise(presence: &Presence, running: &dyn Fn() -> bool) -> io::Result<()> {
    let peer_id = local_identity()?;
    let name = get_device_name();
    let port = presence.tcp_port;
    let receiver = u8::from(presence.receiver_available);
    let fields = format!("{name}|{port}|{peer_id}|{receiver}");
    let legacy = format!("{ANNOUNCEMENT_PREFIX}|{fields}");
    let pairing = u8::from(presence.pairing_available);
    let current = format!("{PAIRING_ANNOUNCEMENT_PREFIX}|{fields}|{pairing}");
    multicast::advertise(&[&legacy, &current], &peer_id, running)
}

pub fn discover_devices() -> io::Result<Vec<DiscoveredDevice>> {
    let socket = UdpSocket::bind("0.0.0.0:0")?;
    socket.set_broadcast(true)?;
    socket.set_nonblocking(true)?;
    socket.send_to(DISCOVERY_REQUEST, (Ipv4Addr::LOCALHOST, DISCOVERY_PORT))?;
    let _ = socket.send_to(DISCOVERY_REQUEST, (Ipv4Addr::BROADCAST, DISCOVERY_PORT));
    if let Ok(interfaces) = ipv4_interfaces() {
        for (_, interface) in interfaces {
            if let Some(broadcast) = interface.broadcast {
                let _ = socket.send_to(DISCOVERY_REQUEST, (broadcast, DISCOVERY_PORT));
            }
        }
    }

    // Keep the legacy probe usable if joining the multicast group fails.
    let multicast = multicast::LanSocket::open().ok();
    if let Some(lan) = &multicast {
        lan.send(multicast::QUERY);
    }

    let own_id = local_identity().ok();
    let deadline = Instant::now() + DISCOVERY_TIMEOUT;
    let mut devices: HashMap<_, DiscoveredDevice> = HashMap::new();
    let mut buffer = [0; 65535];
    while Instant::now() < deadline {
        for (incoming, modern) in [
            (Some(&socket), false),
            (multicast.as_ref().map(|lan| &lan.socket), true),
        ] {
            let Some(incoming) = incoming else { continue };
            for _ in 0..MAX_PACKETS_PER_POLL {
                let Ok((size, source)) = incoming.recv_from(&mut buffer) else {
                    break;
                };
                let Some(device) = parse_response(&buffer[..size], source, modern) else {
                    continue;
                };
                // The legacy manual probe also supports a receiver on this
                // profile, which can be used to recover loopback transfers.
                if modern && own_id.as_ref() == Some(&device.peer_id) {
                    continue;
                }

                let key = (device.peer_id.clone(), device.address);
                use std::collections::hash_map::Entry;
                let has_room = devices.len() < MAX_DEVICES;
                match devices.entry(key) {
                    Entry::Occupied(mut entry) if modern
                        && (device.pairing_available.is_some() || entry.get().pairing_available.is_none()) => {
                        entry.insert(device);
                    }
                    Entry::Vacant(entry) if has_room => {
                        entry.insert(device);
                    }
                    _ => {}
                }
            }
        }
        thread::sleep(multicast::POLL_INTERVAL);
    }

    let mut devices: Vec<_> = devices.into_values().collect();
    // Emit loopback observations last so local profiles prefer the local route.
    devices.sort_by_key(|device| (device.address.ip().is_loopback(), device.address));
    Ok(devices)
}

/// Read the answer to a `DISCOVERY_REQUEST`. Anyone can claim an identity this way.
pub fn read_answer(data: &[u8], source: SocketAddr) -> Option<DiscoveredDevice> {
    parse_response(data, source, false)
}

fn parse_response(data: &[u8], mut address: SocketAddr, modern: bool) -> Option<DiscoveredDevice> {
    let SocketAddr::V4(source) = address else {
        return None;
    };
    if source.ip().is_unspecified() || source.ip().is_multicast() || source.ip().is_broadcast() {
        return None;
    }

    let response = std::str::from_utf8(data).ok()?;

    let mut parts = response.split('|');
    let extended = match (modern, parts.next()?) {
        (true, PAIRING_ANNOUNCEMENT_PREFIX) => true,
        (true, ANNOUNCEMENT_PREFIX) | (false, RESPONSE_PREFIX) => false,
        _ => return None,
    };

    let name = parts.next()?;

    if name.is_empty()
        || name.len() > 64
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    {
        return None;
    }

    let port = parts.next()?.parse::<u16>().ok()?;

    if port == 0 {
        return None;
    }

    let peer_id = parts.next()?;
    let receiver_available = if modern {
        match parts.next()? {
            "0" => false,
            "1" => true,
            _ => return None,
        }
    } else {
        true
    };
    let pairing_available = if extended {
        match parts.next()? {
            "0" => Some(false),
            "1" => Some(true),
            _ => return None,
        }
    } else {
        None
    };
    if parts.next().is_some() || !valid_peer_id(peer_id) {
        return None;
    }

    address.set_port(port);

    Some(DiscoveredDevice {
        name: name.to_string(),
        address,
        peer_id: peer_id.to_string(),
        receiver_available,
        pairing_available,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_discovery_response() {
        let address: SocketAddr = "192.168.1.15:7879".parse().unwrap();

        let fingerprint = "a".repeat(64);

        let response = format!("ONX4_DEVICE|Legion-5|7878|{}", fingerprint);

        let device = parse_response(response.as_bytes(), address, false).unwrap();

        assert_eq!(device.name, "Legion-5");
        assert_eq!(device.peer_id, fingerprint);
        assert!(device.receiver_available);

        assert_eq!(device.address.to_string(), "192.168.1.15:7878");
    }

    #[test]
    fn invalid_discovery_response() {
        let address: SocketAddr = "127.0.0.1:7879".parse().unwrap();

        assert!(parse_response(b"INVALID|Test|7878", address, false,).is_none());
    }

    #[test]
    fn invalid_discovery_port() {
        let address: SocketAddr = "127.0.0.1:7879".parse().unwrap();

        let response = format!("ONX4_DEVICE|Test|99999|{}", "a".repeat(64));

        assert!(parse_response(response.as_bytes(), address, false,).is_none());
    }

    #[test]
    fn invalid_peer_fingerprint() {
        let address: SocketAddr = "127.0.0.1:7879".parse().unwrap();

        assert!(parse_response(b"ONX4_DEVICE|Test|7878|invalid", address, false,).is_none());
    }

    #[test]
    fn multicast_presence_tracks_receiver_availability() {
        let address = "192.168.1.15:7880".parse().unwrap();
        let id = "a".repeat(64);
        for (flag, expected) in [("0", false), ("1", true)] {
            let announcement = format!("ONX5_DEVICE|Test|7878|{id}|{flag}");
            let device = parse_response(announcement.as_bytes(), address, true).unwrap();
            assert_eq!(device.receiver_available, expected);
            assert_eq!(device.address.to_string(), "192.168.1.15:7878");
        }
        for flag in ["2", "true", "1|extra"] {
            let announcement = format!("ONX5_DEVICE|Test|7878|{id}|{flag}");
            assert!(parse_response(announcement.as_bytes(), address, true).is_none());
        }
    }

    #[test]
    fn pairing_capability_is_independent_of_the_receiver() {
        let address = "192.168.1.15:7880".parse().unwrap();
        let id = "a".repeat(64);
        for (flag, expected) in [("0", false), ("1", true)] {
            let announcement = format!("ONX6_DEVICE|Test|7878|{id}|0|{flag}");
            let device = parse_response(announcement.as_bytes(), address, true).unwrap();
            assert!(!device.receiver_available);
            assert_eq!(device.pairing_available, Some(expected));
        }
        let legacy = format!("ONX5_DEVICE|Test|7878|{id}|0");
        assert_eq!(parse_response(legacy.as_bytes(), address, true).unwrap().pairing_available, None);
        let invalid = format!("ONX6_DEVICE|Test|7878|{id}|0|2");
        assert!(parse_response(invalid.as_bytes(), address, true).is_none());
    }
}
