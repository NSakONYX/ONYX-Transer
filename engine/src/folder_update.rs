//! ONB8 sessions, which transfer only what an earlier version of a folder lacks.
//!
//! They extend the ONB6 sessions. After its user has accepted the folder and chosen a
//! local folder as the base, the receiver sends `Ready` and whether there is a base.
//!
//! 1. With a base, the sender transmits the SHA-256 digest of every file in the order
//!    of the manifest. A zero byte shows that it is still reading.
//! 2. The receiver copies the files of the base that have the same path, size and
//!    digest into its private directory. It answers `Ready` and a bitmap of them.
//! 3. The session continues like ONB6 from the position of the receiver. The copied
//!    files come first, so the position is behind them.
//!
//! The base is only read. The receiver never tells the sender what else it contains,
//! and nothing depends on it once the copies exist. A resumed transfer checks the copies
//! against the digests again, which the sender computes anew for every session.
//!
//! On a phone the base can be a folder of another application, which has no path. The
//! program that contains the engine then opens its files.
use std::collections::HashSet;
use std::fs::File;
use std::io::{self, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

use sha2::{Digest, Sha256};

use crate::events::{Event, FolderComparison, TransferInfo, emit};
use crate::folder::{self, Manifest};
use crate::folder_staging::native;
use crate::folder_transfer::{HEARTBEAT, Watched, changed, open_source};
use crate::host::{self, Earlier, OpenEarlier};
use crate::progress::PhaseProgress;
use crate::resume_store::UpdateState;
use crate::resume_transfer::{digest, open_incoming_file};
use crate::session::Session;
use crate::tls::{ClientTls, ServerTls};
use crate::transfer::BUFFER_SIZE;

pub type Hash = [u8; 32];

const STILL_READING: u8 = 0;
const FILE_HASH: u8 = 1;

/// The files in the order of transmission, those that need no data first.
pub fn ordered<T: Clone>(items: &[T], reused: &[bool]) -> Vec<T> {
    let select = |wanted| {
        items
            .iter()
            .zip(reused)
            .filter(move |(_, reused)| **reused == wanted)
            .map(|(item, _)| item.clone())
    };
    select(true).chain(select(false)).collect()
}

pub fn encode_reused(reused: &[bool]) -> Vec<u8> {
    reused
        .chunks(8)
        .map(|files| {
            files
                .iter()
                .enumerate()
                .fold(0, |byte, (bit, reused)| byte | (u8::from(*reused) << bit))
        })
        .collect()
}

pub fn decode_reused(encoded: &[u8], files: usize) -> io::Result<Vec<bool>> {
    let reused: Vec<_> = (0..files)
        .map(|index| encoded.get(index / 8).is_some_and(|byte| byte & (1 << (index % 8)) != 0))
        .collect();
    if encode_reused(&reused) != encoded {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Invalid list of identical files",
        ));
    }
    Ok(reused)
}

pub fn read_reused(stream: &mut impl Read, files: usize) -> io::Result<Vec<bool>> {
    let mut encoded = vec![0; files.div_ceil(8)];
    stream.read_exact(&mut encoded)?;
    decode_reused(&encoded, files)
}

/// Read every file of the source and transmit its digest.
pub fn send_hashes(
    stream: &mut ClientTls,
    session: &Session,
    root: &Path,
    files: &[folder::File<'_>],
    info: &TransferInfo,
) -> io::Result<Vec<Hash>> {
    let mut phase = PhaseProgress::new(info, "analysing", info.total_bytes);
    let mut hashes = Vec::with_capacity(files.len());
    let mut buffer = vec![0; BUFFER_SIZE];
    let mut writer = BufWriter::new(Watched::new(stream));
    let mut last = Instant::now();
    for file in files {
        let mut source = open_source(root, file)?;
        let mut hasher = Sha256::new();
        let mut size = 0;
        loop {
            session.check()?;
            if last.elapsed() >= HEARTBEAT {
                writer.write_all(&[STILL_READING])?;
                writer.flush()?;
                last = Instant::now();
            }
            let bytes = source.file.read(&mut buffer)?;
            if bytes == 0 {
                break;
            }
            hasher.update(&buffer[..bytes]);
            size += bytes as u64;
            phase.advance(bytes as u64);
        }
        if size != file.size || !source.is_unchanged() {
            return Err(changed(file));
        }
        let hash = digest(&hasher);
        writer.write_all(&[FILE_HASH])?;
        writer.write_all(&hash)?;
        hashes.push(hash);
    }
    writer.flush()?;
    drop(writer.into_parts());
    Ok(hashes)
}

pub fn receive_hashes(
    stream: &mut ServerTls,
    session: &Session,
    manifest: &Manifest,
    info: &TransferInfo,
) -> io::Result<Vec<Hash>> {
    let mut phase = PhaseProgress::new(info, "analysing", info.total_bytes);
    let mut hashes = Vec::new();
    for file in manifest.files() {
        let hash = loop {
            session.check()?;
            let mut kind = [0];
            stream.read_exact(&mut kind)?;
            match kind[0] {
                STILL_READING => {}
                FILE_HASH => {
                    let mut hash = [0; 32];
                    stream.read_exact(&mut hash)?;
                    break hash;
                }
                _ => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "Invalid file digest",
                    ));
                }
            }
        };
        hashes.push(hash);
        phase.advance(file.size);
    }
    Ok(hashes)
}

