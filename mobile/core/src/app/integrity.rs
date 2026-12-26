//! Comparing received files with the digests from their transfer. This only reads.
use std::collections::HashMap;
use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;

use onyx_engine::folder::{MAX_ENTRIES, Manifest};
use onyx_engine::integrity::{self, Checker, NO_DIGESTS, Report};
use serde::Serialize;

use super::{Core, Inner, State};
use crate::network::now;
use crate::platform::Platform;
use crate::transfer::{Direction, FileStatus, Integrity, Transfer, TransferFile};

/// How many of the additional files a report names.
const LISTED: usize = 50;

/// A comparison that is running.
#[derive(Clone, Debug, Serialize)]
pub struct IntegrityCheck {
    pub transfer_id: String,
    pub done_bytes: u64,
    pub total_bytes: u64,
    #[serde(skip)]
    cancelled: Arc<AtomicBool>,
}

type Check<'a> = &'a mut dyn FnMut() -> io::Result<()>;
type Progress<'a> = &'a mut dyn FnMut(u64, u64);

impl Core {
    /// Compare what was received with the digests from the transfer.
    pub fn verify(&self, id: &str) -> Result<(), String> {
        let cancelled = Arc::new(AtomicBool::new(false));
        let transfer = {
            let mut state = self.0.state();
            if state.integrity.is_some() {
                return Err("Another check is still running.".to_owned());
            }
            let transfer = state.history.iter().find(|transfer| transfer.id == id).cloned();
            let transfer = transfer.ok_or("This transfer is not in the history any more.")?;
            if transfer.direction != Direction::Receive || !transfer.has(FileStatus::Done) {
                return Err("Only received files can be checked.".to_owned());
            }
            state.integrity = Some(IntegrityCheck {
                transfer_id: id.to_owned(),
                done_bytes: 0,
                total_bytes: transfer.total_bytes(),
                cancelled: Arc::clone(&cancelled),
            });
            self.0.touch(&mut state);
            transfer
        };
        let inner = Arc::clone(&self.0);
        let started = thread::Builder::new().name("onyx-verify".to_owned()).spawn(move || {
            let result = inner.compare(&transfer, &mut || {
                if cancelled.load(Ordering::Relaxed) {
                    return Err(io::ErrorKind::Interrupted.into());
                }
                Ok(())
            });
            let mut state = inner.state();
            state.integrity = None;
            // Whoever cancels a check keeps the earlier result.
            if !cancelled.load(Ordering::Relaxed) {
                let report = result.unwrap_or_else(|error| Report::unable(error.to_string()));
                inner.save_report(&mut state, &transfer.id, &report);
            }
            inner.touch(&mut state);
        });
        started.map(drop).map_err(|error| {
            self.0.state().integrity = None;
            error.to_string()
        })
    }

    pub fn cancel_verify(&self) {
        if let Some(check) = &self.0.state().integrity {
            check.cancelled.store(true, Ordering::Relaxed);
        }
    }
}

impl Inner {
    fn save_report(&self, state: &mut State, id: &str, report: &Report) {
        let Some(transfer) = state.history.iter_mut().find(|transfer| transfer.id == id) else {
            return;
        };
        transfer.integrity = serde_json::to_value(report)
            .ok()
            .map(|report| Integrity { checked_at: now(), report });
        self.save_history(state);
    }

