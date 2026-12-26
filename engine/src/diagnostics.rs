//! Timing of one transfer.
//!
//! A transfer passes through steps, one after the other. While it copies data, reading,
//! writing, hashing and waiting for the network overlap, so those times are measured
//! separately and never add up to a whole. The table of a transfer has a fixed size and
//! belongs to the threads working on it. It is reported once, when the transfer ends.
//!
//! ONYX_DIAGNOSTICS=1 adds a second report with every single operation.
use std::cell::{Cell, RefCell};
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
    /// Steps that ended before their transfer had a table: listing a folder and waiting
    /// for the answer about several files.
    static EARLIER: Cell<[Duration; STEPS]> = const { Cell::new([Duration::ZERO; STEPS]) };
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

impl Stage {
    /// Whether the report for the user needs it. The others run for every record.
    fn is_basic(self) -> bool {
        !matches!(
            self,
            Self::TlsRead | Self::TlsWrite | Self::SocketRead | Self::SocketWrite
        )
    }
}

const STAGES: usize = Stage::Hash as usize + 1;

/// What a transfer does at a time.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Everything before the data that has no step of its own.
    Prepare,
    /// Listing the source folder.
    Scan,
    /// Hashing the source before it is offered.
    Hash,
    /// Waiting for the decision of the receiving user.
    Wait,
    /// Comparing a folder with an earlier version, and copying from that version.
    Compare,
    Copy,
    /// Everything after the data: syncing, reading it again and publishing it.
    Finish,
}

const STEPS: usize = Step::Finish as usize + 1;
const PREPARING: [Step; 5] = [Step::Prepare, Step::Scan, Step::Hash, Step::Wait, Step::Compare];

#[derive(Clone, Copy, Default)]
struct Total {
    count: u64,
    time: Duration,
    longest: Duration,
}

pub struct Table {
    transfer: u64,
    step: Step,
    entered: Instant,
    elapsed: [Duration; STEPS],
    totals: [[Total; STAGES]; STEPS],
    tcp_before: Option<TcpInfo>,
    tcp: Option<TcpInfo>,
}

impl Table {
    /// Returns the step that ends.
    fn enter(&mut self, step: Step) -> Step {
        let now = Instant::now();
        self.elapsed[self.step as usize] += now - self.entered;
        self.entered = now;
        std::mem::replace(&mut self.step, step)
    }

    fn step_times(&mut self) -> StepTimes {
        self.enter(self.step);
        let step = |step: Step| some_milliseconds(self.elapsed[step as usize]);
        let busy = |stages: &[Stage]| {
            let totals = &self.totals[Step::Copy as usize];
            some_milliseconds(stages.iter().map(|stage| totals[*stage as usize].time).sum())
        };
        StepTimes {
            scan_ms: step(Step::Scan),
            prepare_ms: step(Step::Prepare),
            hash_ms: step(Step::Hash),
            wait_ms: step(Step::Wait),
            compare_ms: step(Step::Compare),
            transfer_ms: step(Step::Copy),
            verify_ms: step(Step::Finish),
            total_ms: milliseconds(self.elapsed.iter().sum()),
            during: ParallelTimes {
                network_ms: busy(&[Stage::NetworkReadWait, Stage::NetworkWriteWait]),
                limit_ms: busy(&[Stage::LimitWait]),
                read_ms: busy(&[Stage::DiskRead]),
                write_ms: busy(&[Stage::DiskWrite, Stage::CheckpointWait]),
                hash_ms: busy(&[Stage::Hash]),
            },
        }
    }

