//! What this phone has transferred. The numbers stay on the phone.
//!
//! Every finished transfer leaves one record in a file of its own, because the history is
//! limited and can be cleared. A line is only appended, so a crash costs at most the last one.
use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::storage;
use crate::transfer::{Direction, FileStatus, Measured, Status, Transfer};

/// Old records are combined when there are more than this.
const MAX_RECORDS: usize = 5000;
/// Charts of a longer time do not show single days.
const DETAILED_DAYS: i64 = 70;
const DAY: i64 = 24 * 60 * 60;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Record {
    /// The transfer, unless the record stands for several of them.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    id: String,
    /// Seconds since the Unix epoch.
    at: i64,
    direction: Direction,
    peer: String,
    peer_name: String,
    successful: u32,
    failed: u32,
    /// The full size of what has arrived completely.
    bytes: u64,
    files: u32,
    folders: u32,
    /// What has crossed the network, and how long that took.
    #[serde(default)]
    measured: Measured,
    /// Transfers of versions that did not measure anything.
    #[serde(default, skip_serializing_if = "is_zero")]
    unmeasured: u32,
}

#[allow(clippy::trivially_copy_pass_by_ref)] // Required by serde.
fn is_zero(value: &u32) -> bool {
    *value == 0
}

impl Record {
    /// Nothing if the transfer has ended before it could succeed or fail.
    pub fn of(transfer: &Transfer) -> Option<Self> {
        let done = || transfer.files.iter().filter(|file| file.status == FileStatus::Done);
        let folders = done().filter(|file| file.folder.is_some()).count();
        let in_folders: u32 =
            done().filter_map(|file| file.folder.as_ref()).map(|folder| folder.files).sum();
        let bytes = done().map(|file| file.bytes).sum();
        let successful = transfer.status == Status::Completed;
        let failed = transfer.status == Status::Failed;
        let measured = transfer.measured.unwrap_or_default();
        if !successful && !failed && done().next().is_none() && measured.bytes == 0 {
            return None;
        }
        let at = transfer.finished_at.as_deref().unwrap_or(&transfer.created_at);
        Some(Self {
            id: transfer.id.clone(),
            at: OffsetDateTime::parse(at, &Rfc3339).ok()?.unix_timestamp(),
            direction: transfer.direction,
            peer: transfer.peer_id.clone(),
            peer_name: transfer.peer_name.clone(),
            successful: successful.into(),
            failed: failed.into(),
            bytes,
            files: (done().count() - folders) as u32 + in_folders,
            folders: folders as u32,
            measured,
            unmeasured: (successful && bytes > 0 && transfer.measured.is_none()).into(),
        })
    }

