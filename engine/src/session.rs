use std::collections::HashMap;
use std::error::Error;
use std::fmt;
use std::io::{self, IoSlice, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpStream};
use std::num::NonZeroUsize;
use std::sync::{Arc, Condvar, LazyLock, Mutex};
use std::time::{Duration, Instant};

use polling::{Event as Interest, Events, Poller};

use crate::bandwidth::Share;
use crate::diagnostics::{self, Stage, timed};
use crate::events::{Direction, Event, emit, next_id};
use crate::tcp_info::{self, TcpInfo};

static ACTIVE: LazyLock<Mutex<HashMap<u64, Arc<Control>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Active,
    /// The user has paused the transfer, but its connection is still open.
    Pausing,
    Cancelled,
    Finished,
}

/// The sender has stopped a transfer that it can resume later.
#[derive(Debug)]
struct Paused;

impl fmt::Display for Paused {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Transfer paused")
    }
}

impl Error for Paused {}

/// The data is kept like after any other end of the connection.
pub fn paused() -> io::Error {
    io::Error::new(io::ErrorKind::UnexpectedEof, Paused)
}

pub fn is_pause(error: &io::Error) -> bool {
    error.get_ref().is_some_and(|error| error.is::<Paused>())
}

/// Ends the connection of a transport that another thread may be waiting on.
pub struct Interrupt {
    socket: TcpStream,
    poller: Arc<Poller>,
}

impl Interrupt {
    pub fn shut_down(&self) {
        let _ = self.socket.shutdown(Shutdown::Both);
        let _ = self.poller.notify();
    }
}

struct Control {
    interrupt: Interrupt,
    direction: Direction,
    state: Mutex<State>,
    /// Wakes a session that waits for the bandwidth limit.
    changed: Condvar,
}

impl Control {
    fn sleep(&self, time: Duration) -> io::Result<()> {
        let state = self.state.lock().unwrap();
        let (state, _) = self
            .changed
            .wait_timeout_while(state, time, |state| check_state(*state).is_ok())
            .unwrap();
        check_state(*state)
    }
}

pub struct Session {
    pub id: u64,
    control: Arc<Control>,
}

impl Session {
    pub fn register(transport: &mut Transport, direction: Direction) -> io::Result<Self> {
        let session = Self {
            id: next_id(),
            control: Arc::new(Control {
                interrupt: transport.interrupt()?,
                direction,
                state: Mutex::new(State::Active),
                changed: Condvar::new(),
            }),
        };
        transport.control = Some(Arc::clone(&session.control));
        transport.share = Some(Share::new(direction));
        ACTIVE
            .lock()
            .unwrap()
            .insert(session.id, Arc::clone(&session.control));
        Ok(session)
    }

    pub fn execute(
        self,
        file_count: usize,
        peer: &str,
        operation: impl FnOnce(&Self) -> io::Result<()>,
    ) -> io::Result<()> {
        emit(Event::SessionStarted {
            session_id: self.id,
            direction: self.control.direction,
            file_count,
            peer,
        });

        diagnostics::begin();
        let result = operation(&self);
        let cancelled = self.finish();
        let paused = !cancelled && result.as_ref().is_err_and(is_pause);
        let session_id = self.id;
        drop(self);
        emit(Event::SessionFinished {
            session_id,
            cancelled,
            paused,
        });
        if cancelled || paused { Ok(()) } else { result }
    }

    pub fn check(&self) -> io::Result<()> {
        check_state(*self.control.state.lock().unwrap())
    }

    pub fn is_pausing(&self) -> bool {
        *self.control.state.lock().unwrap() == State::Pausing
    }

    // Serialize the short publication step with cancellation. Hashing and
    // syncing the temporary file both happen outside this lock. A pause has come
    // too late for a file that is already complete.
    pub fn commit(&self, last: bool, publish: impl FnOnce() -> io::Result<()>) -> io::Result<()> {
        let mut state = self.control.state.lock().unwrap();
        if *state == State::Cancelled {
            return Err(session_cancelled());
        }
        publish()?;
        if last {
            *state = State::Finished;
        }
        Ok(())
    }

    pub fn finish(&self) -> bool {
        let mut state = self.control.state.lock().unwrap();
        if *state == State::Cancelled {
            return true;
        }
        *state = State::Finished;
        false
    }

    pub fn fail_cancellation(&self) {
        *self.control.state.lock().unwrap() = State::Finished;
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        ACTIVE.lock().unwrap().remove(&self.id);
    }
}

fn session_cancelled() -> io::Error {
    io::Error::other("Session cancelled")
}

