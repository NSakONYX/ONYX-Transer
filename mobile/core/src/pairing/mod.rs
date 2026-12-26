//! Interactive pairing of two devices with a one-time code.
//!
//! This is the counterpart of `backend/pairing.py` and follows the same protocol, limits and
//! order of steps. The key exchange itself comes from the engine. Every session has a thread.
mod channel;

use std::collections::VecDeque;
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use onyx_engine::pairing::{ClientAttempt, ServerAttempt};
use serde::Serialize;
use serde_json::{Value, json};
use time::OffsetDateTime;
use zeroize::Zeroizing;

use crate::identity::{
    Identity, PublicIdentity, fingerprint, hex, is_device_name, random_bytes, read_certificate,
};
use crate::network::{is_lan, timestamp};
use crate::trust::{Staged, TrustStore, is_fingerprint};
use channel::{
    Channel, Failure, Role, VERSION, attempt_context, check_proof, from_hex, hello,
    identity_binding, kind, read_hello, sign_proof, transcript, until,
};

const SESSION_TIME: Duration = Duration::from_secs(120);
const HANDSHAKE_TIME: Duration = Duration::from_secs(5);
/// How long an address is tried if there are others.
const ADDRESS_TIME: Duration = Duration::from_secs(2);
const MAX_ATTEMPTS: u8 = 3;
const MAX_INCOMING: usize = 4;
const REQUESTS_PER_SOURCE: usize = 3;
const REQUESTS: usize = 16;
const REQUEST_WINDOW: Duration = Duration::from_secs(60);
const RESULTS: usize = 8;
const ACCEPT_POLL: Duration = Duration::from_millis(100);
const UNAVAILABLE: &str = "This pairing action is not available any more.";

/// What the pairing needs to know about the application, and what it tells it.
pub trait Context: Send + Sync {
    fn device_name(&self) -> String;
    /// Something that the user can see has changed.
    fn changed(&self);
    /// A device has become trusted or has lost its trust again. Its address is the one of
    /// the pairing.
    fn trust_changed(&self, fingerprint: &str, address: IpAddr);
    /// Another device wants to pair with this one.
    fn requested(&self, name: &str);
}

/// What the user sees of a session.
#[derive(Clone, Debug, Serialize)]
pub struct SessionView {
    pub id: String,
    pub role: &'static str,
    pub phase: String,
    pub name: String,
    pub fingerprint: String,
    pub expires_at: String,
    pub remaining: u8,
    pub incorrect: bool,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Snapshot {
    pub sessions: Vec<SessionView>,
    pub results: Vec<SessionView>,
}

#[derive(Debug)]
enum Decision {
    Accept,
    Decline,
    Confirm,
    Code(Zeroizing<String>),
}

struct State {
    view: SessionView,
    /// Where the other device is.
    address: IpAddr,
    /// Requests stay hidden until the other device has proven its identity.
    visible: bool,
    committed: bool,
    code: Option<Zeroizing<String>>,
    /// Whether the session waits for a decision, and the decision.
    deciding: bool,
    decision: Option<Decision>,
}

struct Session {
    role: Role,
    id: String,
    deadline: Instant,
    cancelled: AtomicBool,
    state: Mutex<State>,
}

impl Session {
    fn new(role: Role, address: IpAddr) -> io::Result<Arc<Self>> {
        let id = hex(&random_bytes::<16>()?);
        Ok(Arc::new(Self {
            role,
            id: id.clone(),
            deadline: Instant::now() + SESSION_TIME,
            cancelled: AtomicBool::new(false),
            state: Mutex::new(State {
                view: SessionView {
                    id,
                    role: role.name(),
                    phase: "connecting".to_owned(),
                    name: String::new(),
                    fingerprint: String::new(),
                    expires_at: timestamp(OffsetDateTime::now_utc() + SESSION_TIME),
                    remaining: MAX_ATTEMPTS,
                    incorrect: false,
                },
                address,
                visible: false,
                committed: false,
                code: None,
                deciding: false,
                decision: None,
            }),
        }))
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn address(&self) -> IpAddr {
        self.state().address
    }

    fn check(&self) -> Result<(), Failure> {
        if self.cancelled.load(Ordering::Relaxed) {
            return Err(Failure::new("cancelled"));
        }
        if Instant::now() >= self.deadline {
            return Err(Failure::new("expired"));
        }
        Ok(())
    }
}

/// Limits how often other devices can ask for a pairing.
#[derive(Default)]
struct RequestLimit(VecDeque<(Instant, IpAddr)>);

impl RequestLimit {
    fn allow(&mut self, source: IpAddr, now: Instant) -> bool {
        while self
            .0
            .front()
            .is_some_and(|(time, _)| now.duration_since(*time) >= REQUEST_WINDOW)
        {
            self.0.pop_front();
        }
        if self.0.len() >= REQUESTS
            || self.0.iter().filter(|(_, other)| *other == source).count() >= REQUESTS_PER_SOURCE
        {
            return false;
        }
        self.0.push_back((now, source));
        true
    }
}

#[derive(Default)]
struct Shared {
    sessions: Vec<Arc<Session>>,
    results: VecDeque<SessionView>,
    limit: RequestLimit,
}

pub struct Pairing {
    identity: Arc<Identity>,
    trust: Arc<TrustStore>,
    context: Arc<dyn Context>,
    /// The port on which other devices accept requests.
    remote_port: u16,
    shared: Mutex<Shared>,
}

impl Pairing {
    pub fn new(
        identity: Arc<Identity>,
        trust: Arc<TrustStore>,
        context: Arc<dyn Context>,
        remote_port: u16,
    ) -> Arc<Self> {
        Arc::new(Self {
            identity,
            trust,
            context,
            remote_port,
            shared: Mutex::default(),
        })
    }

