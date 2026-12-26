use std::collections::{BTreeSet, HashSet};
use std::io;
use std::net::{Ipv4Addr, SocketAddrV4, UdpSocket};
use std::thread;
use std::time::{Duration, Instant};

use socket2::{Domain, Protocol, SockRef, Socket, Type};

use super::{MAX_PACKETS_PER_POLL, ipv4_interfaces, parse_response};
use crate::host;
use crate::readiness::wait_readable;

const GROUP: Ipv4Addr = Ipv4Addr::new(239, 255, 79, 88);
const PORT: u16 = 7880;
const ANNOUNCE_INTERVAL: Duration = Duration::from_secs(5);
const MIN_ANNOUNCE_INTERVAL: Duration = Duration::from_secs(1);
pub(super) const POLL_INTERVAL: Duration = Duration::from_millis(100);
/// How long a request to stop can wait on a device that saves its battery.
const POWER_SAVING_INTERVAL: Duration = Duration::from_secs(1);
pub(super) const QUERY: &[u8] = b"ONX5_DISCOVER";

type Interfaces = BTreeSet<(Option<u32>, Ipv4Addr)>;

fn interfaces() -> io::Result<Interfaces> {
    let mut indexes = HashSet::new();
    Ok(ipv4_interfaces()?
        .into_iter()
        // Multicast group membership belongs to the adapter, even when it
        // has multiple IPv4 addresses.
        .filter(|(index, _)| index.is_none_or(|index| indexes.insert(index)))
        .map(|(index, address)| (index, address.ip))
        .collect())
}

pub(super) struct LanSocket {
    pub(super) socket: UdpSocket,
    interfaces: Interfaces,
    joined: BTreeSet<Ipv4Addr>,
}

impl LanSocket {
    pub(super) fn open() -> io::Result<Self> {
        Self::bind(interfaces()?)
    }

    fn bind(interfaces: Interfaces) -> io::Result<Self> {
        let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
        socket.set_reuse_address(true)?;
        #[cfg(target_os = "macos")]
        socket.set_reuse_port(true)?;
        socket.bind(&SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, PORT).into())?;
        socket.set_nonblocking(true)?;
        socket.set_multicast_ttl_v4(1)?;
        socket.set_multicast_loop_v4(true)?;
        #[cfg(target_os = "linux")]
        socket.set_multicast_all_v4(false)?;

        let joined = interfaces
            .iter()
            .map(|(_, ip)| *ip)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .filter(|ip| socket.join_multicast_v4(&GROUP, ip).is_ok())
            .collect();
        Ok(Self {
            socket: socket.into(),
            interfaces,
            joined,
        })
    }

    pub(super) fn send(&self, message: &[u8]) -> bool {
        let socket = SockRef::from(&self.socket);
        let mut sent = !self.joined.is_empty();
        for ip in &self.joined {
            sent &= socket
                .set_multicast_if_v4(ip)
                .and_then(|()| self.socket.send_to(message, (GROUP, PORT)))
                .is_ok();
        }
        sent
    }
}

pub(super) fn advertise(
    announcements: &[&str],
    own_id: &str,
    running: &dyn Fn() -> bool,
) -> io::Result<()> {
    let mut lan = LanSocket::open()?;
    lan.send(QUERY);
    let now = Instant::now();
    let mut last_announcement = now;
    let mut next_announcement = now;
    let mut check_interfaces = now + ANNOUNCE_INTERVAL;
    let mut retry_membership = false;
    let mut buffer = [0; 65535];
    while running() {
        let now = Instant::now();
        if now >= check_interfaces {
            if let Ok(current) = interfaces()
                && (lan.interfaces != current
                    || retry_membership
                    || current
                        .iter()
                        .any(|(_, ip)| !ip.is_loopback() && !lan.joined.contains(ip)))
            {
                lan = LanSocket::bind(current)?;
                lan.send(QUERY);
                next_announcement = now;
            }
            check_interfaces = now + ANNOUNCE_INTERVAL;
        }
        if now >= next_announcement {
            retry_membership = false;
            for announcement in announcements {
                retry_membership |= !lan.send(announcement.as_bytes());
            }
            last_announcement = now;
            next_announcement = now + ANNOUNCE_INTERVAL;
        }
        for _ in 0..MAX_PACKETS_PER_POLL {
            match lan.socket.recv_from(&mut buffer) {
                Ok((size, source)) => {
                    let message = &buffer[..size];
                    if message == QUERY {
                        next_announcement =
                            next_announcement.min(last_announcement + MIN_ANNOUNCE_INTERVAL);
                    } else if let Some(device) = parse_response(message, source, true)
                        && device.peer_id != own_id
                    {
                        device.emit();
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            }
        }
        if host::saves_power() {
            let due = next_announcement.min(check_interfaces);
            let time = due.saturating_duration_since(Instant::now()).min(POWER_SAVING_INTERVAL);
            // The socket can be readable for a reason that no packet explains.
            wait_readable(&lan.socket, time.max(Duration::from_millis(10)));
        } else {
            thread::sleep(POLL_INTERVAL);
        }
    }
    Ok(())
}