/// What the receiver has found at the path of an offered file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Found {
    Identical,
    Changed,
    New,
}

/// An existing local folder. It is only read, and links in it are not followed.
pub enum Base<'a> {
    Directory {
        root: PathBuf,
        directories: HashSet<&'a str>,
    },
    /// A folder without a path.
    Files(OpenEarlier),
}

impl<'a> Base<'a> {
    /// The check runs often while a folder without a path is listed, and its error ends that.
    pub fn new(
        location: &Path,
        manifest: &'a Manifest,
        check: &mut dyn FnMut() -> io::Result<()>,
    ) -> io::Result<Self> {
        match host::open_base(location, manifest, check).transpose()? {
            Some(Earlier::Files(open)) => Ok(Self::Files(open)),
            Some(Earlier::Directory(path)) => Self::directory(&path, manifest),
            None => Self::directory(location, manifest),
        }
    }

    fn directory(root: &Path, manifest: &'a Manifest) -> io::Result<Self> {
        let root = root.canonicalize()?;
        if !root.is_dir() {
            return Err(io::ErrorKind::NotADirectory.into());
        }
        let mut directories = HashSet::from([""]);
        for path in manifest.directories() {
            if directories.contains(parent(path))
                && native(&root, path)
                    .symlink_metadata()
                    .is_ok_and(|metadata| metadata.is_dir())
            {
                directories.insert(path);
            }
        }
        Ok(Self::Directory { root, directories })
    }

    /// Open the file that an offered one may be identical to.
    pub fn open(&self, file: &folder::File<'_>) -> Result<File, Found> {
        let (root, directories) = match self {
            Self::Directory { root, directories } => (root, directories),
            Self::Files(open) => return open(file),
        };
        if !directories.contains(parent(file.path)) {
            return Err(Found::New);
        }
        let path = native(root, file.path);
        match path.symlink_metadata() {
            Ok(metadata) if metadata.is_file() && metadata.len() == file.size => {
                // Its contents are then simply transferred.
                open_incoming_file(&path, false).map_err(|_| Found::Changed)
            }
            Ok(_) => Err(Found::Changed),
            Err(_) => Err(Found::New),
        }
    }
}

fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(parent, _)| parent)
}

/// Report how much of the folder is already there. Only the receiver knows whether a
/// file is new or changed.
pub fn report(info: &TransferInfo, state: &UpdateState, receiver: bool) {
    let files = info.file_count.unwrap_or(0);
    emit(Event::FolderCompared {
        transfer: info,
        summary: FolderComparison {
            based: state.based,
            identical_files: state.identical_files,
            identical_bytes: state.identical_bytes,
            needed_files: files - state.identical_files.min(files),
            needed_bytes: info.total_bytes.saturating_sub(state.identical_bytes),
            new_files: receiver.then_some(state.new_files),
            changed_files: receiver.then_some(state.changed_files),
        },
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::folder::{Entry, Kind};
    use std::fs;

    #[test]
    fn identical_files_come_first_and_the_list_has_one_encoding() {
        let reused = [false, true, false, true, false, false, false, false, true];
        let encoded = encode_reused(&reused);
        assert_eq!(encoded, [0b1010, 1]);
        assert_eq!(decode_reused(&encoded, 9).unwrap(), reused);
        assert_eq!(ordered(&[0, 1, 2, 3, 4, 5, 6, 7, 8], &reused), [1, 3, 8, 0, 2, 4, 5, 6, 7]);
        for invalid in [&[0b1010][..], &[0b1010, 0b11], &[0b1010, 1, 0]] {
            assert!(decode_reused(invalid, 9).is_err());
        }
        assert!(decode_reused(&[], 0).unwrap().is_empty());
    }

    #[test]
    fn a_base_offers_only_regular_files_of_the_same_size() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("base");
        let outside = temporary.path().join("outside");
        for directory in [&root.join("a"), &outside] {
            fs::create_dir_all(directory).unwrap();
            fs::write(directory.join("same.txt"), b"12345").unwrap();
        }
        fs::write(root.join("a/size.txt"), b"1").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, root.join("link")).unwrap();
        let directory = |path: &str| Entry {
            path: path.to_owned(),
            kind: Kind::Directory,
        };
        let file = |path: &str| Entry {
            path: path.to_owned(),
            kind: Kind::File { size: 5, modified: 0 },
        };
        let manifest = Manifest::new(
            "Root".to_owned(),
            vec![
                directory("a"),
                file("a/missing.txt"),
                file("a/same.txt"),
                file("a/size.txt"),
                directory("link"),
                file("link/same.txt"),
            ],
        )
        .unwrap();
        let base = Base::new(&root, &manifest, &mut || Ok(())).unwrap();
        let found: Vec<_> = manifest
            .files()
            .map(|file| base.open(&file).map_or_else(|found| found, |_| Found::Identical))
            .collect();
        assert_eq!(found, [Found::New, Found::Identical, Found::Changed, Found::New]);
        assert!(Base::new(&root.join("a/same.txt"), &manifest, &mut || Ok(())).is_err());
    }
}
