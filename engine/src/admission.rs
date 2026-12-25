//! Limits what a connection can use before its peer has proven its identity.
//! Authenticated transfers have their own slots, so a peer that has not
//! authenticated can neither take one nor delay a stop request.
use std::collections::VecDeque;
use std::io;
use std::net::IpAddr;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use crate::session::Interrupt;

/// Covers the TLS handshake and the session header, whatever traffic arrives.
pub const AUTHENTICATION_DEADLINE: Duration = Duration::from_secs(10);
pub const MAX_TRANSFERS: usize = 4;
const MAX_PENDING: usize = 16;
const MAX_PENDING_PER_SOURCE: usize = 4;
const MAX_FAILURES_PER_SOURCE: usize = 30;
const MAX_RECORDED_FAILURES: usize = 1024;
const FAILURE_WINDOW: Duration = Duration::from_secs(60);

struct Pending {
    id: u64,
    source: IpAddr,
    interrupt: Interrupt,
    evicted: bool,
}

#[derive(Default)]
struct State {
    closing: bool,
    next_id: u64,
    transfers: usize,
    // One entry per unauthenticated worker, in order of arrival. An evicted
    // entry stays until its worker has released the connection.
    pending: Vec<Pending>,
    failures: VecDeque<(Instant, IpAddr)>,
}

impl State {
    fn failures(&self, source: IpAddr) -> usize {
        self.failures.iter().filter(|(_, ip)| *ip == source).count()
    }

    fn waiting(&self, source: IpAddr) -> usize {
        self.pending
            .iter()
            .filter(|entry| !entry.evicted && entry.source == source)
            .count()
    }

    fn evict_oldest(&mut self, source: IpAddr) {
        if let Some(entry) = self
            .pending
            .iter_mut()
            .find(|entry| !entry.evicted && entry.source == source)
        {
            entry.evicted = true;
            entry.interrupt.shut_down();
        }
    }

    // The source with the most connections loses its oldest one. Among equals
    // the oldest connection goes, so a new arrival has the longest to finish.
    fn busiest_source(&self) -> Option<IpAddr> {
        let mut busiest = None;
        let mut most = 0;
        for entry in self.pending.iter().filter(|entry| !entry.evicted) {
            let count = self.waiting(entry.source);
            if count > most {
                most = count;
                busiest = Some(entry.source);
            }
        }
        busiest
    }
}

#[derive(Default)]
pub struct Admission(Mutex<State>);

impl Admission {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether a source has used up its failed attempts for now.
    pub fn refuses(&self, source: IpAddr) -> bool {
        let mut state = self.state();
        let now = Instant::now();
        while state
            .failures
            .front()
            .is_some_and(|(time, _)| now.duration_since(*time) >= FAILURE_WINDOW)
        {
            state.failures.pop_front();
        }
        state.failures(source) >= MAX_FAILURES_PER_SOURCE
    }

    /// Make space for one connection by evicting unauthenticated ones. Returns
    /// false until a worker has released its place.
    pub fn has_room(&self, source: IpAddr) -> bool {
        let mut state = self.state();
        if state.waiting(source) >= MAX_PENDING_PER_SOURCE {
            state.evict_oldest(source);
        }
        if state.pending.len() < MAX_PENDING {
            return true;
        }
        if !state.pending.iter().any(|entry| entry.evicted)
            && let Some(busiest) = state.busiest_source()
        {
            state.evict_oldest(busiest);
        }
        false
    }

    /// Register a connection. Only the accept loop calls this, after `has_room`.
    pub fn admit(self: &Arc<Self>, source: IpAddr, interrupt: Interrupt) -> Ticket {
        let mut state = self.state();
        let id = state.next_id;
        state.next_id += 1;
        state.pending.push(Pending {
            id,
            source,
            interrupt,
            evicted: false,
        });
        Ticket {
            admission: Arc::clone(self),
            id,
            source,
            stage: Stage::Unauthenticated,
        }
    }

    /// Refuse further transfers if none is active, or always when draining.
    /// Unauthenticated connections are dropped. Returns whether it was idle.
    pub fn close(&self, drain: bool) -> bool {
        let mut state = self.state();
        let idle = state.transfers == 0;
        if idle || drain {
            state.closing = true;
            for entry in &mut state.pending {
                entry.evicted = true;
                entry.interrupt.shut_down();
            }
        }
        idle
    }

    pub fn idle(&self) -> bool {
        self.state().transfers == 0
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    Unauthenticated,
    Refused,
    Transfer,
}

/// The place a connection holds. Dropping it releases the place.
pub struct Ticket {
    admission: Arc<Admission>,
    id: u64,
    source: IpAddr,
    stage: Stage,
}

impl Ticket {
    /// Move an authenticated peer to a transfer slot.
    pub fn authenticated(&mut self) -> io::Result<()> {
        self.stage = Stage::Refused;
        let mut state = self.admission.state();
        state.failures.retain(|(_, ip)| *ip != self.source);
        let index = state.pending.iter().position(|entry| entry.id == self.id);
        let Some(index) = index.filter(|index| !state.closing && !state.pending[*index].evicted)
        else {
            return Err(io::Error::from(io::ErrorKind::ConnectionAborted));
        };
        if state.transfers >= MAX_TRANSFERS {
            return Err(io::Error::other(
                "All incoming transfer slots are in use",
            ));
        }
        state.pending.remove(index);
        state.transfers += 1;
        self.stage = Stage::Transfer;
        Ok(())
    }