    fn compare(&self, transfer: &Transfer, check: Check<'_>) -> io::Result<Report> {
        let files: Vec<_> =
            transfer.files.iter().filter(|file| file.status == FileStatus::Done).collect();
        let progress: Progress<'_> = &mut |done, total| {
            let mut state = self.state();
            if let Some(check) = &mut state.integrity {
                (check.done_bytes, check.total_bytes) = (done, total);
            }
            self.touch(&mut state);
        };
        if let [file] = files[..]
            && file.folder.is_some()
        {
            return self.compare_folder(&transfer.id, file, check, progress);
        }
        let Some(digests) = files
            .iter()
            .map(|file| file.sha256.as_deref().and_then(integrity::read_digest))
            .collect::<Option<Vec<_>>>()
        else {
            return Ok(Report::unable(NO_DIGESTS));
        };
        let mut report = Report::default();
        let total = files.iter().map(|file| file.bytes).sum();
        let mut checker = Checker::new(total, check, progress);
        for (file, digest) in files.iter().zip(&digests) {
            let uri = file.uri.as_deref().unwrap_or_default();
            let opened = self.platform.open_document(uri);
            checker.compare(&mut report, &file.name, file.bytes, digest, opened)?;
        }
        Ok(integrity::conclude(report))
    }

    fn compare_folder(
        &self,
        id: &str,
        file: &TransferFile,
        check: Check<'_>,
        progress: Progress<'_>,
    ) -> io::Result<Report> {
        let (manifest, digests) = match integrity::read_record(&self.records, id) {
            Ok(record) => record,
            Err(error) => {
                eprintln!("Cannot read the digests of a folder: {error}");
                // Hashing the current files would tell nothing about the original ones.
                return Ok(Report::unable(NO_DIGESTS));
            }
        };
        let uri = file.uri.as_deref().unwrap_or_default();
        if let Some(path) = self.platform.saved_path(uri) {
            let mut report = integrity::check_folder(&path, &manifest, &digests, check, progress)?;
            // The system hides what other applications have added there.
            report.extra = None;
            report.extra_names.clear();
            return Ok(report);
        }
        let documents = match list_documents(&*self.platform, uri, check) {
            Ok(documents) => documents,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                let missing = manifest.files().count().max(1) as u64;
                return Ok(integrity::conclude(Report { missing, ..Report::default() }));
            }
            Err(error) => return Err(error),
        };
        let mut report = Report::default();
        let mut checker = Checker::new(manifest.total_bytes(), check, progress);
        for (file, digest) in manifest.files().zip(&digests) {
            let opened = match documents.files.get(file.path) {
                Some(document) => self.platform.open_node(uri, document),
                None => Err(documents.reason(file.path)),
            };
            checker.compare(&mut report, file.path, file.size, digest, opened)?;
        }
        documents.count_extra(&manifest, &mut report);
        Ok(integrity::conclude(report))
    }

    /// Delete the digests of folders that are not in the history any more.
    pub(super) fn remove_old_records(&self) {
        let known: Vec<String> = {
            let state = self.state();
            let transfers = state.history.iter().chain(&state.transfers);
            transfers.map(|transfer| transfer.id.clone()).collect()
        };
        for entry in std::fs::read_dir(&self.records).into_iter().flatten().flatten() {
            let path = entry.path();
            let id = path.file_stem().and_then(|name| name.to_str());
            if id.is_some_and(|id| !known.iter().any(|other| other == id)) {
                let _ = std::fs::remove_file(path);
            }
        }
    }
}

struct Documents {
    /// The identifiers of the files by their paths in the folder.
    files: HashMap<String, String>,
    /// Directories that could not be read.
    unreadable: Vec<PathBuf>,
}

impl Documents {
    /// Why a file was not found.
    fn reason(&self, path: &str) -> io::Error {
        let hidden = self.unreadable.iter().any(|parent| std::path::Path::new(path).starts_with(parent));
        if hidden { io::ErrorKind::PermissionDenied } else { io::ErrorKind::NotFound }.into()
    }

    fn count_extra(&self, manifest: &Manifest, report: &mut Report) {
        if !self.unreadable.is_empty() {
            return;
        }
        let known: std::collections::HashSet<_> = manifest.files().map(|file| file.path).collect();
        let mut extra: Vec<_> =
            self.files.keys().filter(|path| !known.contains(path.as_str())).cloned().collect();
        extra.sort_unstable();
        report.extra = Some(extra.len() as u64);
        extra.truncate(LISTED);
        report.extra_names = extra;
    }
}

/// List all files in a saved folder that has no path.
fn list_documents(platform: &dyn Platform, uri: &str, check: Check<'_>) -> io::Result<Documents> {
    let mut found = Documents { files: HashMap::new(), unreadable: Vec::new() };
    let mut visited = 0;
    let mut pending = vec![(None::<String>, String::new())];
    while let Some((directory, parent)) = pending.pop() {
        check()?;
        let nodes = match platform.list_folder(uri, directory.as_deref()) {
            Ok(nodes) => nodes,
            Err(error) if parent.is_empty() => return Err(error),
            Err(_) => {
                found.unreadable.push(PathBuf::from(parent));
                continue;
            }
        };
        visited += nodes.len();
        if visited > 2 * MAX_ENTRIES {
            return Err(io::Error::other("The folder has too many entries now."));
        }
        for node in nodes {
            let path = match parent.as_str() {
                "" => node.name,
                parent => format!("{parent}/{}", node.name),
            };
            if node.directory {
                pending.push((Some(node.id), path));
            } else {
                found.files.insert(path, node.id);
            }
        }
    }
    Ok(found)
}
