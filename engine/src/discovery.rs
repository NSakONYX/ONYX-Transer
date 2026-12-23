use std::env;
use std::io;
use std::net::{SocketAddr, UdpSocket};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const DISCOVERY_PORT: u16 = 7879;
const DISCOVERY_TIMEOUT: Duration = Duration::from_secs(2);

const DISCOVERY_REQUEST: &[u8] = b"ONX3_DISCOVER";
const RESPONSE_PREFIX: &str = "ONX3_DEVICE";

#[derive(Debug)]
pub struct DiscoveredDevice {
    pub name: String,
    pub address: SocketAddr,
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

    let response = format!(
        "{}|{}|{}",
        RESPONSE_PREFIX,
        device_name,
        tcp_port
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

    if parts.len() != 3 || parts[0] != RESPONSE_PREFIX {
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

    address.set_port(port);

    Some(DiscoveredDevice {
        name: name.to_string(),
        address,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_discovery_response() {
        let address: SocketAddr =
            "192.168.1.15:7879".parse().unwrap();

        let device = parse_response(
            b"ONX3_DEVICE|Legion-5|7878",
            address,
        )
        .unwrap();

        assert_eq!(device.name, "Legion-5");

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

        assert!(
            parse_response(
                b"ONX3_DEVICE|Test|99999",
                address,
            )
            .is_none()
        );
    }
}