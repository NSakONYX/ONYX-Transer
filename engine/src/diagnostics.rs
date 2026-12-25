//! Optional timing of one transfer, enabled with ONYX_DIAGNOSTICS=1.
//! The table of a transfer has a fixed size and belongs to the threads working
//! on it. The only output is one event when the transfer ends.
use std::cell::RefCell;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde::Serialize;

use crate::events::{Event, TransferInfo, emit};
use crate::session::Transport;
use crate::tcp_info::TcpInfo;

static ENABLED: LazyLock<bool> =
    LazyLock::new(|| std::env::var("ONYX_DIAGNOSTICS").is_ok_and(|value| value == "1"));

thread_local! {
    static CURRENT: RefCell<Option<Shared>> = const { RefCell::new(None) };
}

pub type Shared = Arc<Mutex<Table>>;

#[derive(Clone, Copy)]
pub enum Stage {
    /// Reading or writing through TLS. Includes the five stages below.
    TlsRead,
    TlsWrite,
    /// Waiting until the socket is ready.
    NetworkReadWait,
    NetworkWriteWait,
    SocketRead,
    SocketWrite,
    /// Waiting for the bandwidth limit.
    LimitWait,
    DiskRead,
    DiskWrite,
    /// A whole checkpoint. Includes its data synchronization. Those made while
    /// copying run beside the other stages.
    Checkpoint,
    DataSync,
    /// Copying had to wait for the previous checkpoint.
    CheckpointWait,
    Hash,
}

const STAGES: usize = Stage::Hash as usize + 1;

#[derive(Clone, Copy)]
enum Phase {
    Prepare,
    Copy,
    Finish,
}

const PHASES: usize = Phase::Finish as usize + 1;

#[derive(Clone, Copy, Default)]
struct Total {
    count: u64,
    time: Duration,
    longest: Duration,
}

pub struct Table {
    phase: Phase,
    entered: Instant,
    elapsed: [Duration; PHASES],
    totals: [[Total; STAGES]; PHASES],
    tcp_before: Option<TcpInfo>,
    tcp: Option<TcpInfo>,
}

impl Table {
    fn enter(&mut self, phase: Phase) {
        let now = Instant::now();
        self.elapsed[self.phase as usize] += now - self.entered;
        self.entered = now;
        self.phase = phase;
    }

    fn report(&self, phase: Phase) -> PhaseReport {
        let totals = &self.totals[phase as usize];
        let stage = |stage: Stage| {
            let total = totals[stage as usize];
            (total.count != 0).then(|| StageReport {
                count: total.count,
                ms: milliseconds(total.time),
                longest_ms: milliseconds(total.longest),
            })
        };
        let time = |stages: &[Stage]| {
            stages
                .iter()
                .map(|stage| totals[*stage as usize].time)
                .sum::<Duration>()
        };
        let tls = time(&[Stage::TlsRead, Stage::TlsWrite]);
        let socket = time(&[
            Stage::NetworkReadWait,
            Stage::NetworkWriteWait,
            Stage::SocketRead,
            Stage::SocketWrite,
            Stage::LimitWait,
        ]);
        PhaseReport {
            ms: milliseconds(self.elapsed[phase as usize]),
            network_read_wait: stage(Stage::NetworkReadWait),
            network_write_wait: stage(Stage::NetworkWriteWait),
            socket_read: stage(Stage::SocketRead),
            socket_write: stage(Stage::SocketWrite),
            limit_wait: stage(Stage::LimitWait),
            // What remains is record processing, encryption and buffer copies.
            tls_ms: (!tls.is_zero()).then(|| milliseconds(tls.saturating_sub(socket))),
            disk_read: stage(Stage::DiskRead),
            disk_write: stage(Stage::DiskWrite),
            checkpoint: stage(Stage::Checkpoint),
            data_sync: stage(Stage::DataSync),
            checkpoint_wait: stage(Stage::CheckpointWait),
            hash: stage(Stage::Hash),
        }
    }
}

fn milliseconds(duration: Duration) -> f64 {
    (duration.as_secs_f64() * 1e6).round() / 1e3
}

#[derive(Serialize)]
pub struct StageReport {
    count: u64,
    ms: f64,
    longest_ms: f64,
}

#[derive(Serialize)]
pub struct PhaseReport {
    ms: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    network_read_wait: Option<StageReport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    network_write_wait: Option<StageReport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    socket_read: Option<StageReport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    socket_write: Option<StageReport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    limit_wait: Option<StageReport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tls_ms: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    disk_read: Option<StageReport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    disk_write: Option<StageReport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    checkpoint: Option<StageReport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    data_sync: Option<StageReport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    checkpoint_wait: Option<StageReport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    hash: Option<StageReport>,
}

/// The table of this thread, for another thread that works on the transfer.
pub fn current() -> Option<Shared> {
    CURRENT.with_borrow(Clone::clone)
}

pub fn adopt(table: Option<Shared>) {
    CURRENT.set(table);
}

/// Measure an operation if this thread is recording a transfer.
pub fn timed<T>(stage: Stage, operation: impl FnOnce() -> T) -> T {
    if !*ENABLED {
        return operation();
    }
    let start = Instant::now();
    let result = operation();
    let time = start.elapsed();
    with_table(|table| {
        let total = &mut table.totals[table.phase as usize][stage as usize];
        total.count += 1;
        total.time += time;
        total.longest = total.longest.max(time);
    });
    result
}

fn with_table(change: impl FnOnce(&mut Table)) {
    CURRENT.with_borrow(|table| {
        if let Some(table) = table {
            change(&mut table.lock().unwrap_or_else(PoisonError::into_inner));
        }
    });
}

/// Separate the copying of file data from the work before and after it.
pub fn copy_started(transport: &Transport) {
    if *ENABLED {
        let tcp = transport.tcp_info();
        with_table(|table| {
            table.enter(Phase::Copy);
            table.tcp_before = tcp;
        });
    }
}

pub fn copy_finished(transport: &Transport) {
    if *ENABLED {
        let tcp = transport.tcp_info();
        with_table(|table| {
            table.enter(Phase::Finish);
            table.tcp = tcp
                .zip(table.tcp_before.take())
                .map(|(after, before)| after.since(&before, table.elapsed[Phase::Copy as usize]));
        });
    }
}

/// Records the transfer on this thread and reports it when dropped, whatever
/// the outcome was.
pub struct Recording<'a>(&'a TransferInfo);

impl<'a> Recording<'a> {
    pub fn start(info: &'a TransferInfo) -> Option<Self> {
        if !*ENABLED {
            return None;
        }
        CURRENT.set(Some(Arc::new(Mutex::new(Table {
            phase: Phase::Prepare,
            entered: Instant::now(),
            elapsed: Default::default(),
            totals: Default::default(),
            tcp_before: None,
            tcp: None,
        }))));
        Some(Self(info))
    }
}

impl Drop for Recording<'_> {
    fn drop(&mut self) {
        if let Some(table) = CURRENT.take() {
            let mut table = table.lock().unwrap_or_else(PoisonError::into_inner);
            let last = table.phase;
            table.enter(last);
            emit(Event::TransferDiagnostics {
                transfer: self.0,
                prepare: &table.report(Phase::Prepare),
                copy: &table.report(Phase::Copy),
                finish: &table.report(Phase::Finish),
                tcp: table.tcp.as_ref(),
            });
        }
    }
}
