//! ONYX Link: connection checks and speed tests between paired devices (`onyx-link/1`).
//!
//! 1. Both devices tell their version, their protocols and whether they are busy.
//! 2. The device that started the check measures how long small messages take.
//! 3. It can ask for a speed test. The other device limits its time and its data, and its
//!    user has to agree. Random data then travels in both directions, one after the
//!    other. The receiving side of each direction counts it and throws it away.
//!
//! The data uses the same encrypted connection as a transfer and follows the same
//! bandwidth limits. The result is therefore the speed of ONYX Transfer without any
//! storage, and neither that of the network hardware nor that of the internet.
//!
//! A message is a type byte, a `u32` length and its contents.
use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::admission::MAX_TRANSFERS;
use crate::approval;
use crate::bandwidth;
use crate::client;
use crate::events::{Direction, Event, emit};
use crate::host;
use crate::session::Session;
use crate::tls::{self, ClientTls, Peer, Refusal, ServerTls};
use crate::transfer::is_interruption;

const HELLO: u8 = 1;
const PING: u8 = 2;
const PONG: u8 = 3;
const TEST: u8 = 4;
const ANSWER: u8 = 5;
const DATA: u8 = 6;
const END: u8 = 7;
const RESULT: u8 = 8;

const HEADER: usize = 5;
const MAX_JSON: usize = 8192;
const CHUNK: usize = 64 * 1024;
const PINGS: usize = 12;
const MAX_PINGS: usize = 32;

/// What this device asks for, and the most that it lets another one use.
const TEST_SECONDS: u64 = 5;
const TEST_BYTES: u64 = 512 * 1024 * 1024;
const MAX_SECONDS: u64 = 10;
const MAX_BYTES: u64 = 1024 * 1024 * 1024;

const CHECK_TIME: Duration = Duration::from_secs(15);
const CONSENT_TIME: Duration = Duration::from_secs(45);
/// What a direction can take longer than its data, for buffers on a slow connection.
const GRACE: Duration = Duration::from_secs(20);
/// How long a device waits before it can ask for a test again.
const REST: Duration = Duration::from_secs(10);
const REST_AFTER_REFUSAL: Duration = Duration::from_secs(60);

const SAMPLE: Duration = Duration::from_millis(250);

/// What a device tells a paired one about itself.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Hello {
    pub app: String,
    pub platform: String,
    pub protocols: Vec<String>,
    pub active_transfers: u32,
    pub transfer_slots: u32,
    /// The bandwidth limits of the device in bytes per second.
    pub send_limit: Option<u64>,
    pub receive_limit: Option<u64>,
}

impl Hello {
    fn local(active_transfers: usize) -> Self {
        let [send_limit, receive_limit] = bandwidth::limits();
        let protocols = host::protocols();
        Self {
            app: host::app_version(),
            platform: std::env::consts::OS.to_owned(),
            protocols: protocols
                .iter()
                .map(|protocol| String::from_utf8_lossy(protocol).into_owned())
                .collect(),
            active_transfers: active_transfers as u32,
            transfer_slots: MAX_TRANSFERS as u32,
            send_limit,
            receive_limit,
        }
    }

