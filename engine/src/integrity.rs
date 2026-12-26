//! Compares received files with the SHA-256 digests of their transfer.
//!
//! The digests of a folder are saved in a record when it arrives. A record holds the
//! encoded manifest and one digest for every file of it. Checking only reads. Without the
//! digests from the transfer there is no result, because hashing the current files tells
//! nothing about the original ones.
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::events::{Event, emit};
use crate::folder::{self, MAX_MANIFEST_SIZE, Manifest};
use crate::folder_staging::native;
use crate::host;
use crate::resume_store::hex;
use crate::transfer::BUFFER_SIZE;

const EXTENSION: &str = "digests";
pub const NO_DIGESTS: &str = "The checksums from this transfer were not saved, so the files cannot be \
    compared with the original ones.";
const PROGRESS_INTERVAL: Duration = Duration::from_millis(250);
/// How many names a report lists for each kind of difference.
const LISTED: usize = 50;
/// How many entries are visited in search of additional files.
const MAX_VISITED: usize = 2 * folder::MAX_ENTRIES;

type Hash = [u8; 32];
type Check<'a> = &'a mut dyn FnMut() -> io::Result<()>;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Verified,
    Modified,
    Missing,
    #[default]
    Unable,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Report {
    pub outcome: Outcome,
    /// Why there is no result.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub matching: u64,
    pub modified: u64,
    pub missing: u64,
    /// Files that cannot be read now.
    pub unreadable: u64,
    /// Files that were not part of the transfer. Nothing if they were not looked for.
    pub extra: Option<u64>,
    pub checked_bytes: u64,
    /// The first names of every kind.
    pub modified_names: Vec<String>,
    pub missing_names: Vec<String>,
    pub extra_names: Vec<String>,
}

impl Report {
    pub fn unable(reason: impl Into<String>) -> Self {
        Self {
            reason: Some(reason.into()),
            ..Self::default()
        }
    }

    fn conclude(mut self) -> Self {
        self.outcome = if self.missing != 0 && self.matching + self.modified + self.unreadable == 0 {
            Outcome::Missing
        } else if self.missing != 0 || self.modified != 0 {
            Outcome::Modified
        } else if self.unreadable != 0 {
            self.reason = Some("Some files could not be read.".to_owned());
            Outcome::Unable
        } else {
            Outcome::Verified
        };
        self
    }
}

fn list(names: &mut Vec<String>, name: &str) {
    if names.len() < LISTED {
        names.push(name.to_owned());
    }
}

/// A key only consists of letters, digits and dashes.
fn record_path(directory: &Path, key: &str) -> Option<PathBuf> {
    let valid = !key.is_empty()
        && key.len() <= 128
        && key.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-');
    valid.then(|| directory.join(format!("{key}.{EXTENSION}")))
}

/// Remember what a received folder contains. A failure only means that it cannot be
/// checked later, so it never stops the transfer.
pub fn record(key: &str, manifest: &Manifest, digests: &[Hash]) {
    let Some(directory) = host::integrity_directory() else {
        return;
    };
    if let Err(error) = write_record(&directory, key, manifest, digests) {
        eprintln!("Cannot save the digests of a received folder: {error}");
    }
}

pub fn write_record(
    directory: &Path,
    key: &str,
    manifest: &Manifest,
    digests: &[Hash],
) -> io::Result<()> {
    let path = record_path(directory, key).ok_or(io::ErrorKind::InvalidInput)?;
    if manifest.files().count() != digests.len() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    fs::create_dir_all(directory)?;
    let encoded = manifest.encode();
    let mut file = tempfile::Builder::new().prefix(".onyx-").tempfile_in(directory)?;
    file.write_all(&(encoded.len() as u32).to_be_bytes())?;
    file.write_all(&encoded)?;
    file.write_all(digests.as_flattened())?;
    file.as_file().sync_all()?;
    file.persist(path).map_err(|error| error.error)?;
    Ok(())
}

