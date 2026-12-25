//! The system's own statistics for a TCP connection. They show whether the
//! network, the receiver or the sending application limited the throughput.
use std::net::TcpStream;
use std::time::Duration;

use serde::Serialize;

#[derive(Serialize)]
pub struct TcpInfo {
    rtt_ms: f64,
    min_rtt_ms: f64,
    congestion_window_bytes: u64,
    bytes_retransmitted: u64,
    /// The peer's receive window was full.
    receiver_limited_ms: u64,
    /// The congestion window was full.
    network_limited_ms: u64,
    /// Nothing was waiting to be sent.
    sender_limited_ms: u64,
    /// On a local network this usually follows a loss.
    #[serde(skip_serializing_if = "Option::is_none")]
    packets_received_out_of_order: Option<u64>,
}

impl TcpInfo {
    /// Limit the counters to one period. The other values are current ones.
    pub fn since(self, before: &Self, elapsed: Duration) -> Self {
        let difference = |after: Option<u64>, before: Option<u64>| {
            after.zip(before).map(|(after, before)| after.saturating_sub(before))
        };
        let receiver_limited_ms = self.receiver_limited_ms.saturating_sub(before.receiver_limited_ms);
        let network_limited_ms = self.network_limited_ms.saturating_sub(before.network_limited_ms);
        Self {
            bytes_retransmitted: self.bytes_retransmitted.saturating_sub(before.bytes_retransmitted),
            receiver_limited_ms,
            network_limited_ms,
            // Linux counts only the time with data in flight.
            sender_limited_ms: (elapsed.as_millis() as u64)
                .saturating_sub(receiver_limited_ms + network_limited_ms),
            packets_received_out_of_order: difference(
                self.packets_received_out_of_order,
                before.packets_received_out_of_order,
            ),
            ..self
        }
    }
}

#[cfg(target_os = "linux")]
pub fn read(socket: &TcpStream) -> Option<TcpInfo> {
    use std::os::fd::AsRawFd;

    // libc leaves out the fields added after Linux 2.6. Their offsets belong to
    // the kernel's stable interface, which only grows at the end.
    let mut data = [0_u8; 232];
    let mut length = data.len() as libc::socklen_t;
    // SAFETY: The descriptor is live and the kernel writes at most `length` bytes.
    let result = unsafe {
        libc::getsockopt(
            socket.as_raw_fd(),
            libc::IPPROTO_TCP,
            libc::TCP_INFO,
            data.as_mut_ptr().cast(),
            &mut length,
        )
    };
    if result != 0 || length as usize != data.len() {
        return None;
    }
    let u32_at = |offset: usize| {
        u64::from(u32::from_ne_bytes(data[offset..offset + 4].try_into().unwrap()))
    };
    let u64_at = |offset: usize| u64::from_ne_bytes(data[offset..offset + 8].try_into().unwrap());
    let (busy, receiver, buffer) = (u64_at(168), u64_at(176), u64_at(184));
    Some(TcpInfo {
        rtt_ms: u32_at(68) as f64 / 1e3,
        min_rtt_ms: u32_at(148) as f64 / 1e3,
        congestion_window_bytes: u32_at(80) * u32_at(16),
        bytes_retransmitted: u64_at(208),
        receiver_limited_ms: receiver / 1000,
        network_limited_ms: busy.saturating_sub(receiver + buffer) / 1000,
        sender_limited_ms: buffer / 1000,
        packets_received_out_of_order: Some(u32_at(224)),
    })
}

#[cfg(windows)]
pub fn read(socket: &TcpStream) -> Option<TcpInfo> {
    use std::mem::{MaybeUninit, size_of};
    use std::os::windows::io::AsRawSocket;
    use std::ptr::null_mut;
    use windows_sys::Win32::Networking::WinSock::{SIO_TCP_INFO, TCP_INFO_v1, WSAIoctl};

    let version = 1_u32;
    let mut info = MaybeUninit::<TCP_INFO_v1>::zeroed();
    let mut returned = 0;
    // SAFETY: The socket is live, version 1 fills a TCP_INFO_v1 structure, and
    // without an OVERLAPPED structure the call completes before it returns.
    let result = unsafe {
        WSAIoctl(
            socket.as_raw_socket() as usize,
            SIO_TCP_INFO,
            (&raw const version).cast(),
            size_of::<u32>() as u32,
            info.as_mut_ptr().cast(),
            size_of::<TCP_INFO_v1>() as u32,
            &mut returned,
            null_mut(),
            None,
        )
    };
    if result != 0 || returned as usize != size_of::<TCP_INFO_v1>() {
        return None;
    }
    // SAFETY: The call initialized the whole structure.
    let info = unsafe { info.assume_init() };
    Some(TcpInfo {
        rtt_ms: f64::from(info.RttUs) / 1e3,
        min_rtt_ms: f64::from(info.MinRttUs) / 1e3,
        congestion_window_bytes: info.Cwnd.into(),
        bytes_retransmitted: info.BytesRetrans.into(),
        receiver_limited_ms: info.SndLimTimeRwin.into(),
        network_limited_ms: info.SndLimTimeCwnd.into(),
        sender_limited_ms: info.SndLimTimeSnd.into(),
        packets_received_out_of_order: None,
    })
}

#[cfg(not(any(target_os = "linux", windows)))]
pub fn read(_socket: &TcpStream) -> Option<TcpInfo> {
    None
}

#[cfg(all(test, any(target_os = "linux", windows)))]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    #[test]
    fn statistics_of_a_live_connection_are_plausible() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (mut server, _) = listener.accept().unwrap();
        let before = read(&client).unwrap();
        client.write_all(&[7; 4096]).unwrap();
        server.read_exact(&mut [0; 4096]).unwrap();
        let info = read(&client).unwrap().since(&before, Duration::from_secs(5));
        assert!(info.rtt_ms < 1000.0 && info.min_rtt_ms < 1000.0);
        assert!(info.congestion_window_bytes >= 1024);
        assert_eq!(info.bytes_retransmitted, 0);
        assert!(info.sender_limited_ms > 4000);
    }
}
