
use std::time::{Duration, Instant};

pub struct TransferProgress {
    total_bytes: u64,
    transferred_bytes: u64,
    start_time: Instant,
    last_update: Instant,
}

impl TransferProgress {
    pub fn new(total_bytes: u64) -> Self {
        let now = Instant::now();

        Self {
            total_bytes,
            transferred_bytes: 0,
            start_time: now,
            last_update: now,
        }
    }

    pub fn update(&mut self, bytes: u64) {
        self.transferred_bytes += bytes;

        if self.last_update.elapsed() >= Duration::from_millis(250)
            && self.transferred_bytes < self.total_bytes
        {
            self.display();
            self.last_update = Instant::now();
        }
    }

    pub fn percentage(&self) -> f64 {
        if self.total_bytes == 0 {
            return 100.0;
        }

        self.transferred_bytes as f64
            / self.total_bytes as f64
            * 100.0
    }

    pub fn speed(&self) -> f64 {
        let elapsed = self.start_time.elapsed().as_secs_f64();

        if elapsed == 0.0 {
            return 0.0;
        }

        self.transferred_bytes as f64 / elapsed
    }

    pub fn eta(&self) -> f64 {
        let speed = self.speed();

        if speed == 0.0 {
            return 0.0;
        }

        let remaining =
            self.total_bytes.saturating_sub(self.transferred_bytes);

        remaining as f64 / speed
    }

    pub fn display(&self) {
        let transferred_mb =
            self.transferred_bytes as f64 / 1_000_000.0;

        let total_mb =
            self.total_bytes as f64 / 1_000_000.0;

        let speed_mb =
            self.speed() / 1_000_000.0;

        let thread = std::thread::current();
        let thread_name = thread.name().unwrap_or("transfer");

        println!(
            "[{}] Progress: {:.2}% | {:.2}/{:.2} MB | {:.2} MB/s | ETA: {:.1}s",
            thread_name,
            self.percentage(),
            transferred_mb,
            total_mb,
            speed_mb,
            self.eta()
        );
    }

    pub fn finish(&self) {
        self.display();
    }
}