pub fn read_record(directory: &Path, key: &str) -> io::Result<(Manifest, Vec<Hash>)> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidData, "The saved digests are damaged");
    let path = record_path(directory, key).ok_or_else(invalid)?;
    let mut data = Vec::new();
    let limit = MAX_MANIFEST_SIZE + 4 + 32 * folder::MAX_ENTRIES;
    File::open(path)?.take(limit as u64 + 1).read_to_end(&mut data)?;
    let (length, rest) = data.split_first_chunk().ok_or_else(invalid)?;
    let length = u32::from_be_bytes(*length) as usize;
    let (encoded, digests) = rest.split_at_checked(length).ok_or_else(invalid)?;
    let manifest = Manifest::decode(encoded)?;
    let (digests, remainder) = digests.as_chunks::<32>();
    if !remainder.is_empty() || digests.len() != manifest.files().count() {
        return Err(invalid());
    }
    Ok((manifest, digests.to_vec()))
}

pub fn remove_record(directory: &Path, key: &str) {
    if let Some(path) = record_path(directory, key) {
        let _ = fs::remove_file(path);
    }
}

/// Tells how far a check is. It hashes with one buffer of a fixed size.
pub struct Checker<'a> {
    check: Check<'a>,
    progress: &'a mut dyn FnMut(u64, u64),
    buffer: Vec<u8>,
    done: u64,
    total: u64,
    reported: Instant,
}

impl<'a> Checker<'a> {
    pub fn new(total: u64, check: Check<'a>, progress: &'a mut dyn FnMut(u64, u64)) -> Self {
        progress(0, total);
        Self {
            check,
            progress,
            buffer: vec![0; BUFFER_SIZE],
            done: 0,
            total,
            reported: Instant::now(),
        }
    }

    /// The digest of the first `size` bytes, or nothing if the length differs.
    fn hash(&mut self, reader: &mut impl Read, size: u64) -> io::Result<Option<Hash>> {
        let mut hasher = Sha256::new();
        let mut left = size;
        loop {
            (self.check)()?;
            let bytes = match reader.read(&mut self.buffer) {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                result => result?,
            };
            if bytes == 0 {
                return Ok((left == 0).then(|| hasher.finalize().into()));
            }
            let Some(rest) = left.checked_sub(bytes as u64) else {
                return Ok(None);
            };
            left = rest;
            hasher.update(&self.buffer[..bytes]);
            self.done += bytes as u64;
            if self.reported.elapsed() >= PROGRESS_INTERVAL {
                self.reported = Instant::now();
                (self.progress)(self.done, self.total);
            }
        }
    }

    /// Compare one file. The error of an opened file can come from the storage or from a
    /// cancellation, which ends the whole check.
    pub fn compare(
        &mut self,
        report: &mut Report,
        name: &str,
        size: u64,
        expected: &Hash,
        opened: io::Result<File>,
    ) -> io::Result<()> {
        (self.check)()?;
        let before = self.done;
        let found = opened.and_then(|mut file| {
            let metadata = file.metadata()?;
            if !metadata.is_file() {
                return Ok(None);
            }
            // A provider of files does not always know their length.
            if metadata.len() != size && metadata.len() != 0 {
                return Ok(None);
            }
            self.hash(&mut file, size)
        });
        // The same amount counts for every file, whatever became of it.
        self.done = before + size;
        match found {
            Ok(Some(hash)) if hash == *expected => report.matching += 1,
            Ok(_) => {
                report.modified += 1;
                list(&mut report.modified_names, name);
            }
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) =>
            {
                report.missing += 1;
                list(&mut report.missing_names, name);
            }
            Err(error) => {
                (self.check)()?;
                eprintln!("Cannot check a received file: {error}");
                report.unreadable += 1;
            }
        }
        report.checked_bytes = self.done;
        Ok(())
    }
}

/// Compare a received file with the digest from its transfer.
pub fn check_file(
    path: &Path,
    size: u64,
    expected: &Hash,
    check: Check<'_>,
    progress: &mut dyn FnMut(u64, u64),
) -> io::Result<Report> {
    let mut report = Report::default();
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let opened = open_regular(path);
    Checker::new(size, check, progress).compare(&mut report, &name, size, expected, opened)?;
    Ok(report.conclude())
}

