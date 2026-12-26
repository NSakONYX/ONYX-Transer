//! ONB7 sessions, which transfer several files after one approval.
//!
//! 1. The sender transmits a folder manifest that lists only files, without any
//!    directories. The receiver checks it, asks its user once and answers.
//! 2. The files follow in the order of the manifest, each like in an ONB5 session
//!    but without another question. The receiver refuses a file whose name or size
//!    differs from the accepted list.
//!
//! In an ONB9 session the receiver can choose some of the files. After `Ready` it
//! transmits the digest of the list and the numbers of the chosen files. The sender
//! checks them and transmits only these files.
use std::fs;
use std::io::{self, Read, Write};
use std::path::Path;

use sha2::{Digest, Sha256};

use crate::approval::{self, Contents, Offer, Place};
use crate::diagnostics::{Step, within};
use crate::events::{Direction, Event, OfferedFile, TransferInfo, emit};
use crate::folder::{Entry, Kind, Manifest, check_root};
use crate::folder_staging::{Failure, ignores_case, require_space};
use crate::folder_transfer::{read_encoded, refuse, send_encoded};
use crate::protocol::{TransferStatus, expect_status, send_status};
use crate::resume_store::Store;
use crate::resume_transfer::{self, Source};
use crate::session::{Session, is_pause};
use crate::tls::{ClientTls, ServerTls};
use crate::transfer::{emit_failure, is_interruption};

/// More than 256 files with the longest names need.
const MAX_LIST_SIZE: usize = 128 * 1024;
/// The format requires a name, but the files have no common folder.
const ROOT: &str = "Files";

/// Put the selected files into the order in which they are sent, and list them.
pub fn list(sources: &mut [Source]) -> io::Result<Manifest> {
    sources.sort_by(|a, b| a.filename.cmp(&b.filename));
    if let Some(pair) = sources
        .windows(2)
        .find(|pair| pair[0].filename == pair[1].filename)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "Two selected files are named “{}”. Send them separately.",
                pair[0].filename
            ),
        ));
    }
    let entries = sources
        .iter()
        .map(|source| Entry {
            path: source.filename.clone(),
            // Zero stands for an unknown time. The receiver does not use it.
            kind: Kind::File {
                size: source.size,
                modified: 0,
            },
        })
        .collect();
    Manifest::new(ROOT.to_owned(), entries)
}

/// Accept only a list of files that are saved directly in the receive directory.
fn check(manifest: &Manifest, count: usize) -> io::Result<()> {
    let invalid = |reason| io::Error::new(io::ErrorKind::InvalidData, reason);
    if manifest.directories().next().is_some() || manifest.files().count() != count {
        return Err(invalid("The list of files does not match its session"));
    }
    manifest
        .files()
        .try_for_each(|file| check_root(file.path))
        .map_err(invalid)
}

/// The files with these numbers, in the same order.
fn select(manifest: &Manifest, numbers: &[u32]) -> io::Result<Manifest> {
    let files: Vec<_> = manifest.files().collect();
    let entries = numbers
        .iter()
        .map(|number| {
            let file = files.get(*number as usize).ok_or_else(invalid_selection)?;
            Ok(Entry {
                path: file.path.to_owned(),
                kind: Kind::File {
                    size: file.size,
                    modified: file.modified,
                },
            })
        })
        .collect::<io::Result<Vec<_>>>()?;
    Manifest::new(ROOT.to_owned(), entries)
}

fn invalid_selection() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "The other device selected files that were not offered",
    )
}

/// Tell the sender which files it should transmit.
fn send_selection(
    stream: &mut impl Write,
    manifest: &Manifest,
    numbers: &[u32],
) -> io::Result<()> {
    let mut data = Sha256::digest(manifest.encode()).to_vec();
    data.extend((numbers.len() as u16).to_be_bytes());
    // A session has at most 256 files.
    data.extend(numbers.iter().flat_map(|number| (*number as u16).to_be_bytes()));
    stream.write_all(&data)?;
    stream.flush()
}

/// Accept only existing files, each of them once and in the offered order.
fn read_selection(stream: &mut impl Read, manifest: &Manifest) -> io::Result<Vec<u32>> {
    let mut digest = [0; 32];
    stream.read_exact(&mut digest)?;
    if digest[..] != Sha256::digest(manifest.encode())[..] {
        return Err(invalid_selection());
    }
    let mut value = [0; 2];
    stream.read_exact(&mut value)?;
    let count = usize::from(u16::from_be_bytes(value));
    let offered = manifest.files().count();
    if count == 0 || count > offered {
        return Err(invalid_selection());
    }
    let mut numbers = Vec::with_capacity(count);
    for _ in 0..count {
        stream.read_exact(&mut value)?;
        let number = u32::from(u16::from_be_bytes(value));
        if number as usize >= offered || numbers.last().is_some_and(|last| *last >= number) {
            return Err(invalid_selection());
        }
        numbers.push(number);
    }
    Ok(numbers)
}

