//! Limits how fast this device sends or receives, all its transfers together.
//!
//! Every outgoing session has a process of its own, so the sessions share a schedule
//! in a small file. It holds the time at which the next bytes may pass. A session
//! reserves the next slice of time, sleeps until the slice begins and then transfers
//! as many bytes as the limit allows for it. The slices are taken in turn. Parallel
//! transfers therefore get equal shares, and a slow one leaves the rest to the others.
use std::fs::File;
use std::io::{self, Read, Seek, Write};
use std::sync::LazyLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::events::Direction;
use crate::resume_store::Store;

/// Long enough for the timers of all systems, and short beside every timeout.
const SLICE: Duration = Duration::from_millis(50);
/// Threads wake up late and disks stall. This much lost time can be made up for.
const CATCH_UP: Duration = Duration::from_millis(100);
/// All sessions together never plan this far ahead, unless the clock was set back.
const HORIZON: Duration = Duration::from_secs(3);

/// Bytes per second for sending and for receiving, or zero without a limit. A process of
/// the desktop does only one of the two.
static LIMITS: LazyLock<[AtomicU64; 2]> = LazyLock::new(|| {
    let read = |name| std::env::var(name).ok().and_then(|limit| limit.parse().ok());
    let limit = read("ONYX_BANDWIDTH_LIMIT").unwrap_or(0);
    // Only processes that can do both need two values.
    [
        AtomicU64::new(read("ONYX_SEND_LIMIT").unwrap_or(limit)),
        AtomicU64::new(read("ONYX_RECEIVE_LIMIT").unwrap_or(limit)),
    ]
});

fn limit(direction: Direction) -> &'static AtomicU64 {
    match direction {
        Direction::Send => &LIMITS[0],
        Direction::Receive => &LIMITS[1],
    }
}

/// The limits for sending and for receiving, if there are any.
pub fn limits() -> [Option<u64>; 2] {
    [Direction::Send, Direction::Receive].map(|direction| {
        let limit = limit(direction).load(Ordering::Relaxed);
        (limit != 0).then_some(limit)
    })
}

/// Active transfers follow a change within moments.
pub fn set_limits(send: Option<u64>, receive: Option<u64>) {
    limit(Direction::Send).store(send.unwrap_or(0), Ordering::Relaxed);
    limit(Direction::Receive).store(receive.unwrap_or(0), Ordering::Relaxed);
}

/// Use one limit for whatever this process does.
pub fn set_limit(limit: Option<u64>) {
    set_limits(limit, limit);
}

/// What one session may still transfer from its last slice.
pub struct Share {
    direction: Direction,
    schedule: Option<File>,
    bytes: usize,
}

impl Share {
    pub fn new(direction: Direction) -> Self {
        Self {
            direction,
            schedule: None,
            bytes: 0,
        }
    }

    /// The number of bytes that may pass now. Sleeps before a new slice begins.
    pub fn available(
        &mut self,
        direction: Direction,
        sleep: impl FnOnce(Duration) -> io::Result<()>,
    ) -> io::Result<usize> {
        let limit = limit(direction).load(Ordering::Relaxed);
        if limit == 0 || direction != self.direction {
            self.bytes = 0;
            return Ok(usize::MAX);
        }
        if self.bytes == 0 {
            let schedule = match &self.schedule {
                Some(file) => file,
                None => self.schedule.insert(Store::open()?.open_schedule(direction)?),
            };
            let wait = reserve(schedule)?;
            if !wait.is_zero() {
                sleep(wait)?;
            }
            self.bytes = slice_bytes(limit);
        }
        Ok(self.bytes)
    }

    pub fn spend(&mut self, bytes: usize) {
        self.bytes = self.bytes.saturating_sub(bytes);
    }
}

fn slice_bytes(limit: u64) -> usize {
    let bytes = u128::from(limit) * SLICE.as_millis() / 1000;
    usize::try_from(bytes).unwrap_or(usize::MAX).max(1)
}

/// Take the next slice of a schedule. Returns the time until it begins.
fn reserve(schedule: &File) -> io::Result<Duration> {
    schedule.lock()?;
    let reserved = (|| {
        let mut file = schedule;
        let mut saved = Vec::with_capacity(8);
        file.rewind()?;
        file.take(8).read_to_end(&mut saved)?;
        // A new file is empty.
        let saved = saved.try_into().map_or(0, u64::from_le_bytes);
        // The processes have no other clock in common.
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        let start = next_start(Duration::from_nanos(saved), now);
        file.rewind()?;
        file.write_all(&((start + SLICE).as_nanos() as u64).to_le_bytes())?;
        Ok(start.saturating_sub(now))
    })();
    schedule.unlock()?;
    reserved
}

fn next_start(planned: Duration, now: Duration) -> Duration {
    if planned > now + HORIZON {
        return now;
    }
    planned.max(now.saturating_sub(CATCH_UP))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;
    use std::time::Instant;

    #[test]
    fn a_schedule_neither_saves_up_time_nor_trusts_a_changed_clock() {
        let now = Duration::from_secs(1000);
        let later = now + SLICE * 16;
        assert_eq!(next_start(later, now), later);
        // An idle hour does not allow a burst.
        assert_eq!(next_start(Duration::ZERO, now), now - CATCH_UP);
        assert_eq!(next_start(now + Duration::from_secs(3600), now), now);
    }

    #[test]
    fn parallel_sessions_share_one_limit_fairly() {
        const SESSIONS: u32 = 4;
        // Enough of them that the time which the first session may catch up for hardly counts.
        const SLICES: u32 = 12;
        let temporary = tempfile::tempdir().unwrap();
        let store = Store::at(temporary.path()).unwrap();
        let start = Instant::now();
        let finished: Vec<_> = thread::scope(|scope| {
            let sessions: Vec<_> = (0..SESSIONS)
                .map(|_| {
                    // Separate handles stand for separate processes.
                    let schedule = store.open_schedule(Direction::Send).unwrap();
                    scope.spawn(move || {
                        for _ in 0..SLICES {
                            thread::sleep(reserve(&schedule).unwrap());
                        }
                        start.elapsed()
                    })
                })
                .collect();
            sessions.into_iter().map(|session| session.join().unwrap()).collect()
        });
        let all = SLICE * (SESSIONS * SLICES);
        let last = *finished.iter().max().unwrap();
        // The last slice only has to begin.
        assert!(last + SLICE + CATCH_UP >= all, "{last:?}");
        assert!(last < all * 3, "{last:?}");
        // No session gets ahead of the others by more than some slices.
        let first = *finished.iter().min().unwrap();
        assert!(last - first < all / 2, "{first:?} {last:?}");
    }

    #[test]
    fn sending_and_receiving_can_have_different_limits() {
        set_limits(Some(5), None);
        assert_eq!(limit(Direction::Send).load(Ordering::Relaxed), 5);
        assert_eq!(limit(Direction::Receive).load(Ordering::Relaxed), 0);
        set_limit(None);
        assert_eq!(limit(Direction::Send).load(Ordering::Relaxed), 0);
    }

    #[test]
    fn a_slice_matches_the_limit() {
        assert_eq!(slice_bytes(20 * 1024 * 1024), 1024 * 1024);
        assert_eq!(slice_bytes(1), 1);
    }
}
