//! What the QR code of a device contains, so that another one can start pairing with it.
//!
//! The code only replaces the search for the device. It holds nothing that is secret or
//! that proves anything: the same values are announced in the local network. Whoever reads
//! it can ask for pairing, which both users still confirm with the one-time code. The
//! fingerprint is what matters, because the pairing fails for any other device.
use std::io;
use std::net::{Ipv4Addr, UdpSocket};

use crate::discovery::{get_device_name, ipv4_interfaces, local_identity, valid_peer_id};
use crate::events::{Event, emit};

const PREFIX: &str = "ONYX-PAIR";
const VERSION: &str = "1";
/// A computer can have more networks, but most of them are virtual.
pub const MAX_ADDRESSES: usize = 4;
const MAX_LENGTH: usize = 256;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Invitation {
    pub fingerprint: String,
    pub name: String,
    pub addresses: Vec<Ipv4Addr>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unreadable {
    /// The text has nothing to do with ONYX Transfer.
    Foreign,
    /// A version that does not exist yet.
    Newer,
    Damaged,
}

impl Invitation {
    pub fn encode(&self) -> String {
        let addresses: Vec<_> = self.addresses.iter().map(Ipv4Addr::to_string).collect();
        let (fingerprint, name) = (&self.fingerprint, &self.name);
        format!("{PREFIX}|{VERSION}|{fingerprint}|{name}|{}", addresses.join(","))
    }

    pub fn parse(text: &str) -> Result<Self, Unreadable> {
        let rest = text
            .strip_prefix(PREFIX)
            .and_then(|rest| rest.strip_prefix('|'))
            .ok_or(Unreadable::Foreign)?;
        if text.len() > MAX_LENGTH {
            return Err(Unreadable::Damaged);
        }
        let (version, rest) = rest.split_once('|').ok_or(Unreadable::Damaged)?;
        if version != VERSION {
            let known = version.parse::<u16>().is_ok_and(|version| version > 1);
            return Err(if known { Unreadable::Newer } else { Unreadable::Damaged });
        }
        let fields: Vec<_> = rest.split('|').collect();
        let &[fingerprint, name, addresses] = fields.as_slice() else {
            return Err(Unreadable::Damaged);
        };
        if !valid_peer_id(fingerprint) || !is_name(name) {
            return Err(Unreadable::Damaged);
        }
        let addresses: Vec<Ipv4Addr> = addresses
            .split(',')
            .map(|address| address.parse().ok().filter(is_local))
            .collect::<Option<_>>()
            .ok_or(Unreadable::Damaged)?;
        if addresses.len() > MAX_ADDRESSES {
            return Err(Unreadable::Damaged);
        }
        Ok(Self { fingerprint: fingerprint.to_owned(), name: name.to_owned(), addresses })
    }

    /// The addresses, starting with the one that is closest to an own address. Those of
    /// virtual networks of the other device do not answer.
    pub fn nearest(&self, own: &[Ipv4Addr]) -> Vec<Ipv4Addr> {
        let distance = |address: &Ipv4Addr| {
            own.iter()
                .map(|own| u32::from(*own) ^ u32::from(*address))
                .min()
                .map_or(0, |difference| 32 - difference.leading_zeros())
        };
        let mut addresses = self.addresses.clone();
        addresses.sort_by_key(distance);
        addresses.dedup();
        addresses
    }
}

fn is_name(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && name.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
}

fn is_local(address: &Ipv4Addr) -> bool {
    address.is_private() || address.is_link_local() || address.is_loopback()
}

/// The addresses under which other devices can reach this one, the usual one first.
pub fn local_addresses() -> io::Result<Vec<Ipv4Addr>> {
    // Nothing is sent. The system only chooses the interface for this destination.
    let usual = UdpSocket::bind("0.0.0.0:0")
        .and_then(|socket| {
            socket.connect((Ipv4Addr::new(192, 0, 2, 1), 9))?;
            socket.local_addr()
        })
        .map(|address| address.ip());
    let mut addresses: Vec<_> = ipv4_interfaces()?
        .into_iter()
        .map(|(_, interface)| interface.ip)
        .filter(|address| is_local(address) && !address.is_loopback())
        .collect();
    addresses.sort_by_key(|address| {
        let unusual = usual.as_ref().map_or(true, |usual| *usual != *address);
        (unusual, address.is_link_local(), *address)
    });
    addresses.dedup();
    addresses.truncate(MAX_ADDRESSES);
    Ok(addresses)
}

/// Print the code of this device.
pub fn print() -> io::Result<()> {
    let addresses = local_addresses()?;
    let invitation = Invitation {
        fingerprint: local_identity()?,
        name: get_device_name(),
        addresses,
    };
    emit(Event::Invitation {
        // Without an address the code would be of no use.
        code: (!invitation.addresses.is_empty()).then(|| invitation.encode()),
        addresses: &invitation.addresses,
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn invitation() -> Invitation {
        Invitation {
            fingerprint: "0f".repeat(32),
            name: "Desktop.home-1".to_owned(),
            addresses: vec![Ipv4Addr::new(172, 20, 0, 1), Ipv4Addr::new(192, 168, 1, 20)],
        }
    }

    #[test]
    fn a_code_is_read_as_it_was_written() {
        let text = invitation().encode();
        assert!(text.starts_with("ONYX-PAIR|1|0f0f"));
        assert!(text.ends_with("|Desktop.home-1|172.20.0.1,192.168.1.20"));
        assert_eq!(Invitation::parse(&text), Ok(invitation()));

        // The longest one that a device creates can be read as well.
        let longest = Invitation {
            name: "n".repeat(64),
            addresses: vec![Ipv4Addr::new(192, 168, 100, 200); MAX_ADDRESSES],
            ..invitation()
        };
        assert_eq!(Invitation::parse(&longest.encode()), Ok(longest));
    }

    #[test]
    fn other_codes_are_refused() {
        let good = invitation().encode();
        for foreign in ["", "https://example.com", "ONYX", "ONYX-PAIRS|1", "onyx-pair|1|"] {
            assert_eq!(Invitation::parse(foreign), Err(Unreadable::Foreign), "{foreign}");
        }
        let newer = good.replacen("|1|", "|2|", 1);
        assert_eq!(Invitation::parse(&newer), Err(Unreadable::Newer));
        for damaged in [
            "ONYX-PAIR|".to_owned(),
            "ONYX-PAIR|1|".to_owned(),
            good.replacen("|1|", "|x|", 1),
            good.replacen("|1|", "|0|", 1),
            good.replacen("0f", "0F", 1),
            good.replacen("0f", "", 1),
            good.replacen("Desktop", "Desk top", 1),
            good.replacen("Desktop.home-1", "", 1),
            good.replacen("192.168.1.20", "8.8.8.8", 1),
            good.replacen("192.168.1.20", "192.168.1.20:80", 1),
            good.replacen("192.168.1.20", "", 1),
            format!("{good},10.0.0.1,10.0.0.2,10.0.0.3"),
            format!("{good}|more"),
            format!("{good}{}", " ".repeat(300)),
        ] {
            assert_eq!(Invitation::parse(&damaged), Err(Unreadable::Damaged), "{damaged}");
        }
    }

    #[test]
    fn the_address_in_the_own_network_comes_first() {
        let expected = [Ipv4Addr::new(192, 168, 1, 20), Ipv4Addr::new(172, 20, 0, 1)];
        assert_eq!(invitation().nearest(&[Ipv4Addr::new(192, 168, 1, 77)]), expected);
        // The order of the other device is as good as any without an own address.
        assert_eq!(invitation().nearest(&[]), invitation().addresses);
    }

    #[test]
    fn own_addresses_belong_to_a_local_network() {
        for address in local_addresses().unwrap() {
            assert!(is_local(&address) && !address.is_loopback());
        }
    }
}