/// Tell the app that some of the files are not transferred.
fn report_selection(session: &Session, offered: &Manifest, accepted: &Manifest, numbers: &[u32]) {
    let skipped: Vec<_> = offered
        .files()
        .enumerate()
        .filter(|(number, _)| numbers.binary_search(&(*number as u32)).is_err())
        .map(|(_, file)| OfferedFile {
            name: file.path,
            bytes: file.size,
        })
        .collect();
    emit(Event::FilesSelected {
        session_id: session.id,
        offered_files: offered.files().count(),
        offered_bytes: offered.total_bytes(),
        accepted_files: numbers.len(),
        accepted_bytes: accepted.total_bytes(),
        skipped: &skipped,
    });
}

/// Stands for all files as long as none of them has started.
fn batch_info(session: &Session, manifest: &Manifest, direction: Direction, peer: &str) -> TransferInfo {
    let mut files = manifest.files();
    let first = files.next().map_or("", |file| file.path);
    let name = match files.count() {
        0 => first.to_owned(),
        more => format!("{first} and {more} more"),
    };
    TransferInfo::new(session.id, &name, manifest.total_bytes(), direction, peer)
}

pub fn send(
    stream: &mut ClientTls,
    session: &Session,
    store: &Store,
    peer_id: &str,
    mut sources: Vec<Source>,
    manifest: &Manifest,
    selectable: bool,
) -> io::Result<()> {
    let peer = stream.sock.peer_addr()?.to_string();
    let info = batch_info(session, manifest, Direction::Send, &peer);
    let awaiting = |awaiting| {
        emit(Event::SessionAwaitingReceiver {
            session_id: session.id,
            awaiting,
        });
    };
    let accepted = (|| {
        send_encoded(stream, &manifest.encode())?;
        awaiting(true);
        within(Step::Wait, || expect_status(stream, TransferStatus::Ready))?;
        let chosen = if selectable {
            let numbers = read_selection(stream, manifest)?;
            (numbers.len() < manifest.files().count()).then_some(numbers)
        } else {
            None
        };
        session.check()?;
        Ok(chosen)
    })();
    let chosen = match accepted {
        Ok(chosen) => chosen,
        Err(error) => {
            // Nothing has been sent yet if this is a pause. The caller handles it.
            if session.is_pausing() && is_pause(&error) {
                return Err(error);
            }
            let cancelled = session.finish();
            emit_failure(&info, &error, cancelled);
            return Err(error);
        }
    };
    awaiting(false);
    if let Some(numbers) = chosen {
        report_selection(session, manifest, &select(manifest, &numbers)?, &numbers);
        // The sources have the order of the manifest.
        let mut number = 0;
        sources.retain(|_| {
            number += 1;
            numbers.binary_search(&(number - 1)).is_ok()
        });
    }

    let count = sources.len();
    for (index, source) in sources.into_iter().enumerate() {
        resume_transfer::send_new(stream, session, store, peer_id, source, index + 1 == count)?;
    }
    Ok(())
}

pub fn receive(
    stream: &mut ServerTls,
    directory: &Path,
    peer_id: &str,
    store: &Store,
    session: &Session,
    count: usize,
    selectable: bool,
) -> io::Result<()> {
    let manifest = read_encoded(stream, MAX_LIST_SIZE)
        .and_then(|encoded| Manifest::decode(&encoded))
        .and_then(|manifest| check(&manifest, count).map(|()| manifest))
        .inspect_err(|error| {
            if !is_interruption(error) {
                refuse(stream, TransferStatus::Rejected);
            }
        })?;
    let peer = stream.sock.peer_addr()?.to_string();
    let mut info = batch_info(session, &manifest, Direction::Receive, &peer);
    info.peer_id = Some(peer_id.to_owned());

    let mut approved = false;
    let prepared = (|| -> Result<(Place, Option<Manifest>), Failure> {
        let approval = approval::request(
            session,
            stream,
            &Offer {
                peer_id,
                filename: &info.filename,
                total_bytes: info.total_bytes,
                receive_directory: directory,
                resuming: false,
                contents: Contents::Files {
                    manifest: &manifest,
                    selectable,
                },
            },
        )?;
        approved = true;
        let chosen = match &approval.files {
            Some(numbers) => Some(select(&manifest, numbers)?),
            None => None,
        };
        let place = prepare(&approval.place, chosen.as_ref().unwrap_or(&manifest))?;
        session.check()?;
        send_status(stream, TransferStatus::Ready)?;
        if selectable {
            let all: Vec<_> = (0..count as u32).collect();
            send_selection(stream, &manifest, approval.files.as_ref().unwrap_or(&all))?;
        }
        if let (Some(chosen), Some(numbers)) = (&chosen, &approval.files) {
            report_selection(session, &manifest, chosen, numbers);
        }
        Ok((place, chosen))
    })();
    let (place, chosen) = match prepared {
        Ok(prepared) => prepared,
        Err(Failure { status, error, .. }) => {
            let cancelled = session.finish();
            if approved || cancelled {
                emit_failure(&info, &error, cancelled);
            }
            if !cancelled && !is_interruption(&error) {
                refuse(stream, status);
            }
            return Err(error);
        }
    };

    let accepted = chosen.unwrap_or(manifest);
    let count = accepted.files().count();
    for (index, file) in accepted.files().enumerate() {
        resume_transfer::receive_file(
            stream,
            &place.of_file(file.path),
            peer_id,
            store,
            session,
            index + 1 == count,
            Some(&file),
        )?;
    }
    Ok(())
}