    fn shared(&self) -> MutexGuard<'_, Shared> {
        self.shared.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn public_identity(&self) -> PublicIdentity {
        self.identity.public(&self.context.device_name())
    }

    /// Accept requests as long as `running` allows it.
    pub fn listen(self: &Arc<Self>, listener: &TcpListener, running: &dyn Fn() -> bool) {
        if let Err(error) = listener.set_nonblocking(true) {
            eprintln!("Pairing requests are not available: {error}");
            return;
        }
        while running() {
            match listener.accept() {
                Ok((stream, address)) => self.incoming(stream, address),
                Err(_) => thread::sleep(ACCEPT_POLL),
            }
        }
        let sessions = self.shared().sessions.clone();
        for session in sessions {
            // Both devices have already confirmed a session in its last phase.
            if session.role == Role::Receiver && session.state().view.phase != "finalizing" {
                session.cancelled.store(true, Ordering::Relaxed);
            }
        }
    }

    fn incoming(self: &Arc<Self>, stream: TcpStream, address: SocketAddr) {
        if !is_lan(address.ip()) {
            return;
        }
        let Ok(mut channel) = Channel::new(stream, Role::Receiver) else {
            return;
        };
        let admitted = {
            let mut shared = self.shared();
            let active = shared.sessions.iter().filter(|other| other.role == Role::Receiver);
            active.count() < MAX_INCOMING && shared.limit.allow(address.ip(), Instant::now())
        };
        if !admitted {
            let _ = channel.send("busy", json!({}));
            return;
        }
        if let Ok(session) = Session::new(Role::Receiver, address.ip()) {
            let this = Arc::clone(self);
            self.launch(session, move |session| {
                let result = this.receive(session, &mut channel);
                (result, Some(channel))
            });
        }
    }

    /// Ask a device to pair with this one. Its fingerprint comes from an announcement, a
    /// connection by address or a QR code, and only a device that proves it can be paired.
    ///
    /// The device can have several addresses. They are tried in this order, and only the
    /// device with this fingerprint is accepted.
    pub fn start(
        self: &Arc<Self>,
        name: &str,
        fingerprint: &str,
        addresses: Vec<Ipv4Addr>,
    ) -> Result<(), String> {
        let first = match addresses.first() {
            Some(first)
                if is_fingerprint(fingerprint)
                    && addresses.iter().all(|address| is_lan((*address).into())) =>
            {
                *first
            }
            _ => return Err("This device cannot be paired.".to_owned()),
        };
        if self.shared().sessions.iter().any(|other| other.role == Role::Initiator) {
            return Err("Another pairing request is still in progress.".to_owned());
        }
        self.require_unpaired(fingerprint, None).map_err(|failure| {
            if failure.status == "rejected" {
                "This device is already paired. Remove its trust before pairing again."
            } else {
                "A pairing request with this device is already in progress."
            }
            .to_owned()
        })?;
        let session = Session::new(Role::Initiator, first.into()).map_err(|error| error.to_string())?;
        {
            let mut state = session.state();
            state.view.name = name.to_owned();
            state.view.fingerprint = fingerprint.to_owned();
            state.visible = true;
        }
        let this = Arc::clone(self);
        self.launch(session, move |session| {
            let mut channel = None;
            let result = this.initiate(session, &addresses, &mut channel);
            (result, channel)
        });
        Ok(())
    }

