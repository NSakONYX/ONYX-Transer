use std::env;
use std::io;
use std::net::{SocketAddr, UdpSocket};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const DISCOVERY_PORT: u16 = 7879;
const DISCOVERY_TIMEOUT: Duration = Duration::from_secs(2);

const DISCOVERY_REQUEST: &[u8] = b"ONX4_DISCOVER";
const RESPONSE_PREFIX: &str = "ONX4_DEVICE";

#[derive(Debug)]
pub struct DiscoveredDevice {
    pub name: String,
    pub address: SocketAddr,
    pub peer_id: String,
}

fn get_device_name() -> String {
    let name = env::var("ONYX_DEVICE_NAME")
        .or_else(|_| env::var("COMPUTERNAME"))
        .or_else(|_| env::var("HOSTNAME"))
        .unwrap_or_else(|_| String::from("ONYX-Device"));

    let name: String = name
        .chars()
        .filter(|c| {
            c.is_ascii_alphanumeric()
                || matches!(c, '-' | '_' | '.')
        })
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
) -> io::Result<JoinHandle<()>> {
    let socket = UdpSocket::bind(
        ("0.0.0.0", DISCOVERY_PORT),
    )?;

    let device_name = get_device_name();

    let peer_id = env::var("ONYX_IDENTITY_ID")
    .map_err(|error| {
        io::Error::other(error.to_string())
    })?;

    if peer_id.len() != 64
        || !peer_id.bytes().all(|byte| {
            byte.is_ascii_hexdigit()
                && !byte.is_ascii_uppercase()
        })
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Invalid device identity",
        ));
    }

    let response = format!(
        "{}|{}|{}|{}",
        RESPONSE_PREFIX,
        device_name,
        tcp_port,
        peer_id,
    );

    thread::Builder::new()
        .name(String::from("onyx-discovery"))
        .spawn(move || {
            let mut buffer = [0u8; 1024];

            loop {
                match socket.recv_from(&mut buffer) {
                    Ok((bytes_read, address)) => {
                        if &buffer[..bytes_read] == DISCOVERY_REQUEST {
                            if let Err(error) = socket.send_to(
                                response.as_bytes(),
                                address,
                            ) {
                                eprintln!(
                                    "Discovery response error: {}",
                                    error
                                );
                            }
                        }
                    }

                    Err(error) => {
                        if error.kind() == io::ErrorKind::Interrupted {
                            continue;
                        }

                        eprintln!("Discovery error: {}", error);
                        break;
                    }
                }
            }
        })
}

pub fn discover_devices() -> io::Result<Vec<DiscoveredDevice>> {
    let socket = UdpSocket::bind("0.0.0.0:0")?;

    socket.set_broadcast(true)?;

    socket.send_to(
        DISCOVERY_REQUEST,
        ("127.0.0.1", DISCOVERY_PORT),
    )?;

    if let Err(error) = socket.send_to(
        DISCOVERY_REQUEST,
        ("255.255.255.255", DISCOVERY_PORT),
    ) {
        eprintln!("Broadcast error: {}", error);
    }

    let start_time = Instant::now();

    let mut buffer = [0u8; 1024];

    let mut devices: Vec<DiscoveredDevice> = Vec::new();

    loop {
        let remaining = DISCOVERY_TIMEOUT
            .saturating_sub(start_time.elapsed());

        if remaining.is_zero() {
            break;
        }

        socket.set_read_timeout(Some(remaining))?;

        match socket.recv_from(&mut buffer) {
            Ok((bytes_read, address)) => {
                if let Some(device) = parse_response(
                    &buffer[..bytes_read],
                    address,
                ) {
                    let already_exists = devices
                        .iter()
                        .any(|existing| {
                            existing.address == device.address
                        });

                    if !already_exists {
                        devices.push(device);
                    }
                }
            }

            Err(error) => {
                match error.kind() {
                    io::ErrorKind::WouldBlock
                    | io::ErrorKind::TimedOut => break,

                    io::ErrorKind::Interrupted => continue,

                    _ => return Err(error),
                }
            }
        }
    }

    Ok(devices)
}

fn parse_response(
    data: &[u8],
    mut address: SocketAddr,
) -> Option<DiscoveredDevice> {
    let response = std::str::from_utf8(data).ok()?;

    let parts: Vec<&str> = response.split('|').collect();

    if parts.len() != 4 || parts[0] != RESPONSE_PREFIX {
        return None;
    }

    let name = parts[1];

    if name.is_empty()
        || name.len() > 64
        || !name.chars().all(|c| {
            c.is_ascii_alphanumeric()
                || matches!(c, '-' | '_' | '.')
        })
    {
        return None;
    }

    let port = parts[2].parse::<u16>().ok()?;

    if port == 0 {
        return None;
    }

    let peer_id = parts[3];

    if peer_id.len() != 64
        || !peer_id.bytes().all(|byte| {
            byte.is_ascii_hexdigit()
                && !byte.is_ascii_uppercase()
        })
    {
        return None;
    }

    address.set_port(port);

    Some(DiscoveredDevice {
        name: name.to_string(),
        address,
        peer_id: peer_id.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_discovery_response() {
        let address: SocketAddr =
            "192.168.1.15:7879".parse().unwrap();

        let fingerprint = "a".repeat(64);

        let response = format!(
            "ONX4_DEVICE|Legion-5|7878|{}",
            fingerprint
        );

        let device = parse_response(
            response.as_bytes(),
            address,
        )
        .unwrap();

        assert_eq!(device.name, "Legion-5");
        assert_eq!(device.peer_id, fingerprint);

        assert_eq!(
            device.address.to_string(),
            "192.168.1.15:7878"
        );
    }

    #[test]
    fn invalid_discovery_response() {
        let address: SocketAddr =
            "127.0.0.1:7879".parse().unwrap();

        assert!(
            parse_response(
                b"INVALID|Test|7878",
                address,
            )
            .is_none()
        );
    }

    #[test]
    fn invalid_discovery_port() {
        let address: SocketAddr =
            "127.0.0.1:7879".parse().unwrap();

        let response = format!(
            "ONX4_DEVICE|Test|99999|{}",
            "a".repeat(64)
        );

        assert!(
            parse_response(
                response.as_bytes(),
                address,
            )
            .is_none()
        );
    }

    #[test]
    fn invalid_peer_fingerprint() {
        let address: SocketAddr =
            "127.0.0.1:7879".parse().unwrap();

        assert!(
            parse_response(
                b"ONX4_DEVICE|Test|7878|invalid",
                address,
            )
            .is_none()
        );
    }
}