//! Addresses in the local network.
use std::net::{IpAddr, Ipv4Addr, SocketAddrV4};

use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

pub const TRANSFER_PORT: u16 = 7878;
pub const RESPONDER_PORT: u16 = 7879;
pub const PAIRING_PORT: u16 = 7881;

/// The ports of a device. All devices use the same ones outside of tests.
#[derive(Clone, Copy, Debug)]
pub struct Ports {
    pub transfer: u16,
    /// Answers the status requests of UDP.
    pub responder: u16,
    pub pairing: u16,
}

impl Default for Ports {
    fn default() -> Self {
        Self {
            transfer: TRANSFER_PORT,
            responder: RESPONDER_PORT,
            pairing: PAIRING_PORT,
        }
    }
}

pub fn is_lan(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(ip) => ip.is_private() || ip.is_link_local() || ip.is_loopback(),
        IpAddr::V6(_) => false,
    }
}

/// Read an address from the user. The port can be left out.
pub fn parse_address(text: &str, default_port: u16) -> Result<SocketAddrV4, &'static str> {
    let (host, port) = match text.trim().split_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (text, None),
    };
    let ip: Ipv4Addr = host
        .trim()
        .parse()
        .map_err(|_| "Enter a local IPv4 address, for example 192.168.1.20.")?;
    if !is_lan(ip.into()) {
        return Err("Only addresses in a local network are allowed.");
    }
    let port = match port {
        None => default_port,
        Some(port) => port
            .parse()
            .ok()
            .filter(|port| *port != 0)
            .ok_or("Enter a port between 1 and 65535, or only the address.")?,
    };
    Ok(SocketAddrV4::new(ip, port))
}

pub fn timestamp(time: OffsetDateTime) -> String {
    time.format(&Rfc3339).unwrap_or_default()
}

pub fn now() -> String {
    timestamp(OffsetDateTime::now_utc())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_local_addresses_are_accepted() {
        for (text, expected) in [
            (" 192.168.1.20 ", "192.168.1.20:7878"),
            ("10.0.2.2:9000", "10.0.2.2:9000"),
            ("172.16.0.1", "172.16.0.1:7878"),
            ("169.254.3.4", "169.254.3.4:7878"),
        ] {
            assert_eq!(parse_address(text, 7878).unwrap().to_string(), expected);
        }
        for text in ["", "8.8.8.8", "172.32.0.1", "phone.local", "192.168.1.2:0", "10.0.0.1:x", "::1"] {
            assert!(parse_address(text, 7878).is_err(), "{text}");
        }
    }
}
