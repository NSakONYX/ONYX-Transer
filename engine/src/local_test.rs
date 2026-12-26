//! Measures the storage and the hashing speed of this device with temporary data.
//!
//! The data is random and lives in one new file without a name that a user could have
//! chosen. The system deletes the file when this program closes it or ends.
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::Path;
use std::time::{Duration, Instant};

use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::events::{Event, emit};
use crate::folder_staging::available_bytes;
use crate::link::random_block;

/// Reads that bypass the cache of Windows need whole blocks.
const BLOCK: usize = 1024 * 1024;
const MEBIBYTE: u64 = 1024 * 1024;
const DESKTOP_BYTES: u64 = 256 * MEBIBYTE;
const MOBILE_BYTES: u64 = 64 * MEBIBYTE;
const WRITE_TIME: Duration = Duration::from_secs(3);
const HASH_TIME: Duration = Duration::from_millis(600);

#[derive(Clone, Debug, Default, Serialize)]
pub struct Report {
    /// `writing`, `reading`, `hashing` or `finished`.
    pub stage: &'static str,
    pub test_bytes: u64,
    /// Bytes per second, including the time until the storage has confirmed the data.
    pub write_bps: Option<f64>,
    pub read_bps: Option<f64>,
    /// Whether the system may have answered reads from its memory.
    pub read_cached: bool,
    pub hash_bps: Option<f64>,
    pub free_bytes: Option<u64>,
}

fn speed(bytes: u64, time: Duration) -> Option<f64> {
    (bytes != 0 && !time.is_zero()).then(|| bytes as f64 / time.as_secs_f64())
}

/// Test the storage of a directory, which must exist. The check ends the test with its error.
pub fn run(
    directory: &Path,
    check: &mut dyn FnMut() -> io::Result<()>,
    progress: &mut dyn FnMut(&Report),
) -> io::Result<Report> {
    let mobile = cfg!(any(target_os = "android", target_os = "ios"));
    let limit = if mobile { MOBILE_BYTES } else { DESKTOP_BYTES };
    test(directory, limit, check, progress)
}

fn test(
    directory: &Path,
    limit: u64,
    check: &mut dyn FnMut() -> io::Result<()>,
    progress: &mut dyn FnMut(&Report),
) -> io::Result<Report> {
    let mut report = Report {
        stage: "writing",
        free_bytes: available_bytes(directory),
        ..Report::default()
    };
    // The test must never fill a volume.
    let bytes = report.free_bytes.map_or(limit, |free| limit.min(free / 8));
    let blocks = bytes / BLOCK as u64;
    if blocks == 0 {
        return Err(io::Error::new(
            io::ErrorKind::StorageFull,
            "There is not enough free space for a test",
        ));
    }
    progress(&report);
    let block = random_block(BLOCK)?;
    let mut file = Storage::create(directory)?;

    let start = Instant::now();
    let mut written = 0;
    for _ in 0..blocks {
        check()?;
        file.file().write_all(&block)?;
        written += BLOCK as u64;
        if start.elapsed() >= WRITE_TIME {
            break;
        }
    }
    file.file().sync_data()?;
    report.test_bytes = written;
    report.write_bps = speed(written, start.elapsed());
    report.stage = "reading";
    progress(&report);

    let (mut reader, uncached) = file.reader()?;
    report.read_cached = !uncached;
    let mut buffer = Aligned::new();
    let start = Instant::now();
    let mut read = 0;
    while read < written && start.elapsed() < WRITE_TIME {
        check()?;
        reader.read_exact(buffer.block())?;
        read += BLOCK as u64;
    }
    report.read_bps = speed(read, start.elapsed());
    report.stage = "hashing";
    progress(&report);
    drop((reader, file));

    let mut hasher = Sha256::new();
    let start = Instant::now();
    let mut hashed = 0;
    while start.elapsed() < HASH_TIME {
        check()?;
        hasher.update(&block);
        hashed += BLOCK as u64;
    }
    std::hint::black_box(hasher.finalize());
    report.hash_bps = speed(hashed, start.elapsed());
    report.stage = "finished";
    progress(&report);
    Ok(report)
}

/// A buffer whose start is aligned to a page.
struct Aligned {
    data: Vec<u8>,
    start: usize,
}