/// Find out before the first file arrives whether all of them can be saved.
fn prepare(place: &Place, manifest: &Manifest) -> Result<Place, Failure> {
    require_space(&place.directory, manifest, 0)?;
    fs::create_dir_all(&place.directory)?;
    let place = Place {
        directory: place.directory.canonicalize()?,
        ..*place
    };
    for file in manifest.files() {
        let destination = place.of_file(file.path).join(file.path);
        resume_transfer::ensure_destination_available(&destination).map_err(
            |error| match error.kind() {
                io::ErrorKind::AlreadyExists => io::Error::new(
                    error.kind(),
                    format!("“{}” already exists in the receive folder", file.path),
                ),
                _ => error,
            },
        )?;
    }
    if let Some((_, second)) = manifest.case_collisions().first() {
        let private = tempfile::Builder::new()
            .prefix(".onyx-")
            .tempdir_in(&place.directory)?;
        if ignores_case(private.path())? {
            return Err(Failure::creating(
                second,
                io::ErrorKind::AlreadyExists.into(),
            ));
        }
    }
    Ok(place)
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::path::PathBuf;

    fn source(filename: &str, size: u64) -> Source {
        Source {
            filename: filename.to_owned(),
            path: PathBuf::from(filename),
            size,
        }
    }

    fn entry(path: &str, kind: Kind) -> Entry {
        Entry {
            path: path.to_owned(),
            kind,
        }
    }

    const FILE: Kind = Kind::File {
        size: 1,
        modified: 0,
    };

    #[test]
    fn selected_files_are_listed_in_the_order_in_which_they_are_sent() {
        let mut sources = [
            source("report (1).pdf", 5),
            source(".env", 0),
            source("Zażółć 東京.txt", 7),
        ];
        let manifest = list(&mut sources).unwrap();
        let decoded = Manifest::decode(&manifest.encode()).unwrap();
        assert!(check(&decoded, 3).is_ok());
        assert_eq!(decoded.total_bytes(), 12);
        let listed: Vec<_> = decoded
            .files()
            .map(|file| (file.path.to_owned(), file.size))
            .collect();
        let sent: Vec<_> = sources
            .iter()
            .map(|source| (source.filename.clone(), source.size))
            .collect();
        assert_eq!(listed, sent);
        assert_eq!(listed[0].0, ".env");

        let error = list(&mut [source("same", 1), source("b", 1), source("same", 2)]).unwrap_err();
        assert!(error.to_string().contains("named “same”"));
    }

    #[test]
    fn a_selection_names_offered_files_once_and_in_order() {
        let mut sources = [source("a", 1), source("b", 2), source("c", 4), source("d", 8)];
        let manifest = list(&mut sources).unwrap();
        let mut sent = Vec::new();
        send_selection(&mut sent, &manifest, &[1, 3]).unwrap();
        assert_eq!(sent.len(), 32 + 2 + 4);
        assert_eq!(read_selection(&mut &sent[..], &manifest).unwrap(), [1, 3]);
        let chosen = select(&manifest, &[1, 3]).unwrap();
        assert_eq!(chosen.total_bytes(), 10);
        assert_eq!(chosen.files().map(|file| file.path).collect::<Vec<_>>(), ["b", "d"]);

        for numbers in [&[][..], &[4], &[1, 1], &[2, 1], &[0, 1, 2, 3, 3]] {
            let mut sent = Vec::new();
            send_selection(&mut sent, &manifest, numbers).unwrap();
            assert!(read_selection(&mut &sent[..], &manifest).is_err(), "{numbers:?}");
        }
        assert!(select(&manifest, &[4]).is_err());
        // A selection from another list cannot be mixed up with this one.
        let other = list(&mut [source("a", 1), source("b", 2)]).unwrap();
        assert!(read_selection(&mut &sent[..], &other).is_err());
        assert!(read_selection(&mut &sent[..37], &manifest).is_err());
    }

    #[test]
    fn a_received_list_holds_only_the_announced_files() {
        let manifest = |entries| Manifest::new(ROOT.to_owned(), entries).unwrap();
        assert!(check(&manifest(vec![entry("a", FILE), entry("b", FILE)]), 2).is_ok());
        assert!(check(&manifest(vec![entry("a", FILE)]), 2).is_err());
        assert!(check(&manifest(vec![entry("a", Kind::Directory), entry("b", FILE)]), 1).is_err());
        assert!(check(&manifest(vec![entry("a", Kind::Directory), entry("a/b", FILE)]), 1).is_err());
        // These names belong to unfinished transfers.
        assert!(check(&manifest(vec![entry(".onyx-1.part", FILE)]), 1).is_err());
        // The longest possible list fits.
        let files = (0..256)
            .map(|id| entry(&format!("{id:0255}"), FILE))
            .collect();
        assert!(manifest(files).encode().len() <= MAX_LIST_SIZE);
    }
}