    pub fn is_authenticated(&self) -> bool {
        self.stage != Stage::Unauthenticated
    }
}

impl Drop for Ticket {
    fn drop(&mut self) {
        let mut state = self.admission.state();
        if self.stage == Stage::Transfer {
            state.transfers -= 1;
            return;
        }
        state.pending.retain(|entry| entry.id != self.id);
        if self.stage == Stage::Unauthenticated && !state.closing {
            if state.failures.len() == MAX_RECORDED_FAILURES {
                state.failures.pop_front();
            }
            state.failures.push_back((Instant::now(), self.source));
            let limited = state.failures(self.source) == MAX_FAILURES_PER_SOURCE;
            drop(state);
            if limited {
                eprintln!("[{}] Too many failed connections, refusing more for now.", self.source);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::Transport;
    use std::net::{TcpListener, TcpStream};

    fn source(last: u8) -> IpAddr {
        IpAddr::from([192, 168, 1, last])
    }

    fn connection() -> (Transport, TcpStream) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let peer = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let timeout = Duration::from_secs(5);
        let socket = listener.accept().unwrap().0;
        (Transport::new(socket, timeout, timeout).unwrap(), peer)
    }

    struct Fixture {
        admission: Arc<Admission>,
        transport: Transport,
        _peer: TcpStream,
    }

    impl Fixture {
        fn new() -> Self {
            let (transport, peer) = connection();
            Self { admission: Arc::default(), transport, _peer: peer }
        }

        fn admit(&self, last: u8) -> Ticket {
            assert!(self.admission.has_room(source(last)));
            self.admission.admit(source(last), self.transport.interrupt().unwrap())
        }

        fn evicted(&self, ticket: &Ticket) -> bool {
            let state = self.admission.state();
            state.pending.iter().any(|entry| entry.id == ticket.id && entry.evicted)
        }
    }

    #[test]
    fn a_source_replaces_its_own_oldest_connection() {
        let fixture = Fixture::new();
        let other = fixture.admit(1);
        let own: Vec<_> = (0..=MAX_PENDING_PER_SOURCE).map(|_| fixture.admit(2)).collect();
        assert!(fixture.evicted(&own[0]));
        assert!(own[1..].iter().all(|ticket| !fixture.evicted(ticket)));
        assert!(!fixture.evicted(&other));
    }

    #[test]
    fn a_full_queue_makes_room_without_exceeding_its_limit() {
        let fixture = Fixture::new();
        let single = fixture.admit(100);
        let mut tickets = Vec::new();
        for index in 0..MAX_PENDING - 1 {
            tickets.push(fixture.admit((index / MAX_PENDING_PER_SOURCE) as u8));
        }
        // The new source waits for the evicted worker instead of adding one.
        assert!(!fixture.admission.has_room(source(200)));
        assert!(!fixture.admission.has_room(source(200)));
        assert!(fixture.evicted(&tickets[0]));
        assert_eq!(tickets.iter().filter(|ticket| fixture.evicted(ticket)).count(), 1);
        assert!(!fixture.evicted(&single));
        drop(tickets.remove(0));
        let mut trusted = fixture.admit(200);
        trusted.authenticated().unwrap();
        assert!(!fixture.admission.idle());
    }

    #[test]
    fn transfer_slots_are_separate_and_released() {
        let fixture = Fixture::new();
        let mut transfers: Vec<_> = (0..MAX_TRANSFERS)
            .map(|_| {
                let mut ticket = fixture.admit(1);
                ticket.authenticated().unwrap();
                ticket
            })
            .collect();
        let mut extra = fixture.admit(1);
        assert!(extra.authenticated().is_err());
        assert!(extra.is_authenticated());
        drop(extra);
        assert_eq!(fixture.admission.state().failures(source(1)), 0);
        transfers.pop();
        fixture.admit(1).authenticated().unwrap();
        drop(transfers);
        assert!(fixture.admission.idle());
        assert!(fixture.admission.state().pending.is_empty());
    }

    #[test]
    fn repeated_failures_are_limited_per_source_until_they_expire() {
        let fixture = Fixture::new();
        for _ in 0..MAX_FAILURES_PER_SOURCE {
            assert!(!fixture.admission.refuses(source(1)));
            drop(fixture.admit(1));
        }
        assert!(fixture.admission.refuses(source(1)));
        assert!(!fixture.admission.refuses(source(2)));
        for (time, _) in &mut fixture.admission.state().failures {
            *time -= FAILURE_WINDOW;
        }
        assert!(!fixture.admission.refuses(source(1)));

        // Many sources cannot grow the record without limit.
        for index in 0..MAX_RECORDED_FAILURES + 10 {
            drop(fixture.admit((index % 250) as u8));
        }
        assert_eq!(fixture.admission.state().failures.len(), MAX_RECORDED_FAILURES);
    }

    #[test]
    fn closing_ignores_unauthenticated_connections_but_protects_transfers() {
        let fixture = Fixture::new();
        let mut transfer = fixture.admit(1);
        transfer.authenticated().unwrap();
        let mut late = fixture.admit(1);
        assert!(!fixture.admission.close(false));
        assert!(!fixture.evicted(&late));
        drop(transfer);
        assert!(fixture.admission.close(false));
        // A handshake that completes after the stop cannot start a transfer.
        assert!(late.authenticated().is_err());
        assert!(fixture.admission.idle());
    }
}