    fn require_unpaired(&self, fingerprint: &str, own: Option<&str>) -> Result<(), Failure> {
        if self.trust.contains(fingerprint) {
            return Err(Failure::new("rejected"));
        }
        let sessions = self.shared().sessions.clone();
        let busy = sessions.iter().any(|other| {
            own != Some(other.id.as_str()) && other.state().view.fingerprint == fingerprint
        });
        if busy { Err(Failure::new("busy")) } else { Ok(()) }
    }

    fn launch(
        self: &Arc<Self>,
        session: Arc<Session>,
        operation: impl FnOnce(&Session) -> (Result<(), Failure>, Option<Channel>) + Send + 'static,
    ) {
        self.shared().sessions.push(Arc::clone(&session));
        self.context.changed();
        let this = Arc::clone(self);
        let worker = Arc::clone(&session);
        let started = thread::Builder::new().name("onyx-pairing".to_owned()).spawn(move || {
            let (result, channel) = operation(&worker);
            this.finish(&worker, result, channel);
        });
        if started.is_err() {
            self.finish(&session, Err(Failure::new("connection_failed")), None);
        }
    }

    fn finish(&self, session: &Session, result: Result<(), Failure>, channel: Option<Channel>) {
        if let (Err(failure), Some(mut channel)) = (&result, channel)
            && !failure.remote
            && failure.status != "incorrect_code"
        {
            let _ = channel.send(&failure.status, json!({}));
        }
        let mut shared = self.shared();
        shared.sessions.retain(|other| other.id != session.id);
        let mut state = session.state();
        state.code = None;
        if state.visible {
            state.view.phase = match result {
                Ok(()) => "success".to_owned(),
                Err(_) if state.committed => "unconfirmed".to_owned(),
                Err(failure) => failure.status,
            };
            if shared.results.len() == RESULTS {
                shared.results.pop_front();
            }
            shared.results.push_back(state.view.clone());
        }
        drop(state);
        drop(shared);
        self.context.changed();
    }

    fn set_phase(&self, session: &Session, phase: &str) {
        session.state().view.phase = phase.to_owned();
        self.context.changed();
    }

    /// Wait for the user. The other device can only end the session in the meantime.
    fn choose(
        &self,
        session: &Session,
        channel: &mut Channel,
        phase: &str,
    ) -> Result<Decision, Failure> {
        {
            let mut state = session.state();
            state.deciding = true;
            state.decision = None;
        }
        self.set_phase(session, phase);
        let result = loop {
            if let Err(failure) = session.check() {
                break Err(failure);
            }
            if let Some(decision) = session.state().decision.take() {
                break Ok(decision);
            }
            match channel.poll() {
                Ok(None) => {}
                Ok(Some(_)) => break Err(Failure::verification()),
                Err(failure) => break Err(failure),
            }
        };
        session.state().deciding = false;
        result
    }

    /// Answer the question that a session asks.
    pub fn act(&self, id: &str, action: &str, code: Option<&str>) -> Result<(), String> {
        let session = self.find(id).ok_or(UNAVAILABLE)?;
        let mut state = session.state();
        if !state.visible || session.check().is_err() {
            return Err(UNAVAILABLE.to_owned());
        }
        if action == "cancel" && state.view.phase != "finalizing" {
            session.cancelled.store(true, Ordering::Relaxed);
            return Ok(());
        }
        let decision = match (state.view.phase.as_str(), action, code) {
            ("request", "accept", _) => Decision::Accept,
            ("request" | "confirm", "decline", _) => Decision::Decline,
            ("confirm", "confirm", _) => Decision::Confirm,
            ("code", "submit", Some(code)) if session.role == Role::Initiator => {
                if code.len() != 8 || !code.bytes().all(|byte| byte.is_ascii_digit()) {
                    return Err("Enter the eight digits that the other device shows.".to_owned());
                }
                Decision::Code(Zeroizing::new(code.to_owned()))
            }
            _ => return Err(UNAVAILABLE.to_owned()),
        };
        if !state.deciding || state.decision.is_some() {
            return Err(UNAVAILABLE.to_owned());
        }
        state.decision = Some(decision);
        Ok(())
    }