/// Compare a received folder with its record, and look for files that were added.
pub fn check_folder(
    root: &Path,
    manifest: &Manifest,
    digests: &[Hash],
    check: Check<'_>,
    progress: &mut dyn FnMut(u64, u64),
) -> io::Result<Report> {
    let mut report = Report::default();
    if !root.is_dir() {
        report.missing = manifest.files().count().max(1) as u64;
        return Ok(report.conclude());
    }
    let mut checker = Checker::new(manifest.total_bytes(), check, progress);
    for (file, expected) in manifest.files().zip(digests) {
        let opened = open_regular(&native(root, file.path));
        checker.compare(&mut report, file.path, file.size, expected, opened)?;
    }
    report.extra = find_extra(root, manifest, &mut report.extra_names, checker.check)?;
    Ok(report.conclude())
}

pub fn conclude(report: Report) -> Report {
    report.conclude()
}

/// A link could lead to a file that never belonged to the transfer.
fn open_regular(path: &Path) -> io::Result<File> {
    if !fs::symlink_metadata(path)?.is_file() {
        return Err(io::ErrorKind::NotFound.into());
    }
    File::open(path)
}

/// The number of files that the transfer did not contain, or nothing if the folder cannot
/// be listed completely.
fn find_extra(
    root: &Path,
    manifest: &Manifest,
    names: &mut Vec<String>,
    check: Check<'_>,
) -> io::Result<Option<u64>> {
    let known: HashSet<_> = manifest.files().map(|file| file.path).collect();
    let mut extra = 0;
    let mut visited = 0;
    let mut pending = vec![(root.to_owned(), String::new())];
    while let Some((directory, parent)) = pending.pop() {
        let Ok(items) = fs::read_dir(directory) else {
            return Ok(None);
        };
        for item in items {
            check()?;
            visited += 1;
            let Some((item, kind)) = item.ok().and_then(|item| {
                let kind = item.file_type().ok()?;
                Some((item, kind))
            }) else {
                return Ok(None);
            };
            if visited > MAX_VISITED {
                return Ok(None);
            }
            let name = item.file_name().to_string_lossy().into_owned();
            let path = if parent.is_empty() { name } else { format!("{parent}/{name}") };
            if kind.is_dir() {
                pending.push((item.path(), path));
            } else if !known.contains(path.as_str()) {
                extra += 1;
                list(names, &path);
            }
        }
    }
    Ok(Some(extra))
}

/// The program for the desktop: check a file or a folder and report the result.
pub fn run(arguments: &[String]) -> io::Result<()> {
    let mut progress = |done_bytes, total_bytes| {
        emit(Event::IntegrityProgress { done_bytes, total_bytes });
    };
    let report = match arguments {
        [kind, path, size, digest] if kind == "file" => {
            let size = size.parse().map_err(|_| io::ErrorKind::InvalidInput)?;
            let digest = read_digest(digest).ok_or(io::ErrorKind::InvalidInput)?;
            check_file(Path::new(path), size, &digest, &mut || Ok(()), &mut progress)?
        }
        [kind, path, key] if kind == "folder" => {
            let directory = host::integrity_directory().ok_or(io::ErrorKind::NotFound)?;
            match read_record(&directory, key) {
                Ok((manifest, digests)) => check_folder(
                    Path::new(path), &manifest, &digests, &mut || Ok(()), &mut progress,
                )?,
                Err(error) => {
                    eprintln!("Cannot read the digests of a folder: {error}");
                    Report::unable(NO_DIGESTS)
                }
            }
        }
        _ => return Err(io::ErrorKind::InvalidInput.into()),
    };
    emit(Event::IntegrityResult { report: &report });
    Ok(())
}