fn check_state(state: State) -> io::Result<()> {
    match state {
        State::Active | State::Finished => Ok(()),
        State::Pausing => Err(paused()),
        State::Cancelled => Err(session_cancelled()),
    }
}

/// End a session at the next opportunity and keep its data. Only the sender can
/// resume a transfer, so only the sender can pause one.
pub fn pause(id: u64) {
    let control = ACTIVE.lock().unwrap().get(&id).cloned();
    if let Some(control) = control
        && control.direction == Direction::Send
    {
        let mut state = control.state.lock().unwrap();
        if *state == State::Active {
            *state = State::Pausing;
            control.changed.notify_all();
            let _ = control.interrupt.poller.notify();
        }
    }
}

pub fn cancel(id: u64) {
    let control = ACTIVE.lock().unwrap().get(&id).cloned();
    if let Some(control) = control {
        let mut state = control.state.lock().unwrap();
        if matches!(*state, State::Active | State::Pausing) {
            *state = State::Cancelled;
            control.changed.notify_all();
            control.interrupt.shut_down();
        }
    }
}

const SOCKET_KEY: usize = 0;

/// The default upper limit of automatic send buffers on Linux.
#[cfg(windows)]
const SEND_BUFFER: usize = 4 * 1024 * 1024;

pub struct Transport {
    socket: TcpStream,
    poller: Arc<Poller>,
    events: Events,
    control: Option<Arc<Control>>,
    share: Option<Share>,
    read_timeout: Duration,
    write_timeout: Duration,
    deadline: Option<Instant>,
}

impl Transport {
    pub fn new(
        socket: TcpStream,
        read_timeout: Duration,
        write_timeout: Duration,
    ) -> io::Result<Self> {
        // Wait inside the transport so TLS can retain partial reads and writes.
        socket.set_nonblocking(true)?;
        // Otherwise a message sent in two parts waits for the peer's delayed
        // acknowledgement of the first one, for every file.
        let _ = socket.set_nodelay(true);
        let poller = Arc::new(Poller::new()?);
        // SAFETY: Transport owns the socket and deregisters it in Drop.
        unsafe { poller.add(&socket, Interest::none(SOCKET_KEY))? };
        Ok(Self {
            socket,
            poller,
            events: Events::with_capacity(NonZeroUsize::MIN),
            control: None,
            share: None,
            read_timeout,
            write_timeout,
            deadline: None,
        })
    }

    pub fn interrupt(&self) -> io::Result<Interrupt> {
        Ok(Interrupt {
            socket: self.socket.try_clone()?,
            poller: Arc::clone(&self.poller),
        })
    }

    /// Prepare the connection for sending file data.
    ///
    /// Windows does not always grow its automatic send buffer. A connection is
    /// then limited to about 128 KiB per round trip, whatever its bandwidth. An
    /// explicit size would turn working automatic tuning off on other systems.
    pub fn enlarge_send_buffer(&self) {
        #[cfg(windows)]
        let _ = socket2::SockRef::from(&self.socket).set_send_buffer_size(SEND_BUFFER);
    }

    /// Limit all reads and writes together. Unlike the timeouts, traffic does
    /// not extend this deadline.
    pub fn set_deadline(&mut self, deadline: Option<Instant>) {
        self.deadline = deadline;
    }

