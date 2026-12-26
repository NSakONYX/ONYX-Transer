use std::collections::VecDeque;
use std::time::{Duration, Instant};

use crate::events::{
    Direction,
    Event,
    TransferInfo,
    emit,
};

const UPDATE_INTERVAL: Duration = Duration::from_millis(250);
/// The average of the whole transfer would keep showing a speed from minutes ago.
const SPEED_WINDOW: Duration = Duration::from_secs(5);

pub struct TransferProgress<'a> {
    info: &'a TransferInfo,
    transferred_bytes: u64,
    offset: u64,
    start_time: Instant,
    last_update: Instant,
    recent: VecDeque<(Instant, u64)>,
    /// Complete files of a folder.
    files_done: Option<u32>,
}

impl<'a> TransferProgress<'a> {
    pub fn new(info: &'a TransferInfo, offset: u64) -> Self {
        let now = Instant::now();

        Self {
            info,
            transferred_bytes: offset,
            offset,
            start_time: now,
            last_update: now,
            recent: VecDeque::from([(now, offset)]),
            files_done: None,
        }
    }

    /// Progress of a folder, whose files share one total.
    pub fn of_folder(info: &'a TransferInfo, offset: u64, files_done: u32) -> Self {
        Self {
            files_done: Some(files_done),
            ..Self::new(info, offset)
        }
    }

    pub fn direction(&self) -> Direction {
        self.info.direction
    }

    pub fn file_done(&mut self) {
        self.files_done = self.files_done.map(|files| files + 1);
        self.update(0);
    }

    pub fn update(&mut self, bytes: u64) {
        self.transferred_bytes += bytes;

        let now = Instant::now();
        if now - self.last_update >= UPDATE_INTERVAL
            && self.transferred_bytes < self.info.total_bytes
        {
            let speed = self.recent_speed(now);
            self.display(speed);
            self.last_update = now;
        }
    }

    pub fn percentage(&self) -> f64 {
        if self.info.total_bytes == 0 {
            return 100.0;
        }

        self.transferred_bytes as f64
            / self.info.total_bytes as f64
            * 100.0
    }

    /// The speed since the last update that is at least one window old.
    fn recent_speed(&mut self, now: Instant) -> f64 {
        while self.recent.get(1).is_some_and(|(at, _)| now - *at >= SPEED_WINDOW) {
            self.recent.pop_front();
        }
        let (at, position) = self.recent[0];
        self.recent.push_back((now, self.transferred_bytes));
        speed(self.transferred_bytes - position, now - at)
    }

    pub fn eta(&self, speed: f64) -> Option<f64> {
        let remaining = self.info.total_bytes
            .saturating_sub(self.transferred_bytes);

        if remaining == 0 {
            return Some(0.0);
        }

        if speed == 0.0 {
            return None;
        }

        Some(remaining as f64 / speed)
    }

    fn display(&self, speed: f64) {
        emit(Event::TransferProgress {
            transfer: self.info,
            transferred_bytes: self.transferred_bytes,
            percentage: self.percentage(),
            speed_bps: speed,
            eta_seconds: self.eta(speed),
            files_done: self.files_done,
        });
    }

    /// The last update reports the average speed of the whole transfer.
    pub fn finish(&self) {
        self.display(speed(
            self.transferred_bytes - self.offset,
            self.start_time.elapsed(),
        ));
    }
}

/// Progress of a step that is not a transfer, so it has no speed.
pub struct PhaseProgress<'a> {
    info: &'a TransferInfo,
    phase: &'static str,
    done: u64,
    total: u64,
    last_update: Instant,
}

impl<'a> PhaseProgress<'a> {
    pub fn new(info: &'a TransferInfo, phase: &'static str, total: u64) -> Self {
        let progress = Self {
            info,
            phase,
            done: 0,
            total,
            last_update: Instant::now(),
        };
        progress.display();
        progress
    }

    pub fn advance(&mut self, bytes: u64) {
        // Parts are counted by their usual size, and the last one is smaller.
        self.done += bytes;
        if self.total != 0 {
            self.done = self.done.min(self.total);
        }
        if self.last_update.elapsed() >= UPDATE_INTERVAL {
            self.display();
            self.last_update = Instant::now();
        }
    }

    fn display(&self) {
        emit(Event::TransferPhase {
            transfer: self.info,
            phase: self.phase,
            done_bytes: self.done,
            total_bytes: self.total,
        });
    }
}

fn speed(bytes: u64, time: Duration) -> f64 {
    if time.is_zero() {
        return 0.0;
    }
    bytes as f64 / time.as_secs_f64()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speed_and_eta_follow_a_change() {
        const MIB: u64 = 1024 * 1024;
        let info = TransferInfo::new(1, "test.bin", 1000 * MIB, Direction::Send, "test");
        let mut progress = TransferProgress::new(&info, 0);
        let start = progress.start_time;
        let mut speed = 0.0;
        for step in 1..=160 {
            // 20 seconds at 40 MiB/s, then 20 seconds at 4 MiB/s.
            progress.transferred_bytes += if step <= 80 { 10 * MIB } else { MIB };
            speed = progress.recent_speed(start + UPDATE_INTERVAL * step);
            if step == 80 {
                assert_eq!(speed, 40.0 * MIB as f64);
            }
        }
        assert_eq!(speed, 4.0 * MIB as f64);
        assert_eq!(progress.eta(speed), Some(30.0));
        assert!(progress.recent.len() <= 22);
    }
}