    /// The texts appear in the window of this device, so they are kept short and plain.
    fn cleaned(mut self) -> Self {
        let clean = |text: &str| -> String {
            text.chars()
                .filter(|character| character.is_ascii_graphic() || *character == ' ')
                .take(48)
                .collect()
        };
        self.app = clean(&self.app);
        self.platform = clean(&self.platform);
        self.protocols.truncate(16);
        for protocol in &mut self.protocols {
            *protocol = clean(protocol);
        }
        self
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
struct Test {
    seconds: u64,
    max_bytes: u64,
}

impl Test {
    fn limited(self) -> Self {
        Self {
            seconds: self.seconds.clamp(1, MAX_SECONDS),
            max_bytes: self.max_bytes.clamp(CHUNK as u64, MAX_BYTES),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Consent {
    Accepted,
    Declined,
    /// Nobody answered.
    Expired,
    /// A transfer or another test is active.
    Busy,
    /// The last test ended only a moment ago.
    TooSoon,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
struct Answer {
    consent: Consent,
    test: Test,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Measurement {
    pub bytes: u64,
    pub ms: f64,
    /// Bytes per second.
    pub average_bps: f64,
    pub peak_bps: f64,
    /// How even the speed was, from 0 to 100. Nothing if the test was too short.
    pub stability: Option<f64>,
    /// The speed in every quarter of a second.
    pub samples: Vec<f64>,
}

/// Counts data in intervals of a fixed length. The time begins with the first data.
struct Meter {
    started: Option<Instant>,
    last: Instant,
    bytes: u64,
    /// Bytes in each interval.
    samples: Vec<u64>,
}

impl Meter {
    fn new() -> Self {
        Self {
            started: None,
            last: Instant::now(),
            bytes: 0,
            samples: Vec::new(),
        }
    }

    /// Returns whether another interval has ended.
    fn add(&mut self, bytes: usize, now: Instant) -> bool {
        let started = *self.started.get_or_insert(now);
        self.last = now;
        self.bytes += bytes as u64;
        let index = (now.duration_since(started).as_nanos() / SAMPLE.as_nanos()) as usize;
        // A direction ends long before this, whatever the other device does.
        let limit = ((Duration::from_secs(MAX_SECONDS) + GRACE).as_millis() / SAMPLE.as_millis()) as usize;
        let index = index.min(limit);
        let ended = index >= self.samples.len() && !self.samples.is_empty();
        if index >= self.samples.len() {
            self.samples.resize(index + 1, 0);
        }
        self.samples[index] += bytes as u64;
        ended
    }

    fn elapsed(&self) -> Duration {
        self.started
            .map_or(Duration::ZERO, |started| self.last.duration_since(started))
    }

    /// The speed of the last complete interval.
    fn current_bps(&self) -> f64 {
        match self.samples[..] {
            [.., previous, _] => previous as f64 / SAMPLE.as_secs_f64(),
            _ => 0.0,
        }
    }

    fn finish(&self) -> Measurement {
        let seconds = self.elapsed().as_secs_f64();
        let average_bps = if seconds > 0.0 { self.bytes as f64 / seconds } else { 0.0 };
        // The last interval usually ends early.
        let complete = &self.samples[..self.samples.len().saturating_sub(1)];
        let samples: Vec<_> = complete
            .iter()
            .map(|bytes| *bytes as f64 / SAMPLE.as_secs_f64())
            .collect();
        // Two intervals together are less sensitive to the timing of single buffers.
        let peak_bps = samples
            .windows(2)
            .map(|pair| (pair[0] + pair[1]) / 2.0)
            .fold(average_bps, f64::max);
        // A connection takes a moment to reach its speed.
        let steady = samples.get(2..).unwrap_or_default();
        let stability = (steady.len() >= 4).then(|| {
            let mean = steady.iter().sum::<f64>() / steady.len() as f64;
            let variance = steady.iter().map(|speed| (speed - mean).powi(2)).sum::<f64>()
                / steady.len() as f64;
            if mean == 0.0 { 0.0 } else { (100.0 * (1.0 - variance.sqrt() / mean)).clamp(0.0, 100.0) }
        });
        Measurement {
            bytes: self.bytes,
            ms: (seconds * 1e5).round() / 100.0,
            average_bps,
            peak_bps,
            stability,
            samples,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct Latency {
    pub median_ms: f64,
    pub min_ms: f64,
    pub max_ms: f64,
    /// The average difference between two answers in a row.
    pub jitter_ms: f64,
    pub samples: usize,
}

impl Latency {
    fn of(times: &[f64]) -> Option<Self> {
        let mut sorted = times.to_vec();
        sorted.sort_by(f64::total_cmp);
        let (min, max) = (*sorted.first()?, *sorted.last()?);
        let changes: Vec<_> = times.windows(2).map(|pair| (pair[1] - pair[0]).abs()).collect();
        Some(Self {
            median_ms: sorted[sorted.len() / 2],
            min_ms: min,
            max_ms: max,
            jitter_ms: changes.iter().sum::<f64>() / changes.len().max(1) as f64,
            samples: times.len(),
        })
    }
}

/// Everything known about one check. The app shows the last one that it got.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Report {
    pub session_id: u64,
    /// `connecting`, `connected`, `waiting`, `upload`, `download` or `finished`.
    pub stage: &'static str,
    /// Why the check or the test ended without a result.
    pub problem: Option<Problem>,
    pub address: String,
    pub local_address: Option<String>,
    /// The time for the connection and the secure handshake.
    pub connect_ms: Option<f64>,
    pub negotiated: Option<String>,
    pub remote: Option<Hello>,
    pub latency: Option<Latency>,
    /// Whether a speed test was part of the check.
    pub tested: bool,
    pub test_seconds: Option<u64>,
    pub upload: Option<Measurement>,
    pub download: Option<Measurement>,
    pub current_bps: f64,
}

/// A code for the app and a text for the user.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Problem {
    pub code: &'static str,
    pub message: String,
}

impl Problem {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self { code, message: message.into() }
    }

    fn connecting(error: &io::Error) -> Self {
        use io::ErrorKind;
        let code = match client::cause(error) {
            ErrorKind::ConnectionRefused => "refused",
            ErrorKind::TimedOut => "timeout",
            ErrorKind::HostUnreachable | ErrorKind::NetworkUnreachable => "unreachable",
            ErrorKind::PermissionDenied => "not_allowed",
            _ => "connection",
        };
        Self::new(code, error.to_string())
    }

    fn handshake(error: io::Error) -> Self {
        let code = match tls::refusal(&error) {
            Some(Refusal::Clock) => "clock",
            Some(Refusal::NotTrusted) => "not_trusted",
            Some(Refusal::OtherIdentity) => "identity",
            Some(Refusal::NoCommonProtocol) => "incompatible",
            Some(Refusal::NotOnyx) => "not_onyx",
            None if is_interruption(&error) => {
                return Self::new(
                    "closed",
                    "The other device ended the connection before the check was complete.",
                );
            }
            None => "secure_connection",
        };
        Self::new(code, tls::explain(error).to_string())
    }
}

impl Report {
    fn publish(&self) {
        emit(Event::LinkReport { report: self });
    }

    fn enter(&mut self, stage: &'static str) {
        self.stage = stage;
        self.current_bps = 0.0;
        self.publish();
    }
}

/// Random data cannot be compressed on its way or by a storage device.
pub fn random_block(size: usize) -> io::Result<Vec<u8>> {
    let mut data = vec![0; size];
    tls::tls_provider()
        .secure_random
        .fill(&mut data)
        .map_err(|_| io::Error::other("Could not generate test data"))?;
    Ok(data)
}

fn send(stream: &mut impl Write, kind: u8, contents: &[u8]) -> io::Result<()> {
    let mut message = Vec::with_capacity(HEADER + contents.len());
    message.push(kind);
    message.extend((contents.len() as u32).to_be_bytes());
    message.extend(contents);
    stream.write_all(&message)?;
    stream.flush()
}

fn send_json(stream: &mut impl Write, kind: u8, value: &impl Serialize) -> io::Result<()> {
    send(stream, kind, &serde_json::to_vec(value)?)
}

fn unexpected() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "Unexpected message during a connection check")
}

/// Read the next message into the buffer, whose size is the limit. Returns nothing if the
/// connection was closed between two messages.
fn receive<'a>(
    stream: &mut impl Read,
    buffer: &'a mut [u8],
) -> io::Result<Option<(u8, &'a mut [u8])>> {
    let mut header = [0; HEADER];
    let mut filled = 0;
    while filled < HEADER {
        match stream.read(&mut header[filled..]) {
            Ok(0) if filled == 0 => return Ok(None),
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(bytes) => filled += bytes,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            // Not every device says goodbye.
            Err(error) if filled == 0 && error.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
            Err(error) => return Err(error),
        }
    }
    let length = u32::from_be_bytes([header[1], header[2], header[3], header[4]]) as usize;
    let contents = buffer.get_mut(..length).ok_or_else(unexpected)?;
    stream.read_exact(contents)?;
    Ok(Some((header[0], contents)))
}

fn expect_json<T: DeserializeOwned>(stream: &mut impl Read, kind: u8) -> io::Result<T> {
    let mut buffer = vec![0; MAX_JSON];
    match receive(stream, &mut buffer)? {
        Some((found, contents)) if found == kind => {
            serde_json::from_slice(contents).map_err(|_| unexpected())
        }
        Some(_) => Err(unexpected()),
        None => Err(io::ErrorKind::UnexpectedEof.into()),
    }
}

/// Send random data until the time or the amount is over.
fn send_data(
    stream: &mut impl Write,
    test: Test,
    mut progress: impl FnMut(&Meter) -> io::Result<()>,
) -> io::Result<()> {
    let mut message = vec![DATA];
    message.extend((CHUNK as u32).to_be_bytes());
    message.extend(random_block(CHUNK)?);
    let mut meter = Meter::new();
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(test.seconds)
        && meter.bytes + CHUNK as u64 <= test.max_bytes
    {
        stream.write_all(&message)?;
        if meter.add(CHUNK, Instant::now()) {
            progress(&meter)?;
        }
    }
    send(stream, END, &[])
}

/// Count data until its end. A device that sends more than agreed is cut off.
fn receive_data(
    stream: &mut impl Read,
    test: Test,
    mut progress: impl FnMut(&Meter) -> io::Result<()>,
) -> io::Result<Measurement> {
    let mut meter = Meter::new();
    let mut buffer = vec![0; CHUNK];
    loop {
        match receive(stream, &mut buffer)?.ok_or(io::ErrorKind::UnexpectedEof)? {
            (DATA, contents) if meter.bytes + contents.len() as u64 <= test.max_bytes => {
                if meter.add(contents.len(), Instant::now()) {
                    progress(&meter)?;
                }
            }
            (END, _) => return Ok(meter.finish()),
            _ => return Err(unexpected()),
        }
    }
}

/// Check the connection to a paired device, with a speed test if wanted. Every step is
/// reported to the app. An error only means that this device could not begin.
pub fn check(address: &str, peer: &Peer, tested: bool) -> io::Result<Report> {
    let mut report = Report {
        address: address.to_owned(),
        tested,
        ..Report::default()
    };
    report.enter("connecting");
    if let Err(problem) = run(address, peer, &mut report) {
        report.problem = Some(problem);
    }
    report.session_id = 0;
    report.enter("finished");
    Ok(report)
}

fn run(address: &str, peer: &Peer, report: &mut Report) -> Result<(), Problem> {
    let start = Instant::now();
    let mut socket = client::open(address).map_err(|error| Problem::connecting(&error))?;
    let session = Session::register(&mut socket, Direction::Send)
        .map_err(|error| Problem::new("connection", error.to_string()))?;
    report.session_id = session.id;
    // From now on the app can cancel the check.
    report.publish();
    socket.set_deadline(Some(Instant::now() + CHECK_TIME));
    if let Ok(peer) = socket.peer_addr() {
        report.address = peer.to_string();
    }
    report.local_address = socket.local_addr().ok().map(|address| address.ip().to_string());
    let cancelled = |session: &Session| Problem::new(
        if session.finish() { "cancelled" } else { "closed" },
        "The check was cancelled.",
    );
    let connected = tls::connect(socket, &[tls::LINK_ALPN], peer);
    let mut stream = match connected {
        Ok(stream) => stream,
        Err(_) if session.check().is_err() => return Err(cancelled(&session)),
        Err(error) => return Err(Problem::handshake(error)),
    };
    report.connect_ms = Some(elapsed_ms(start));
    let negotiated = stream.conn.alpn_protocol().unwrap_or_default();
    report.negotiated = Some(String::from_utf8_lossy(negotiated).into_owned());
    if negotiated != tls::LINK_ALPN {
        return Err(Problem::new(
            "older_version",
            "The devices are connected securely, but the other one has an older version without connection checks.",
        ));
    }
    match talk(&mut stream, report) {
        Ok(None) => Ok(()),
        Ok(Some(problem)) => Err(problem),
        Err(_) if session.check().is_err() => Err(cancelled(&session)),
        Err(error) if is_interruption(&error) => Err(Problem::new(
            "closed",
            "The other device ended the connection before the check was complete.",
        )),
        Err(error) => Err(Problem::new("connection", error.to_string())),
    }
}

fn elapsed_ms(start: Instant) -> f64 {
    (start.elapsed().as_secs_f64() * 1e5).round() / 100.0
}

fn talk(stream: &mut ClientTls, report: &mut Report) -> io::Result<Option<Problem>> {
    send_json(stream, HELLO, &Hello::local(0))?;
    let hello: Hello = expect_json(stream, HELLO)?;
    report.remote = Some(hello.cleaned());

    let mut times = Vec::with_capacity(PINGS);
    let mut buffer = [0; 8];
    for number in 0..PINGS as u64 {
        let start = Instant::now();
        send(stream, PING, &number.to_be_bytes())?;
        match receive(stream, &mut buffer)? {
            Some((PONG, contents)) if *contents == number.to_be_bytes() => {}
            Some(_) => return Err(unexpected()),
            None => return Err(io::ErrorKind::UnexpectedEof.into()),
        }
        times.push(elapsed_ms(start));
    }
    // The first answer also wakes sleeping radios and threads.
    report.latency = Latency::of(&times[1..]);
    report.enter("connected");
    if !report.tested {
        return Ok(None);
    }

    let wanted = Test { seconds: TEST_SECONDS, max_bytes: TEST_BYTES };
    report.enter("waiting");
    stream.sock.replace_read_timeout(CONSENT_TIME + CHECK_TIME);
    stream.sock.set_deadline(Some(Instant::now() + CONSENT_TIME + CHECK_TIME));
    send_json(stream, TEST, &wanted)?;
    let answer: Answer = expect_json(stream, ANSWER)?;
    let problem = match answer.consent {
        Consent::Accepted => None,
        Consent::Declined => Some(Problem::new(
            "declined",
            "The other device declined the speed test.",
        )),
        Consent::Expired => Some(Problem::new(
            "expired",
            "Nobody confirmed the speed test on the other device in time.",
        )),
        Consent::Busy => Some(Problem::new(
            "busy",
            "The other device is transferring files. Run the speed test when it has finished.",
        )),
        Consent::TooSoon => Some(Problem::new(
            "too_soon",
            "The other device needs a short break between two speed tests. Try again in a minute.",
        )),
    };
    if problem.is_some() {
        return Ok(problem);
    }
    // The other device can only lower the limits.
    let test = Test {
        seconds: answer.test.seconds.min(wanted.seconds),
        max_bytes: answer.test.max_bytes.min(wanted.max_bytes),
    }
    .limited();
    report.test_seconds = Some(test.seconds);
    let time = Duration::from_secs(test.seconds) + GRACE;

    stream.sock.enlarge_send_buffer();
    stream.sock.replace_read_timeout(GRACE);
    stream.sock.set_deadline(Some(Instant::now() + time));
    report.enter("upload");
    let live = |report: &mut Report, meter: &Meter| {
        report.current_bps = meter.current_bps();
        report.publish();
        Ok(())
    };
    send_data(stream, test, |meter| live(report, meter))?;
    report.upload = Some(checked(expect_json(stream, RESULT)?)?);

    stream.sock.set_direction(Direction::Receive);
    stream.sock.set_deadline(Some(Instant::now() + time));
    report.enter("download");
    report.download = Some(receive_data(stream, test, |meter| live(report, meter))?);
    Ok(None)
}

/// Another device has counted this. It must at least be a possible result.
fn checked(result: Measurement) -> io::Result<Measurement> {
    let numbers = [result.ms, result.average_bps, result.peak_bps];
    let possible = |number: &f64| number.is_finite() && *number >= 0.0;
    let stability = result.stability.unwrap_or(0.0);
    if result.bytes > TEST_BYTES
        || result.samples.len() > 256
        || !numbers.iter().chain(&result.samples).all(possible)
        || !(0.0..=100.0).contains(&stability)
    {
        return Err(unexpected());
    }
    Ok(result)
}

/// Whether a test is running or waits for the user.
static TESTING: AtomicBool = AtomicBool::new(false);
/// When a device can ask for the next test.
static RESTING: LazyLock<Mutex<HashMap<String, Instant>>> = LazyLock::new(Mutex::default);

struct Testing;

impl Testing {
    fn begin() -> Option<Self> {
        (!TESTING.swap(true, Ordering::AcqRel)).then_some(Self)
    }
}

impl Drop for Testing {
    fn drop(&mut self) {
        TESTING.store(false, Ordering::Release);
    }
}

fn is_resting(peer: &str) -> bool {
    let mut resting = RESTING.lock().unwrap_or_else(PoisonError::into_inner);
    let now = Instant::now();
    resting.retain(|_, end| *end > now);
    resting.contains_key(peer)
}

fn rest(peer: &str, time: Duration) {
    let mut resting = RESTING.lock().unwrap_or_else(PoisonError::into_inner);
    resting.insert(peer.to_owned(), Instant::now() + time);
}

/// Answer a paired device that checks its connection. `active_transfers` counts those that
/// this receiver works on.
pub fn serve(
    mut stream: ServerTls,
    peer_id: &str,
    active_transfers: &dyn Fn() -> usize,
) -> io::Result<()> {
    stream.sock.set_deadline(Some(Instant::now() + CHECK_TIME));
    let session = Session::register(&mut stream.sock, Direction::Receive)?;
    expect_json::<Hello>(&mut stream, HELLO)?;
    send_json(&mut stream, HELLO, &Hello::local(active_transfers()))?;

    let mut buffer = [0; 256];
    for _ in 0..=MAX_PINGS {
        let test = match receive(&mut stream, &mut buffer)? {
            None => return Ok(()),
            Some((PING, contents)) if contents.len() == 8 => {
                send(&mut stream, PONG, contents)?;
                continue;
            }
            Some((TEST, contents)) => {
                serde_json::from_slice::<Test>(contents).map_err(|_| unexpected())?.limited()
            }
            Some(_) => return Err(unexpected()),
        };
        return serve_test(&mut stream, &session, peer_id, test, active_transfers);
    }
    Err(unexpected())
}

fn serve_test(
    stream: &mut ServerTls,
    session: &Session,
    peer_id: &str,
    test: Test,
    active_transfers: &dyn Fn() -> usize,
) -> io::Result<()> {
    let refuse = |stream: &mut ServerTls, consent| send_json(stream, ANSWER, &Answer { consent, test });
    if is_resting(peer_id) {
        return refuse(stream, Consent::TooSoon);
    }
    let testing = Testing::begin();
    if testing.is_none() || active_transfers() != 0 {
        return refuse(stream, Consent::Busy);
    }
    stream.sock.set_deadline(Some(Instant::now() + CONSENT_TIME + CHECK_TIME));
    let decision = approval::ask(session, stream, CONSENT_TIME, |request_id, _| {
        emit(Event::LinkRequest {
            request_id,
            session_id: session.id,
            peer_id,
            seconds: test.seconds,
            max_bytes: test.max_bytes,
        });
        false
    })
    .inspect_err(|_| rest(peer_id, REST))?;
    let consent = match decision {
        // A transfer can have started while the user was deciding.
        Some(decision) if decision.accept && active_transfers() == 0 => Consent::Accepted,
        Some(decision) if decision.accept || decision.busy => Consent::Busy,
        Some(_) => Consent::Declined,
        None => Consent::Expired,
    };
    if consent != Consent::Accepted {
        if consent != Consent::Busy {
            rest(peer_id, REST_AFTER_REFUSAL);
        }
        return refuse(stream, consent);
    }
    send_json(stream, ANSWER, &Answer { consent, test })?;

    let serving = |active| {
        emit(Event::LinkServing {
            session_id: session.id,
            peer_id,
            active,
        });
    };
    serving(true);
    let time = Duration::from_secs(test.seconds) + GRACE;
    let result = (|| {
        stream.sock.replace_read_timeout(GRACE);
        stream.sock.set_deadline(Some(Instant::now() + time));
        let received = receive_data(stream, test, |_| session.check())?;
        send_json(stream, RESULT, &received)?;
        stream.sock.enlarge_send_buffer();
        stream.sock.set_direction(Direction::Send);
        stream.sock.set_deadline(Some(Instant::now() + time));
        send_data(stream, test, |_| session.check())?;
        // The other device closes the connection when it has counted everything.
        match receive(stream, &mut [0; 8])? {
            None => Ok(()),
            Some(_) => Err(unexpected()),
        }
    })();
    session.finish();
    rest(peer_id, REST);
    serving(false);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_meter_reports_what_was_counted() {
        let start = Instant::now();
        let mut meter = Meter::new();
        // 2 seconds with 1000 bytes in every quarter, and twice as many in one half.
        for step in 0..=80_u32 {
            let bytes = if (40..60).contains(&step) { 200 } else { 100 };
            meter.add(bytes, start + Duration::from_millis(25) * step);
        }
        let result = meter.finish();
        assert_eq!(result.bytes, 81 * 100 + 20 * 100);
        assert_eq!(result.ms, 2000.0);
        assert!((result.average_bps - 5050.0).abs() < 0.1);
        assert_eq!(result.samples, [4000.0, 4000.0, 4000.0, 4000.0, 8000.0, 8000.0, 4000.0, 4000.0]);
        assert_eq!(result.peak_bps, 8000.0);
        let stability = result.stability.unwrap();
        assert!((60.0..70.0).contains(&stability), "{stability}");

        let mut even = Meter::new();
        for step in 0..200 {
            even.add(10, start + Duration::from_millis(10) * step);
        }
        assert_eq!(even.finish().stability, Some(100.0));
        // Nothing is made up without data.
        let empty = Meter::new().finish();
        assert_eq!((empty.average_bps, empty.peak_bps, empty.stability), (0.0, 0.0, None));
    }

    #[test]
    fn latency_uses_the_middle_and_the_differences() {
        let latency = Latency::of(&[2.0, 4.0, 3.0, 40.0, 3.0]).unwrap();
        assert_eq!((latency.median_ms, latency.min_ms, latency.max_ms), (3.0, 2.0, 40.0));
        assert_eq!(latency.jitter_ms, (2.0 + 1.0 + 37.0 + 37.0) / 4.0);
        assert_eq!(Latency::of(&[]), None);
    }

    #[test]
    fn data_ends_at_its_limits() {
        let test = Test { seconds: 5, max_bytes: 3 * CHUNK as u64 + 10 }.limited();
        let mut data = Vec::new();
        send_data(&mut data, test, |_| Ok(())).unwrap();
        assert_eq!(data.len(), 3 * (HEADER + CHUNK) + HEADER);
        let result = receive_data(&mut &data[..], test, |_| Ok(())).unwrap();
        assert_eq!(result.bytes, 3 * CHUNK as u64);
        // The other side cannot send more than was agreed.
        let less = Test { seconds: 5, max_bytes: 2 * CHUNK as u64 };
        assert!(receive_data(&mut &data[..], less, |_| Ok(())).is_err());
        assert!(receive_data(&mut &data[..100], test, |_| Ok(())).is_err());

        let unlimited = Test { seconds: u64::MAX, max_bytes: u64::MAX }.limited();
        assert_eq!((unlimited.seconds, unlimited.max_bytes), (MAX_SECONDS, MAX_BYTES));
    }

    #[test]
    fn messages_are_limited_and_cleaned() {
        let mut message = Vec::new();
        send(&mut message, PING, &[1; 8]).unwrap();
        let mut buffer = [0; 8];
        assert_eq!(receive(&mut &message[..], &mut buffer).unwrap().unwrap().0, PING);
        assert!(receive(&mut &message[..], &mut buffer[..7]).is_err());
        assert!(receive(&mut &message[..3], &mut buffer).is_err());
        assert!(receive(&mut &[][..], &mut buffer).unwrap().is_none());

        let hello = Hello {
            app: format!("1.0\u{202e}\n{}", "x".repeat(100)),
            protocols: vec!["onyx/1".to_owned(); 40],
            ..Hello::default()
        }
        .cleaned();
        assert_eq!(hello.app.len(), 48);
        assert!(hello.app.starts_with("1.0x"));
        assert_eq!(hello.protocols.len(), 16);
        let impossible = Measurement { average_bps: -1.0, ..Measurement::default() };
        assert!(checked(impossible).is_err());
    }

    #[test]
    fn a_device_rests_between_two_tests() {
        assert!(!is_resting("resting-peer"));
        rest("resting-peer", Duration::from_millis(30));
        assert!(is_resting("resting-peer") && !is_resting("another-peer"));
        std::thread::sleep(Duration::from_millis(40));
        assert!(!is_resting("resting-peer"));

        let first = Testing::begin().unwrap();
        assert!(Testing::begin().is_none());
        drop(first);
        assert!(Testing::begin().is_some());
    }
}
