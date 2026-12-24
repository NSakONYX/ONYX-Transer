use std::time::{Duration, Instant};

use crate::events::{
    Event,
    TransferInfo,
    emit,
};

pub struct TransferProgress<'a> {
    info: &'a TransferInfo,
    transferred_bytes: u64,
    offset: u64,
    start_time: Instant,
    last_update: Instant,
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
        }
    }

    pub fn update(&mut self, bytes: u64) {
        self.transferred_bytes += bytes;

        if self.last_update.elapsed()
            >= Duration::from_millis(250)
            && self.transferred_bytes < self.info.total_bytes
        {
            self.display();
            self.last_update = Instant::now();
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

    pub fn speed(&self) -> f64 {
        let elapsed =
            self.start_time.elapsed().as_secs_f64();

        if elapsed == 0.0 {
            return 0.0;
        }

        (self.transferred_bytes - self.offset) as f64 / elapsed
    }

    pub fn eta(&self) -> Option<f64> {
        let remaining = self.info.total_bytes
            .saturating_sub(self.transferred_bytes);

        if remaining == 0 {
            return Some(0.0);
        }

        let speed = self.speed();

        if speed == 0.0 {
            return None;
        }

        Some(remaining as f64 / speed)
    }

    pub fn display(&self) {
        emit(Event::TransferProgress {
            transfer: self.info,
            transferred_bytes: self.transferred_bytes,
            percentage: self.percentage(),
            speed_bps: self.speed(),
            eta_seconds: self.eta(),
        });
    }

    pub fn finish(&self) {
        self.display();
    }
}