    /// The code that the user enters on the other device. It is not part of the snapshot.
    pub fn code(&self, id: &str) -> Result<String, String> {
        let session = self.find(id).ok_or(UNAVAILABLE)?;
        session.check().map_err(|_| UNAVAILABLE)?;
        let state = session.state();
        match &state.code {
            Some(code) if state.view.phase == "code" => Ok(code.to_string()),
            _ => Err(UNAVAILABLE.to_owned()),
        }
    }

    pub fn dismiss(&self, id: &str) {
        self.shared().results.retain(|result| result.id != id);
        self.context.changed();
    }

    fn find(&self, id: &str) -> Option<Arc<Session>> {
        self.shared().sessions.iter().find(|session| session.id == id).cloned()
    }

    pub fn is_active(&self) -> bool {
        let sessions = self.shared().sessions.clone();
        sessions.iter().any(|session| session.state().visible)
    }

    /// Whether the trust in a device is being saved right now.
    pub fn is_committing(&self, fingerprint: &str) -> bool {
        let sessions = self.shared().sessions.clone();
        sessions.iter().any(|session| {
            let state = session.state();
            state.view.fingerprint == fingerprint && state.view.phase == "finalizing"
        })
    }

    pub fn snapshot(&self) -> Snapshot {
        let (sessions, results) = {
            let shared = self.shared();
            (shared.sessions.clone(), shared.results.iter().cloned().collect())
        };
        Snapshot {
            sessions: sessions
                .iter()
                .map(|session| session.state())
                .filter(|state| state.visible)
                .map(|state| state.view.clone())
                .collect(),
            results,
        }
    }

    /// Connect to the first address where the expected device proves its identity.
    fn reach(
        &self,
        session: &Session,
        addresses: &[Ipv4Addr],
        connection: &mut Option<Channel>,
    ) -> Result<(PublicIdentity, [u8; 32]), Failure> {
        let mut failure = Failure::new("connection_failed");
        for (index, address) in addresses.iter().enumerate() {
            session.check()?;
            let last = index + 1 == addresses.len();
            let time = if last { HANDSHAKE_TIME } else { ADDRESS_TIME };
            match self.greet(session, *address, time, connection) {
                Ok(greeted) => {
                    session.state().address = (*address).into();
                    return Ok(greeted);
                }
                // An address that does not answer says less than any other failure.
                Err(other) if failure.status == "connection_failed" => failure = other,
                Err(_) => {}
            }
        }
        Err(failure)
    }

    fn greet(
        &self,
        session: &Session,
        address: Ipv4Addr,
        time: Duration,
        connection: &mut Option<Channel>,
    ) -> Result<(PublicIdentity, [u8; 32]), Failure> {
        let deadline = Instant::now() + HANDSHAKE_TIME;
        let handshake = until(deadline, "connection_failed");
        let check = || session.check().and_then(|()| handshake());
        let stream = TcpStream::connect_timeout(
            &SocketAddr::from((address, self.remote_port)),
            time,
        )?;
        let channel = connection.insert(Channel::new(stream, Role::Initiator)?);
        let expected = session.state().view.fingerprint.clone();
        let nonce = hex(&random_bytes::<16>()?);
        let offer = hello(&self.public_identity(), &nonce, &expected);
        channel.send("hello", offer.clone())?;
        let frame = channel.receive(&["hello"], &check)?;
        let (peer, reply) = read_hello(&frame, &self.identity, Some(&expected))?;
        let binding = transcript(&offer, &reply);
        let proof = sign_proof(&self.identity, Role::Initiator.name(), &binding)?;
        channel.send("proof", json!({"signature": proof}))?;
        let frame = channel.receive(&["proof"], &check)?;
        check_proof(&frame, &peer.certificate_pem, Role::Receiver.name(), &binding)?;
        Ok((peer, binding))
    }

    fn initiate(
        &self,
        session: &Session,
        addresses: &[Ipv4Addr],
        connection: &mut Option<Channel>,
    ) -> Result<(), Failure> {
        let (peer, binding) = self.reach(session, addresses, connection)?;
        let channel = connection.as_mut().ok_or_else(|| Failure::new("connection_failed"))?;
        session.state().view.name.clone_from(&peer.name);
        self.set_phase(session, "waiting");

        let check = || session.check();
        channel.receive(&["accepted"], &check)?;
        let mut verified = false;
        for attempt in 1..=MAX_ATTEMPTS {
            let Decision::Code(code) = self.choose(session, channel, "code")? else {
                return Err(Failure::verification());
            };
            self.set_phase(session, "verifying");
            let context = attempt_context(&binding, attempt);
            if enter_code(channel, code.as_bytes(), context, &check)? {
                verified = true;
                break;
            }
            self.count_incorrect(session);
        }
        if !verified {
            return Err(Failure::new("incorrect_code"));
        }
        session.state().view.incorrect = false;
        self.require_confirmation(session, channel)?;
        self.set_phase(session, "waiting_confirmation");
        channel.send("confirmed", json!({}))?;
        channel.receive(&["prepared"], &check)?;

        self.set_phase(session, "finalizing");
        let staged = self.stage(session, peer)?;
        channel.send("prepared", json!({}))?;
        channel.receive(&["committed"], &check)?;
        self.activate(session, staged)?;
        channel.send("committed", json!({}))?;
        channel.receive(&["finished"], &check)?;
        self.confirm(session)
    }

