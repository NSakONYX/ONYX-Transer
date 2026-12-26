//! Waiting for a socket without looking at it many times per second.
use std::io;
use std::num::NonZeroUsize;
use std::thread;
use std::time::Duration;

use polling::{AsSource, Event, Events, Poller};

/// Returns early once the socket has something to read or to accept. This costs a few
/// system calls, so it is only meant for long times.
pub fn wait_readable(socket: &impl AsSource, timeout: Duration) {
    if let Err(error) = try_wait(socket, timeout) {
        eprintln!("Cannot wait for the network: {error}");
        thread::sleep(timeout.min(Duration::from_millis(100)));
    }
}

fn try_wait(socket: &impl AsSource, timeout: Duration) -> io::Result<()> {
    let poller = Poller::new()?;
    let mut events = Events::with_capacity(NonZeroUsize::MIN);
    // SAFETY: The caller keeps the socket open, and it is deregistered below.
    unsafe { poller.add(&socket.source(), Event::readable(0))? };
    let result = poller.wait(&mut events, Some(timeout));
    poller.delete(socket.source())?;
    result.map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::UdpSocket;
    use std::time::Instant;

    #[test]
    fn data_ends_the_wait() {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        let start = Instant::now();
        wait_readable(&socket, Duration::from_millis(50));
        assert!(start.elapsed() >= Duration::from_millis(40));

        let sender = UdpSocket::bind("127.0.0.1:0").unwrap();
        sender.send_to(b"1", socket.local_addr().unwrap()).unwrap();
        let start = Instant::now();
        wait_readable(&socket, Duration::from_secs(10));
        assert!(start.elapsed() < Duration::from_secs(5));
    }
}