pub fn read_digest(text: &str) -> Option<Hash> {
    let mut digest = [0; 32];
    if text.len() != 64 || !text.is_ascii() {
        return None;
    }
    for (index, byte) in digest.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[2 * index..2 * index + 2], 16).ok()?;
    }
    // This also rules out signs, which the parser accepts.
    (hex(&digest) == text).then_some(digest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::folder::scan::scan;

    fn digest(data: &[u8]) -> Hash {
        Sha256::digest(data).into()
    }

    fn check(root: &Path, directory: &Path) -> Report {
        let (manifest, digests) = read_record(directory, "r-1").unwrap();
        check_folder(root, &manifest, &digests, &mut || Ok(()), &mut |_, _| {}).unwrap()
    }

    #[test]
    fn a_folder_is_compared_with_the_digests_of_its_transfer() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("Photos");
        fs::create_dir_all(root.join("sub")).unwrap();
        for (name, data) in [("a.txt", "first"), ("b.txt", "second"), ("sub/c.txt", "third")] {
            fs::write(root.join(name), data).unwrap();
        }
        let manifest = scan(&root, || Ok(())).unwrap().manifest.unwrap();
        let digests = [digest(b"first"), digest(b"second"), digest(b"third")];
        let records = temporary.path().join("records");
        write_record(&records, "r-1", &manifest, &digests).unwrap();
        assert!(write_record(&records, "r-2", &manifest, &digests[1..]).is_err());
        assert!(write_record(&records, "../r", &manifest, &digests).is_err());

        let report = check(&root, &records);
        assert_eq!((report.outcome, report.matching), (Outcome::Verified, 3));
        assert_eq!((report.extra, report.checked_bytes), (Some(0), 16));

        // The same length does not hide a change.
        fs::write(root.join("b.txt"), "sec0nd").unwrap();
        fs::remove_file(root.join("sub/c.txt")).unwrap();
        fs::write(root.join("sub/new.txt"), "new").unwrap();
        let report = check(&root, &records);
        assert_eq!(report.outcome, Outcome::Modified);
        assert_eq!((report.matching, report.modified, report.missing), (1, 1, 1));
        assert_eq!(report.modified_names, ["b.txt"]);
        assert_eq!(report.missing_names, ["sub/c.txt"]);
        assert_eq!((report.extra, &report.extra_names[..]), (Some(1), &["sub/new.txt".to_owned()][..]));
        // Checking changes nothing.
        assert_eq!(fs::read(root.join("b.txt")).unwrap(), b"sec0nd");
        assert!(root.join("sub/new.txt").is_file());

        fs::remove_dir_all(&root).unwrap();
        assert_eq!(check(&root, &records).outcome, Outcome::Missing);
        remove_record(&records, "r-1");
        assert!(read_record(&records, "r-1").is_err());
    }

    #[test]
    fn a_file_is_verified_modified_or_missing_and_can_be_cancelled() {
        let temporary = tempfile::tempdir().unwrap();
        let path = temporary.path().join("a.bin");
        let data = vec![7; BUFFER_SIZE * 2 + 5];
        fs::write(&path, &data).unwrap();
        let run = |size: u64, expected: Hash| {
            check_file(&path, size, &expected, &mut || Ok(()), &mut |_, _| {}).unwrap().outcome
        };
        let size = data.len() as u64;
        assert_eq!(run(size, digest(&data)), Outcome::Verified);
        assert_eq!(run(size, digest(b"other")), Outcome::Modified);
        assert_eq!(run(size - 1, digest(&data)), Outcome::Modified);

        let mut steps = 0;
        let mut cancel = || {
            steps += 1;
            if steps > 2 { Err(io::Error::other("cancelled")) } else { Ok(()) }
        };
        let cancelled =
            check_file(&path, size, &digest(&data), &mut cancel, &mut |_, _| {}).unwrap_err();
        assert_eq!(cancelled.to_string(), "cancelled");

        fs::remove_file(&path).unwrap();
        assert_eq!(run(size, digest(&data)), Outcome::Missing);
    }

    #[test]
    fn digests_are_read_strictly() {
        let text = hex(&digest(b"x"));
        assert_eq!(read_digest(&text), Some(digest(b"x")));
        for text in ["", &text[1..], &text.to_uppercase(), &format!("+1{}", &text[2..])] {
            assert_eq!(read_digest(text), None);
        }
    }
}