    fn receive(&self, session: &Session, channel: &mut Channel) -> Result<(), Failure> {
        let handshake = until(Instant::now() + HANDSHAKE_TIME, "expired");
        let check = || session.check().and_then(|()| handshake());
        let own = self.public_identity();
        let frame = channel.receive(&["hello", "identify"], &check)?;
        if kind(&frame) == "identify" {
            // The answer is public like an announcement, but signed for this request.
            let nonce = from_hex::<16>(frame.get("nonce")).ok_or_else(Failure::verification)?;
            let binding = identity_binding(&hex(&nonce), &json!(own));
            let proof = sign_proof(&self.identity, "identify", &binding)?;
            channel.send("identity", json!({"identity": own, "signature": proof}))?;
            return Ok(());
        }
        let (peer, offer) = read_hello(&frame, &self.identity, None)?;
        let reply = hello(&own, &session.id, &peer.fingerprint);
        let binding = transcript(&offer, &reply);
        channel.send("hello", reply)?;
        let frame = channel.receive(&["proof"], &check)?;
        check_proof(&frame, &peer.certificate_pem, Role::Initiator.name(), &binding)?;
        self.require_unpaired(&peer.fingerprint, Some(&session.id))?;
        {
            let mut state = session.state();
            state.view.fingerprint.clone_from(&peer.fingerprint);
            state.view.name.clone_from(&peer.name);
        }
        let proof = sign_proof(&self.identity, Role::Receiver.name(), &binding)?;
        channel.send("proof", json!({"signature": proof}))?;

        let check = || session.check();
        session.state().visible = true;
        self.context.requested(&peer.name);
        let Decision::Accept = self.choose(session, channel, "request")? else {
            return Err(Failure::new("rejected"));
        };
        let code = random_code()?;
        session.state().code = Some(code.clone());
        self.set_phase(session, "code");
        channel.send("accepted", json!({}))?;
        let mut verified = false;
        for attempt in 1..=MAX_ATTEMPTS {
            let frame = channel.receive(&["ke1"], &check)?;
            let context = attempt_context(&binding, attempt);
            if check_code(channel, code.as_bytes(), context, &frame, &check)? {
                verified = true;
                break;
            }
            self.count_incorrect(session);
        }
        if !verified {
            return Err(Failure::new("incorrect_code"));
        }
        {
            let mut state = session.state();
            state.code = None;
            state.view.incorrect = false;
        }
        self.set_phase(session, "waiting_confirmation");
        channel.receive(&["confirmed"], &check)?;
        self.require_confirmation(session, channel)?;

        self.set_phase(session, "finalizing");
        let staged = self.stage(session, peer)?;
        channel.send("prepared", json!({}))?;
        channel.receive(&["prepared"], &check)?;
        self.activate(session, staged)?;
        channel.send("committed", json!({}))?;
        if let Err(failure) = channel.receive(&["committed"], &check) {
            if failure.remote && failure.status == "storage_failed" {
                self.roll_back(session)?;
            }
            return Err(failure);
        }
        channel.send("finished", json!({}))?;
        self.confirm(session)
    }

    fn count_incorrect(&self, session: &Session) {
        let mut state = session.state();
        state.view.incorrect = true;
        state.view.remaining -= 1;
        drop(state);
        self.context.changed();
    }

    fn require_confirmation(&self, session: &Session, channel: &mut Channel) -> Result<(), Failure> {
        match self.choose(session, channel, "confirm")? {
            Decision::Confirm => Ok(()),
            _ => Err(Failure::new("rejected")),
        }
    }

    fn stage(&self, session: &Session, peer: PublicIdentity) -> Result<Staged, Failure> {
        session.check()?;
        self.trust.stage(peer, &session.id).map_err(storage_failure)
    }

