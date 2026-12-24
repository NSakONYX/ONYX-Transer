use std::collections::HashMap;
use std::io::{self, IoSlice, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpStream};
use std::sync::{Arc, LazyLock, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::events::{Direction, Event, emit, next_id};

static ACTIVE: LazyLock<Mutex<HashMap<u64, Arc<Control>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Active,
    Cancelled,
    Finished,
}

struct Control {
    socket: TcpStream,
    state: Mutex<State>,
}

pub struct Session {
    pub id: u64,
    control: Arc<Control>,
}

impl Session {
    pub fn register(transport: &mut Transport) -> io::Result<Self> {
        let session = Self {
            id: next_id(),
            control: Arc::new(Control {
                socket: transport.socket.try_clone()?,
                state: Mutex::new(State::Active),
            }),
        };
        transport.control = Some(Arc::clone(&session.control));
        ACTIVE
            .lock()
            .unwrap()
            .insert(session.id, Arc::clone(&session.control));
        Ok(session)
    }

    pub fn execute(
        self,
        direction: Direction,
        file_count: usize,
        peer: &str,
        operation: impl FnOnce(&Self) -> io::Result<()>,
    ) -> io::Result<()> {
        emit(Event::SessionStarted {
            session_id: self.id,
            direction,
            file_count,
            peer,
        });

        let result = operation(&self);
        let cancelled = self.finish();
        let session_id = self.id;
        drop(self);
        emit(Event::SessionFinished {
            session_id,
            cancelled,
        });
        if cancelled { Ok(()) } else { result }
    }

    pub fn check(&self) -> io::Result<()> {
        check_state(*self.control.state.lock().unwrap())
    }

    // Serialize the short publication step with cancellation. Hashing and
    // syncing the temporary file both happen outside this lock.
    pub fn commit(&self, last: bool, publish: impl FnOnce() -> io::Result<()>) -> io::Result<()> {
        let mut state = self.control.state.lock().unwrap();
        check_state(*state)?;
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

fn check_state(state: State) -> io::Result<()> {
    if state == State::Cancelled {
        return Err(io::Error::other("Session cancelled"));
    }
    Ok(())
}

pub fn cancel(id: u64) {
    let control = ACTIVE.lock().unwrap().get(&id).cloned();
    if let Some(control) = control {
        let mut state = control.state.lock().unwrap();
        if *state == State::Active {
            *state = State::Cancelled;
            let _ = control.socket.shutdown(Shutdown::Both);
        }
    }
}

pub struct Transport {
    socket: TcpStream,
    control: Option<Arc<Control>>,
    read_timeout: Duration,
    write_timeout: Duration,
}

impl Transport {
    pub fn new(
        socket: TcpStream,
        read_timeout: Duration,
        write_timeout: Duration,
    ) -> io::Result<Self> {
        // A shutdown from another thread need not wake a blocking socket call.
        // Retry at the transport layer so TLS retains any partial read or write.
        socket.set_nonblocking(true)?;
        Ok(Self {
            socket,
            control: None,
            read_timeout,
            write_timeout,
        })
    }

    pub fn peer_addr(&self) -> io::Result<SocketAddr> {
        self.socket.peer_addr()
    }

    pub fn replace_read_timeout(&mut self, timeout: Duration) -> Duration {
        std::mem::replace(&mut self.read_timeout, timeout)
    }

    fn wait_for_io<T>(
        &self,
        timeout: Duration,
        mut operation: impl FnMut(&TcpStream) -> io::Result<T>,
    ) -> io::Result<T> {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(control) = &self.control {
                check_state(*control.state.lock().unwrap())?;
            }
            match operation(&self.socket) {
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    if remaining.is_zero() {
                        return Err(io::Error::from(io::ErrorKind::TimedOut));
                    }
                    thread::sleep(remaining.min(Duration::from_millis(10)));
                }
                result => return result,
            }
        }
    }
}

impl Read for Transport {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.wait_for_io(self.read_timeout, |mut socket| socket.read(buffer))
    }
}

impl Write for Transport {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        self.wait_for_io(self.write_timeout, |mut socket| socket.write(buffer))
    }

    fn write_vectored(&mut self, buffers: &[IoSlice<'_>]) -> io::Result<usize> {
        self.wait_for_io(self.write_timeout, |mut socket| {
            socket.write_vectored(buffers)
        })
    }

    fn flush(&mut self) -> io::Result<()> {
        self.socket.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn cancellation_and_final_publication_have_one_winner_per_session() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let transport = || {
            let socket = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
            let (peer, _) = listener.accept().unwrap();
            let timeout = Duration::from_secs(1);
            (Transport::new(socket, timeout, timeout).unwrap(), peer)
        };
        let (mut first_socket, _first_peer) = transport();
        let (mut other_socket, _other_peer) = transport();
        let first = Session::register(&mut first_socket).unwrap();
        let other = Session::register(&mut other_socket).unwrap();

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
}