    fn report(&self, steps: &[Step]) -> PhaseReport {
        let mut totals = [Total::default(); STAGES];
        for step in steps {
            for (total, part) in totals.iter_mut().zip(&self.totals[*step as usize]) {
                total.count += part.count;
                total.time += part.time;
                total.longest = total.longest.max(part.longest);
            }
        }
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
            ms: milliseconds(steps.iter().map(|step| self.elapsed[*step as usize]).sum()),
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

/// Nothing for a step that did not happen.
fn some_milliseconds(duration: Duration) -> Option<f64> {
    (!duration.is_zero()).then(|| milliseconds(duration))
}

/// The steps follow each other, and together they take the total time.
#[derive(Clone, Debug, Serialize)]
pub struct StepTimes {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scan_ms: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prepare_ms: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hash_ms: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wait_ms: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compare_ms: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transfer_ms: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub verify_ms: Option<f64>,
    pub total_ms: f64,
    pub during: ParallelTimes,
}

/// How long the threads of this device were busy with each kind of work while the data was
/// transferred. The work overlaps, so these times are not parts of a whole.
#[derive(Clone, Debug, Serialize)]
pub struct ParallelTimes {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub network_ms: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit_ms: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub read_ms: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub write_ms: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hash_ms: Option<f64>,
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

/// Run one step of a transfer. Its time belongs to the transfer that this thread is
/// recording, or to the next one.
pub fn within<T>(step: Step, operation: impl FnOnce() -> T) -> T {
    let mut previous = None;
    with_table(|table| previous = Some(table.enter(step)));
    let start = Instant::now();
    let result = operation();
    match previous {
        Some(previous) => with_table(|table| {
            table.enter(previous);
        }),
        None => EARLIER.with(|earlier| {
            let mut times = earlier.get();
            times[step as usize] += start.elapsed();
            earlier.set(times);
        }),
    }
    result
}

/// Measure an operation if this thread is recording a transfer.
pub fn timed<T>(stage: Stage, operation: impl FnOnce() -> T) -> T {
    if !stage.is_basic() && !*ENABLED {
        return operation();
    }
    let start = Instant::now();
    let result = operation();
    let time = start.elapsed();
    with_table(|table| {
        let total = &mut table.totals[table.step as usize][stage as usize];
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
    let tcp = ENABLED.then(|| transport.tcp_info()).flatten();
    with_table(|table| {
        table.enter(Step::Copy);
        table.tcp_before = tcp;
    });
}

pub fn copy_finished(transport: &Transport) {
    let tcp = ENABLED.then(|| transport.tcp_info()).flatten();
    with_table(|table| {
        table.enter(Step::Finish);
        table.tcp = tcp
            .zip(table.tcp_before.take())
            .map(|(after, before)| after.since(&before, table.elapsed[Step::Copy as usize]));
    });
}

/// Forget steps that no transfer followed. A session begins with this.
pub fn begin() {
    EARLIER.set([Duration::ZERO; STEPS]);
}

/// Tell how long the steps of a transfer took. The event that ends it comes next. Nothing
/// is known about a transfer that ended before it was recorded.
pub fn report_steps(info: &TransferInfo) {
    let mut times = None;
    with_table(|table| {
        if table.transfer == info.id {
            times = Some(table.step_times());
        }
    });
    if let Some(steps) = times {
        emit(Event::TransferSteps { transfer: info, steps: &steps });
    }
}

/// Records the transfer on this thread until it is dropped.
pub struct Recording<'a>(&'a TransferInfo);

impl<'a> Recording<'a> {
    pub fn start(info: &'a TransferInfo) -> Self {
        CURRENT.set(Some(Arc::new(Mutex::new(Table {
            transfer: info.id,
            step: Step::Prepare,
            entered: Instant::now(),
            elapsed: EARLIER.take(),
            totals: Default::default(),
            tcp_before: None,
            tcp: None,
        }))));
        Self(info)
    }
}

impl Drop for Recording<'_> {
    fn drop(&mut self) {
        if let Some(table) = CURRENT.take()
            && *ENABLED
        {
            let mut table = table.lock().unwrap_or_else(PoisonError::into_inner);
            let last = table.step;
            table.enter(last);
            emit(Event::TransferDiagnostics {
                transfer: self.0,
                prepare: &table.report(&PREPARING),
                copy: &table.report(&[Step::Copy]),
                finish: &table.report(&[Step::Finish]),
                tcp: table.tcp.as_ref(),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::Direction;
    use std::thread::sleep;

    const PAUSE: Duration = Duration::from_millis(20);

    #[test]
    fn steps_follow_each_other_and_work_inside_them_overlaps() {
        begin();
        // This happens before the transfer has a name.
        within(Step::Scan, || sleep(PAUSE));
        let info = TransferInfo::new(1, "a", 1, Direction::Send, "peer");
        let _recording = Recording::start(&info);
        within(Step::Wait, || sleep(PAUSE));
        with_table(|table| {
            table.enter(Step::Copy);
        });
        let table = current();
        std::thread::scope(|scope| {
            scope.spawn(move || {
                adopt(table);
                timed(Stage::DiskWrite, || sleep(PAUSE * 2));
            });
            timed(Stage::Hash, || sleep(PAUSE * 2));
        });
        let mut times = None;
        with_table(|table| times = Some(table.step_times()));
        let times = times.unwrap();
        let pause = 20.0;
        assert!(times.scan_ms.unwrap() >= pause && times.wait_ms.unwrap() >= pause);
        assert!(times.verify_ms.is_none() && times.compare_ms.is_none());
        let steps = [times.scan_ms, times.prepare_ms, times.wait_ms, times.transfer_ms];
        let sum: f64 = steps.into_iter().flatten().sum();
        assert!((sum - times.total_ms).abs() < 0.1);
        // Both threads were busy during the same step.
        let busy = times.during.write_ms.unwrap() + times.during.hash_ms.unwrap();
        assert!(busy >= pause * 4.0);

        // The next transfer starts from zero.
        assert!(EARLIER.take().iter().all(Duration::is_zero));
    }
}