    fn activate(&self, session: &Session, staged: Staged) -> Result<(), Failure> {
        session.check()?;
        self.trust.activate(staged).map_err(storage_failure)?;
        let fingerprint = {
            let mut state = session.state();
            state.committed = true;
            state.view.fingerprint.clone()
        };
        self.context.trust_changed(&fingerprint, session.address());
        Ok(())
    }

    fn confirm(&self, session: &Session) -> Result<(), Failure> {
        let fingerprint = session.state().view.fingerprint.clone();
        self.trust.confirm(&fingerprint).map_err(storage_failure)?;
        self.context.trust_changed(&fingerprint, session.address());
        Ok(())
    }

    fn roll_back(&self, session: &Session) -> Result<(), Failure> {
        let fingerprint = {
            let mut state = session.state();
            state.committed = false;
            state.view.fingerprint.clone()
        };
        self.trust.remove(&fingerprint).map_err(storage_failure)?;
        self.context.trust_changed(&fingerprint, session.address());
        Ok(())
    }
}

fn storage_failure(error: io::Error) -> Failure {
    eprintln!("The trust store could not be changed: {error}");
    Failure::new("storage_failed")
}

/// All codes are equally likely.
fn random_code() -> io::Result<Zeroizing<String>> {
    const CODES: u32 = 100_000_000;
    loop {
        let number = u32::from_be_bytes(random_bytes()?);
        if number < CODES * (u32::MAX / CODES) {
            return Ok(Zeroizing::new(format!("{:08}", number % CODES)));
        }
    }
}

/// Returns whether the code is the one that the other device shows.
fn enter_code(
    channel: &mut Channel,
    code: &[u8],
    context: [u8; 32],
    check: &dyn Fn() -> Result<(), Failure>,
) -> Result<bool, Failure> {
    let (attempt, request) = ClientAttempt::start(code)?;
    channel.send("ke1", json!({"data": hex(&request)}))?;
    let frame = channel.receive(&["ke2"], check)?;
    let response = from_hex::<320>(frame.get("data")).ok_or_else(Failure::verification)?;
    let finished = attempt
        .finish(&context, &response)
        .map_err(|_| Failure::verification())?;
    let Some((finalization, key)) = finished else {
        channel.send("retry", json!({}))?;
        channel.receive(&["incorrect"], check)?;
        return Ok(false);
    };
    channel.send("ke3", json!({"data": hex(&finalization)}))?;
    channel.authenticate(key, context);
    channel.receive(&["verified"], check)?;
    Ok(true)
}

/// Returns whether the other device knows the code.
fn check_code(
    channel: &mut Channel,
    code: &[u8],
    context: [u8; 32],
    request: &channel::Frame,
    check: &dyn Fn() -> Result<(), Failure>,
) -> Result<bool, Failure> {
    let request = from_hex::<96>(request.get("data")).ok_or_else(Failure::verification)?;
    let (attempt, response) =
        ServerAttempt::start(code, &context, &request).map_err(|_| Failure::verification())?;
    channel.send("ke2", json!({"data": hex(&response)}))?;
    let frame = channel.receive(&["ke3", "retry"], check)?;
    if kind(&frame) == "retry" {
        channel.send("incorrect", json!({}))?;
        return Ok(false);
    }
    let finalization = from_hex::<64>(frame.get("data")).ok_or_else(Failure::verification)?;
    // A device that fails here has to start over with a new code.
    let key = attempt
        .finish(&finalization)
        .ok()
        .flatten()
        .ok_or_else(Failure::verification)?;
    channel.authenticate(key, context);
    channel.send("verified", json!({}))?;
    Ok(true)
}

/// Why the device at an address could not be identified.
#[derive(Debug, PartialEq, Eq)]
pub enum Unidentified {
    /// Nothing accepts pairing requests there.
    Unreachable,
    Busy,
    /// The device does not know this request or does not follow the protocol.
    Unsupported,
}

/// Ask the device at an address for its identity, which it proves with a signature. This
/// does not establish any trust.
pub fn identify(
    address: SocketAddr,
    cancelled: &dyn Fn() -> bool,
) -> Result<PublicIdentity, Unidentified> {
    let stream = TcpStream::connect_timeout(&address, HANDSHAKE_TIME)
        .map_err(|_| Unidentified::Unreachable)?;
    let deadline = Instant::now() + HANDSHAKE_TIME;
    let check = || {
        if cancelled() {
            return Err(Failure::new("cancelled"));
        }
        until(deadline, "connection_failed")()
    };
    let identified = (|| {
        let mut channel = Channel::new(stream, Role::Initiator)?;
        let nonce = hex(&random_bytes::<16>()?);
        channel.send("identify", json!({"version": VERSION, "nonce": nonce}))?;
        let frame = channel.receive(&["identity"], &check)?;
        let identity = frame.get("identity").cloned().unwrap_or(Value::Null);
        let public: PublicIdentity =
            serde_json::from_value(identity.clone()).map_err(|_| Failure::verification())?;
        let certificate =
            read_certificate(&public.certificate_pem).map_err(|_| Failure::verification())?;
        if !is_device_name(&public.name) || fingerprint(&certificate) != public.fingerprint {
            return Err(Failure::verification());
        }
        let binding = identity_binding(&nonce, &identity);
        check_proof(&frame, &public.certificate_pem, "identify", &binding)?;
        Ok(public)
    })();
    identified.map_err(|failure: Failure| match failure.status.as_str() {
        "busy" => Unidentified::Busy,
        "connection_failed" if !failure.remote => Unidentified::Unreachable,
        _ => Unidentified::Unsupported,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::tests::identity;

    struct Device {
        pairing: Arc<Pairing>,
        trust: Arc<TrustStore>,
        fingerprint: String,
        port: u16,
        running: Arc<AtomicBool>,
        _directory: tempfile::TempDir,
    }

    struct Named(&'static str);

    impl Context for Named {
        fn device_name(&self) -> String {
            self.0.to_owned()
        }
        fn changed(&self) {}
        fn trust_changed(&self, _: &str, _: IpAddr) {}
        fn requested(&self, _: &str) {}
    }

    impl Device {
        fn new(name: &'static str, remote_port: u16) -> Self {
            Self::at(name, remote_port, SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
        }

        fn at(name: &'static str, remote_port: u16, address: SocketAddr) -> Self {
            let directory = tempfile::tempdir().unwrap();
            let identity = Arc::new(identity());
            let trust = Arc::new(TrustStore::open(directory.path()).unwrap());
            let pairing = Pairing::new(
                Arc::clone(&identity),
                Arc::clone(&trust),
                Arc::new(Named(name)),
                remote_port,
            );
            let listener = TcpListener::bind(address).unwrap();
            let port = listener.local_addr().unwrap().port();
            let running = Arc::new(AtomicBool::new(true));
            thread::spawn({
                let (pairing, running) = (Arc::clone(&pairing), Arc::clone(&running));
                move || pairing.listen(&listener, &|| running.load(Ordering::Relaxed))
            });
            Self {
                pairing,
                trust,
                fingerprint: identity.fingerprint.clone(),
                port,
                running,
                _directory: directory,
            }
        }

        fn wait_for(&self, phase: &str) -> SessionView {
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                let snapshot = self.pairing.snapshot();
                let found = snapshot
                    .sessions
                    .iter()
                    .chain(&snapshot.results)
                    .find(|session| session.phase == phase);
                if let Some(session) = found {
                    return session.clone();
                }
                assert!(Instant::now() < deadline, "no {phase} in {snapshot:?}");
                thread::sleep(Duration::from_millis(5));
            }
        }

        fn act(&self, phase: &str, action: &str, code: Option<&str>) {
            let session = self.wait_for(phase);
            self.pairing.act(&session.id, action, code).unwrap();
        }
    }

    impl Drop for Device {
        fn drop(&mut self) {
            self.running.store(false, Ordering::Relaxed);
        }
    }

    fn devices() -> (Device, Device) {
        let receiver = Device::new("Desktop", 0);
        let initiator = Device::new("Phone", receiver.port);
        (initiator, receiver)
    }

    fn start(initiator: &Device, receiver: &Device) -> String {
        initiator
            .pairing
            .start("claimed name", &receiver.fingerprint, vec![Ipv4Addr::LOCALHOST])
            .unwrap();
        receiver.act("request", "accept", None);
        let session = receiver.wait_for("code");
        receiver.pairing.code(&session.id).unwrap()
    }

    #[test]
    fn two_devices_trust_each_other_after_both_users_confirm() {
        let (initiator, receiver) = devices();
        let code = start(&initiator, &receiver);
        let wrong = if code == "00000000" { "00000001" } else { "00000000" };
        initiator.act("code", "submit", Some(wrong));
        while !initiator.pairing.snapshot().sessions[0].incorrect {
            thread::sleep(Duration::from_millis(5));
        }
        initiator.act("code", "submit", Some(&code));
        initiator.act("confirm", "confirm", None);
        assert!(!initiator.trust.contains(&receiver.fingerprint));
        receiver.act("confirm", "confirm", None);

        initiator.wait_for("success");
        receiver.wait_for("success");
        let peer = initiator.trust.get(&receiver.fingerprint).unwrap();
        assert_eq!(peer.identity.name, "Desktop");
        assert!(!peer.pairing_unconfirmed);
        let peer = receiver.trust.get(&initiator.fingerprint).unwrap();
        assert_eq!(peer.identity.name, "Phone");

        let again = initiator
            .pairing
            .start("Desktop", &receiver.fingerprint, vec![Ipv4Addr::LOCALHOST]);
        assert!(again.unwrap_err().contains("already paired"));
    }

    #[test]
    fn only_the_expected_device_is_paired_at_several_addresses() {
        let (initiator, receiver) = devices();
        // Another device answers at the first address of the code.
        let other = Ipv4Addr::new(127, 0, 0, 2);
        let stranger = Device::at("Stranger", 0, SocketAddr::from((other, receiver.port)));
        let both = vec![other, Ipv4Addr::LOCALHOST];
        initiator.pairing.start("Desktop", &receiver.fingerprint, both).unwrap();
        receiver.act("request", "accept", None);
        let session = initiator.wait_for("code");
        assert_eq!(session.fingerprint, receiver.fingerprint);
        assert!(stranger.pairing.snapshot().sessions.is_empty());
        initiator.act("code", "cancel", None);
        receiver.wait_for("cancelled");
        initiator.wait_for("cancelled");

        // The expected device is at none of them.
        initiator.pairing.start("Desktop", &receiver.fingerprint, vec![other]).unwrap();
        initiator.wait_for("verification_failed");
        assert!(!initiator.trust.contains(&receiver.fingerprint));
        assert!(!initiator.trust.contains(&stranger.fingerprint));
    }

    #[test]
    fn no_trust_remains_without_the_code_or_the_consent() {
        let (initiator, receiver) = devices();
        let code = start(&initiator, &receiver);
        let wrong = if code == "00000000" { "00000001" } else { "00000000" };
        for remaining in [3, 2, 1] {
            loop {
                let session = initiator.wait_for("code");
                if session.remaining == remaining {
                    break;
                }
                thread::sleep(Duration::from_millis(5));
            }
            initiator.act("code", "submit", Some(wrong));
        }
        initiator.wait_for("incorrect_code");
        receiver.wait_for("incorrect_code");

        let code = start(&initiator, &receiver);
        initiator.act("code", "submit", Some(&code));
        initiator.act("confirm", "confirm", None);
        receiver.act("confirm", "decline", None);
        initiator.wait_for("rejected");
        assert!(initiator.trust.list().unwrap().is_empty());
        assert!(receiver.trust.list().unwrap().is_empty());
    }

    #[test]
    fn a_different_device_at_the_address_is_refused() {
        let (initiator, receiver) = devices();
        initiator
            .pairing
            .start("Desktop", &"a".repeat(64), vec![Ipv4Addr::LOCALHOST])
            .unwrap();
        initiator.wait_for("verification_failed");
        assert!(receiver.pairing.snapshot().sessions.is_empty());
    }

    #[test]
    fn an_address_leads_to_a_proven_identity() {
        let (_, receiver) = devices();
        let address = SocketAddr::from((Ipv4Addr::LOCALHOST, receiver.port));
        let identity = identify(address, &|| false).unwrap();
        assert_eq!(identity.fingerprint, receiver.fingerprint);
        assert_eq!(identity.name, "Desktop");
        // Too many requests of one address are refused.
        for _ in 1..REQUESTS_PER_SOURCE {
            identify(address, &|| false).unwrap();
        }
        assert_eq!(identify(address, &|| false), Err(Unidentified::Busy));
    }

    #[test]
    fn requests_are_limited_per_source_and_in_total() {
        let mut limit = RequestLimit::default();
        let source = |last: u8| IpAddr::from([192, 168, 1, last]);
        let now = Instant::now();
        for _ in 0..REQUESTS_PER_SOURCE {
            assert!(limit.allow(source(1), now));
        }
        assert!(!limit.allow(source(1), now));
        for last in 0..REQUESTS - REQUESTS_PER_SOURCE {
            assert!(limit.allow(source(last as u8 + 2), now));
        }
        assert!(!limit.allow(source(200), now));
        assert!(limit.allow(source(200), now + REQUEST_WINDOW));
    }
}