    fn add(&mut self, other: &Self) {
        self.id.clear();
        self.at = self.at.min(other.at);
        self.peer_name.clone_from(&other.peer_name);
        self.successful += other.successful;
        self.failed += other.failed;
        self.bytes += other.bytes;
        self.files += other.files;
        self.folders += other.folders;
        self.measured.add(other.measured);
        self.unmeasured += other.unmeasured;
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Totals {
    pub sent: u64,
    pub received: u64,
    pub successful: u32,
    pub failed: u32,
    pub files_sent: u32,
    pub folders_sent: u32,
    pub files_received: u32,
    pub folders_received: u32,
    /// Bytes per second while data was moving, or nothing without a measurement.
    pub average: Option<f64>,
    pub peak: Option<f64>,
    pub unmeasured: u32,
    #[serde(skip)]
    measured: Measured,
}

impl Totals {
    fn add(&mut self, record: &Record) {
        match record.direction {
            Direction::Send => {
                self.sent += record.bytes;
                self.files_sent += record.files;
                self.folders_sent += record.folders;
            }
            Direction::Receive => {
                self.received += record.bytes;
                self.files_received += record.files;
                self.folders_received += record.folders;
            }
        }
        self.successful += record.successful;
        self.failed += record.failed;
        self.unmeasured += record.unmeasured;
        self.measured.add(record.measured);
        self.average = self.measured.average();
        self.peak = Some(self.measured.peak).filter(|peak| *peak > 0.0);
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Bucket {
    pub sent: u64,
    pub received: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct DeviceTotals {
    pub fingerprint: String,
    pub name: String,
    #[serde(flatten)]
    pub totals: Totals,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Summary {
    /// When the first known transfer has finished, in seconds since the Unix epoch.
    pub first: Option<i64>,
    pub totals: Totals,
    /// One for the time between every two edges.
    pub buckets: Vec<Bucket>,
    /// The devices with the most data first.
    pub devices: Vec<DeviceTotals>,
}

pub struct Statistics {
    path: PathBuf,
    records: Vec<Record>,
}

impl Statistics {
    /// Start with what the history knows if there are no statistics yet.
    pub fn open(path: PathBuf, history: &[Transfer]) -> Self {
        let mut statistics = Self {
            records: Vec::new(),
            path,
        };
        match fs::read_to_string(&statistics.path) {
            Ok(text) => {
                // Only the last line can be incomplete.
                statistics.records =
                    text.lines().filter_map(|line| serde_json::from_str(line).ok()).collect();
                if !text.is_empty() && !text.ends_with('\n') {
                    statistics.rewrite();
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                statistics.records = history.iter().rev().filter_map(Record::of).collect();
                statistics.rewrite();
            }
            Err(error) => eprintln!("Could not read the statistics: {error}"),
        }
        statistics
    }

    pub fn add(&mut self, record: Record) {
        // The app can end after this and before the transfer has left its list.
        if self.records.iter().rev().take(64).any(|other| other.id == record.id) {
            return;
        }
        let line = serde_json::to_string(&record).map(|line| line + "\n");
        self.records.push(record);
        let stored = line.map_err(io::Error::from).and_then(|line| append(&self.path, &line));
        if let Err(error) = stored {
            eprintln!("Could not save the statistics: {error}");
        }
        if self.records.len() > MAX_RECORDS {
            self.combine();
        }
    }

    pub fn clear(&mut self) {
        self.records.clear();
        self.rewrite();
    }

    fn rewrite(&self) {
        let lines: String = self
            .records
            .iter()
            .filter_map(|record| serde_json::to_string(record).ok())
            .flat_map(|line| [line, "\n".to_owned()])
            .collect();
        if let Err(error) = storage::write(&self.path, lines.as_bytes()) {
            eprintln!("Could not save the statistics: {error}");
        }
    }

    /// Keep one record per day and device for a time of which charts do not show more.
    fn combine(&mut self) {
        let newest = self.records.iter().map(|record| record.at).max().unwrap_or(0);
        let detailed = newest - DETAILED_DAYS * DAY;
        let mut combined: BTreeMap<_, Record> = BTreeMap::new();
        let mut records = Vec::new();
        for record in self.records.drain(..) {
            if record.at >= detailed {
                records.push(record);
                continue;
            }
            let sending = record.direction == Direction::Send;
            combined
                .entry((record.at.div_euclid(DAY), record.peer.clone(), sending))
                .and_modify(|sum| sum.add(&record))
                .or_insert(record);
        }
        self.records = combined.into_values().chain(records).collect();
        self.rewrite();
    }

    /// Everything between the first and the last edge, or all of it without edges.
    pub fn summary(&self, edges: &[i64]) -> Summary {
        let mut summary = Summary {
            first: self.records.iter().map(|record| record.at).min(),
            totals: Totals::default(),
            buckets: vec![Bucket::default(); edges.len().saturating_sub(1)],
            devices: Vec::new(),
        };
        let mut devices: BTreeMap<&str, DeviceTotals> = BTreeMap::new();
        for record in &self.records {
            if !edges.is_empty() {
                let next = edges.partition_point(|edge| *edge <= record.at);
                let Some(bucket) =
                    next.checked_sub(1).and_then(|index| summary.buckets.get_mut(index))
                else {
                    continue;
                };
                match record.direction {
                    Direction::Send => bucket.sent += record.bytes,
                    Direction::Receive => bucket.received += record.bytes,
                }
            }
            summary.totals.add(record);
            let device = devices.entry(&record.peer).or_insert_with(|| DeviceTotals {
                fingerprint: record.peer.clone(),
                name: String::new(),
                totals: Totals::default(),
            });
            device.name.clone_from(&record.peer_name);
            device.totals.add(record);
        }
        summary.devices = devices.into_values().collect();
        summary
            .devices
            .sort_by_key(|device| std::cmp::Reverse(device.totals.sent + device.totals.received));
        summary
    }
}

fn append(path: &Path, line: &str) -> io::Result<()> {
    let mut file = OpenOptions::new().append(true).create(true).open(path)?;
    file.write_all(line.as_bytes())?;
    file.sync_data()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transfer::TransferFile;

    fn transfer(id: &str, status: Status, bytes: u64, measured: Option<Measured>) -> Transfer {
        let mut file = TransferFile::new("a", bytes);
        file.status = if status == Status::Completed { FileStatus::Done } else { FileStatus::Failed };
        Transfer {
            status,
            finished_at: Some("2026-01-02T03:04:05Z".to_owned()),
            measured,
            ..Transfer::new(id.to_owned(), Direction::Send, "peer", "PC", vec![file])
        }
    }

    #[test]
    fn every_transfer_counts_once_and_only_with_what_is_known() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("statistics.jsonl");
        // The history of a version that did not measure anything.
        let history = [transfer("old", Status::Completed, 100, None)];
        let mut statistics = Statistics::open(path.clone(), &history);
        let measured = Measured { bytes: 60, seconds: 2.0, peak: 45.0 };
        for _ in 0..2 {
            // Both the first attempt and its continuation belong to one transfer.
            let new = transfer("new", Status::Completed, 80, Some(measured));
            statistics.add(Record::of(&new).unwrap());
        }
        statistics.add(Record::of(&transfer("lost", Status::Failed, 7, None)).unwrap());
        assert_eq!(Record::of(&transfer("no", Status::Declined, 7, None)), None);

        let check = |statistics: &Statistics| {
            let summary = statistics.summary(&[]);
            let totals = &summary.totals;
            assert_eq!((totals.sent, totals.received), (180, 0));
            assert_eq!((totals.successful, totals.failed, totals.unmeasured), (2, 1, 1));
            assert_eq!((totals.files_sent, totals.folders_sent), (2, 0));
            assert_eq!((totals.average, totals.peak), (Some(30.0), Some(45.0)));
            assert_eq!(summary.devices.len(), 1);
        };
        check(&statistics);
        // A crash in the middle of a line loses only that one.
        append(&path, "{\"id\":\"cut").unwrap();
        check(&Statistics::open(path.clone(), &history));
        let mut statistics = Statistics::open(path, &[]);
        check(&statistics);

        let at = statistics.records[0].at;
        let summary = statistics.summary(&[at - 10, at, at + 10]);
        assert_eq!(summary.buckets.iter().map(|bucket| bucket.sent).collect::<Vec<_>>(), [0, 180]);
        assert_eq!(statistics.summary(&[at + 1, at + 10]).totals, Totals::default());
        assert_eq!(summary.first, Some(at));

        // Combining old records keeps all sums.
        let mut recent = statistics.records[0].clone();
        recent.at += 100 * DAY;
        recent.id = "recent".to_owned();
        let before = statistics.summary(&[]).totals;
        statistics.records.push(recent);
        statistics.combine();
        assert_eq!(statistics.records.len(), 2);
        assert_eq!(statistics.summary(&[0, at + DAY]).totals, before);
        statistics.clear();
        assert_eq!(statistics.summary(&[]).first, None);
    }
}