    pub fn peer_addr(&self) -> io::Result<SocketAddr> {
        self.socket.peer_addr()
    }

    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.socket.local_addr()
    }

    /// Apply the bandwidth limit of the other direction from now on.
    pub fn set_direction(&mut self, direction: Direction) {
        self.share = Some(Share::new(direction));
    }

    pub fn tcp_info(&self) -> Option<TcpInfo> {
        tcp_info::read(&self.socket)
    }

    pub fn replace_read_timeout(&mut self, timeout: Duration) -> Duration {
        std::mem::replace(&mut self.read_timeout, timeout)
    }

    /// Finish the connection of a paused session. Its state no longer ends reads and
    /// writes, but cancelling the session still closes the socket.
    pub fn detach(&mut self, deadline: Instant) {
        self.control = None;
        self.share = None;
        self.deadline = Some(deadline);
    }

    /// Announce the end of the data and wait until the peer has closed the connection.
    pub fn drain(&mut self) -> io::Result<()> {
        self.socket.shutdown(Shutdown::Write)?;
        let mut unused = [0; 4096];
        while self.read(&mut unused)? != 0 {}
        Ok(())
    }

    /// How much may be transferred now. This can wait for the bandwidth limit, which
    /// is not a delay of the network and never counts towards a timeout.
    fn allowance(&mut self, direction: Direction) -> io::Result<usize> {
        let (Some(share), Some(control)) = (&mut self.share, &self.control) else {
            return Ok(usize::MAX);
        };
        share.available(direction, |time| {
            timed(Stage::LimitWait, || control.sleep(time))
        })
    }

    fn spend(&mut self, bytes: usize) {
        if let Some(share) = &mut self.share {
            share.spend(bytes);
        }
    }

    fn wait_for_io<T>(
        &mut self,
        interest: Interest,
        timeout: Duration,
        mut operation: impl FnMut(&TcpStream) -> io::Result<T>,
    ) -> io::Result<T> {
        let (transferring, waiting) = if interest.readable {
            (Stage::SocketRead, Stage::NetworkReadWait)
        } else {
            (Stage::SocketWrite, Stage::NetworkWriteWait)
        };
        let now = Instant::now();
        let mut deadline = now + timeout;
        if let Some(limit) = self.deadline {
            // Data that is always ready would otherwise never reach the wait.
            if now >= limit {
                return Err(io::Error::from(io::ErrorKind::TimedOut));
            }
            deadline = deadline.min(limit);
        }
        loop {
            if let Some(control) = &self.control {
                let state = *control.state.lock().unwrap();
                // The answer to data that was already sent is still worth reading.
                if state != State::Pausing || interest.writable {
                    check_state(state)?;
                }
            }
            match timed(transferring, || operation(&self.socket)) {
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    if Instant::now() >= deadline {
                        return Err(io::Error::from(io::ErrorKind::TimedOut));
                    }
                    self.poller.modify(&self.socket, interest)?;
                    self.events.clear();
                    timed(waiting, || {
                        self.poller.wait_deadline(&mut self.events, deadline)
                    })?;
                }
                result => return result,
            }
        }
    }
}

impl Drop for Transport {
    fn drop(&mut self) {
        let _ = self.poller.delete(&self.socket);
        // On Windows, deleting a socket that is being polled only cancels the
        // poll. Its handle leaks unless the poller sees the cancellation.
        self.events.clear();
        let _ = self.poller.wait(&mut self.events, Some(Duration::ZERO));
    }
}

impl Read for Transport {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let length = buffer.len().min(self.allowance(Direction::Receive)?);
        let bytes = self.wait_for_io(
            Interest::readable(SOCKET_KEY),
            self.read_timeout,
            |mut socket| socket.read(&mut buffer[..length]),
        )?;
        self.spend(bytes);
        Ok(bytes)
    }
}