impl Aligned {
    const PAGE: usize = 4096;

    fn new() -> Self {
        let data = vec![0; BLOCK + Self::PAGE];
        let start = data.as_ptr().align_offset(Self::PAGE);
        Self { data, start }
    }

    fn block(&mut self) -> &mut [u8] {
        &mut self.data[self.start..self.start + BLOCK]
    }
}

/// The file with the test data.
#[cfg(windows)]
struct Storage(tempfile::NamedTempFile);

#[cfg(windows)]
impl Storage {
    fn create(directory: &Path) -> io::Result<Self> {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_DELETE_ON_CLOSE: u32 = 0x0400_0000;
        tempfile::Builder::new()
            .prefix(".onyx-test-")
            .make_in(directory, |path| {
                fs::OpenOptions::new()
                    .read(true)
                    .write(true)
                    .create_new(true)
                    .custom_flags(FILE_FLAG_DELETE_ON_CLOSE)
                    .open(path)
            })
            .map(Self)
    }

    fn file(&mut self) -> &mut File {
        self.0.as_file_mut()
    }

    /// Read the data again. Returns whether the storage itself has to answer.
    fn reader(&mut self) -> io::Result<(File, bool)> {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_NO_BUFFERING: u32 = 0x2000_0000;
        let mut options = fs::OpenOptions::new();
        options.read(true).custom_flags(FILE_FLAG_NO_BUFFERING);
        match options.open(self.0.path()) {
            Ok(file) => Ok((file, true)),
            Err(_) => Ok((File::open(self.0.path())?, false)),
        }
    }
}

/// The file with the test data, which has no name.
#[cfg(not(windows))]
struct Storage(File);

#[cfg(not(windows))]
impl Storage {
    fn create(directory: &Path) -> io::Result<Self> {
        tempfile::tempfile_in(directory).map(Self)
    }

    fn file(&mut self) -> &mut File {
        &mut self.0
    }

    /// Read the data again. Returns whether the storage itself has to answer.
    fn reader(&mut self) -> io::Result<(File, bool)> {
        use std::io::Seek;
        // The data is on the storage already, so the system can forget its copy.
        #[cfg(any(target_os = "linux", target_os = "android"))]
        let uncached = {
            use std::os::fd::AsRawFd;
            // SAFETY: The descriptor is open for the whole call.
            unsafe { libc::posix_fadvise(self.0.as_raw_fd(), 0, 0, libc::POSIX_FADV_DONTNEED) == 0 }
        };
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        let uncached = false;
        self.0.rewind()?;
        Ok((self.0.try_clone()?, uncached))
    }
}

/// The program for the desktop.
pub fn main(directory: &Path, check: &mut dyn FnMut() -> io::Result<()>) -> io::Result<()> {
    // The receive directory is created with the first transfer.
    let directory = directory
        .ancestors()
        .find(|path| fs::metadata(path).is_ok_and(|metadata| metadata.is_dir()))
        .ok_or(io::ErrorKind::NotFound)?;
    run(directory, check, &mut |report| emit(Event::LocalTest { report })).map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_test_measures_and_leaves_nothing_behind() {
        let directory = tempfile::tempdir().unwrap();
        fs::write(directory.path().join("kept.txt"), b"kept").unwrap();
        let mut stages = Vec::new();
        let report = test(directory.path(), 4 * MEBIBYTE, &mut || Ok(()), &mut |report| {
            stages.push(report.stage);
        })
        .unwrap();
        assert_eq!(stages, ["writing", "reading", "hashing", "finished"]);
        assert_eq!(report.test_bytes, 4 * MEBIBYTE);
        for speed in [report.write_bps, report.read_bps, report.hash_bps] {
            assert!(speed.unwrap() > 0.0);
        }

        // Cancelling also removes the data.
        let mut steps = 0;
        let mut cancel = || {
            steps += 1;
            if steps == 3 { Err(io::Error::other("cancelled")) } else { Ok(()) }
        };
        assert!(test(directory.path(), 64 * MEBIBYTE, &mut cancel, &mut |_| {}).is_err());
        let left: Vec<_> = fs::read_dir(directory.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(left, ["kept.txt"]);
    }
}