impl Write for Transport {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        let length = buffer.len().min(self.allowance(Direction::Send)?);
        let bytes = self.wait_for_io(
            Interest::writable(SOCKET_KEY),
            self.write_timeout,
            |mut socket| socket.write(&buffer[..length]),
        )?;
        self.spend(bytes);
        Ok(bytes)
    }

    fn write_vectored(&mut self, buffers: &[IoSlice<'_>]) -> io::Result<usize> {
        let mut allowed = self.allowance(Direction::Send)?;
        let whole = buffers
            .iter()
            .take_while(|buffer| {
                let fits = buffer.len() <= allowed;
                allowed = allowed.saturating_sub(buffer.len());
                fits
            })
            .count();
        if whole == 0
            && let Some(first) = buffers.first()
        {
            return self.write(first);
        }
        let bytes = self.wait_for_io(
            Interest::writable(SOCKET_KEY),
            self.write_timeout,
            |mut socket| socket.write_vectored(&buffers[..whole]),
        )?;
        self.spend(bytes);
        Ok(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.socket.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::mpsc;
    use std::thread;

    fn connected_transport(timeout: Duration) -> (Transport, TcpStream) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let socket = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (peer, _) = listener.accept().unwrap();
        (Transport::new(socket, timeout, timeout).unwrap(), peer)
    }

    #[test]
    fn read_waits_for_data_and_preserves_its_timeout() {
        let timeout = Duration::from_millis(100);
        let (mut transport, mut peer) = connected_transport(timeout);
        let mut byte = [0];
        let start = Instant::now();
        let error = transport.read(&mut byte).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert!(start.elapsed() >= timeout);

        transport.replace_read_timeout(Duration::from_secs(3));
        thread::scope(|scope| {
            scope.spawn(move || {
                thread::sleep(Duration::from_millis(20));
                peer.write_all(b"x").unwrap();
            });
            transport.read_exact(&mut byte).unwrap();
        });
        assert_eq!(&byte, b"x");
        assert_eq!(transport.read(&mut byte).unwrap(), 0);
    }

    #[test]
    fn partial_traffic_does_not_extend_the_deadline() {
        let (mut transport, mut peer) = connected_transport(Duration::from_secs(5));
        let limit = Duration::from_millis(200);
        let start = Instant::now();
        transport.set_deadline(Some(start + limit));
        let sender = thread::spawn(move || {
            while start.elapsed() < limit * 3 && peer.write_all(b"x").is_ok() {
                thread::sleep(Duration::from_millis(10));
            }
            peer
        });
        let error = (0..)
            .find_map(|_| transport.read(&mut [0]).err())
            .unwrap();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert!(start.elapsed() >= limit);
        assert!(start.elapsed() < limit * 3);
        assert!(transport.write(b"x").is_err());

        transport.set_deadline(None);
        let _peer = sender.join().unwrap();
        transport.read_exact(&mut [0]).unwrap();
    }

    #[test]
    fn write_times_out_when_the_peer_stops_reading() {
        let timeout = Duration::from_millis(100);
        let (mut transport, _peer) = connected_transport(timeout);
        let data = [0; 64 * 1024];
        let start = Instant::now();
        let error = (0..512)
            .find_map(|_| transport.write_all(&data).err())
            .expect("an unread socket must apply backpressure");
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert!(start.elapsed() >= timeout);
    }

    #[test]
    fn cancellation_wakes_a_blocked_read() {
        let (mut transport, _peer) = connected_transport(Duration::from_secs(5));
        let session = Session::register(&mut transport, Direction::Receive).unwrap();
        let (done, result) = mpsc::channel();
        let worker = thread::spawn(move || {
            done.send(transport.read(&mut [0])).unwrap();
        });
        assert!(matches!(
            result.recv_timeout(Duration::from_millis(20)),
            Err(mpsc::RecvTimeoutError::Timeout)
        ));
        cancel(session.id);
        let error = result
            .recv_timeout(Duration::from_secs(2))
            .unwrap()
            .unwrap_err();
        assert_eq!(error.to_string(), "Session cancelled");
        worker.join().unwrap();
    }

    #[test]
    fn cancellation_and_final_publication_have_one_winner_per_session() {
        let timeout = Duration::from_secs(1);
        let (mut first_socket, _first_peer) = connected_transport(timeout);
        let (mut other_socket, _other_peer) = connected_transport(timeout);
        let first = Session::register(&mut first_socket, Direction::Send).unwrap();
        let other = Session::register(&mut other_socket, Direction::Send).unwrap();

        cancel(first.id);
        cancel(first.id);
        assert!(
            first
                .commit(true, || panic!("Cancel won before publication"))
                .is_err()
        );
        assert!(first.finish());
        assert!(other.check().is_ok());

        other.commit(true, || Ok(())).unwrap();
        cancel(other.id);
        assert!(!other.finish());
    }

    #[test]
    fn a_pause_stops_sending_but_not_a_completion() {
        let (mut socket, mut peer) = connected_transport(Duration::from_secs(5));
        let session = Session::register(&mut socket, Direction::Send).unwrap();
        pause(session.id);
        assert!(is_pause(&session.check().unwrap_err()));
        assert!(is_pause(&socket.write(b"x").unwrap_err()));
        peer.write_all(b"x").unwrap();
        socket.read_exact(&mut [0]).unwrap();
        session.commit(false, || Ok(())).unwrap();
        assert!(session.is_pausing());

        cancel(session.id);
        assert!(!is_pause(&session.check().unwrap_err()));
        assert!(session.finish());

        let (mut socket, _peer) = connected_transport(Duration::from_secs(5));
        let receiver = Session::register(&mut socket, Direction::Receive).unwrap();
        pause(receiver.id);
        assert!(receiver.check().is_ok());
    }

    #[test]
    fn pausing_and_cancelling_end_a_wait_for_the_bandwidth_limit() {
        for (stop, paused) in [(pause as fn(u64), true), (cancel, false)] {
            let (mut socket, _peer) = connected_transport(Duration::from_secs(5));
            let session = Session::register(&mut socket, Direction::Send).unwrap();
            let start = Instant::now();
            let error = thread::scope(|scope| {
                let sleeper = scope.spawn(|| session.control.sleep(Duration::from_secs(20)));
                thread::sleep(Duration::from_millis(20));
                stop(session.id);
                sleeper.join().unwrap().unwrap_err()
            });
            assert_eq!(is_pause(&error), paused);
            assert!(start.elapsed() < Duration::from_secs(5));
        }
    }
}
