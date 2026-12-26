//! Folders. The application that provides a folder knows its files by identifiers and not by
//! paths, so the core keeps a list of them while the engine works with the manifest.
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use onyx_engine::file_limits::validate_filesize;
use onyx_engine::folder::exclusions::{Applied, Matcher, Rules};
use onyx_engine::folder::{self, Entry, Kind, MAX_ENTRIES, Manifest, check_path};
use onyx_engine::folder_staging::{native, require_bytes};
use onyx_engine::integrity;
use serde::Serialize;
use sha2::{Digest, Sha256};

use super::{Core, Inner, State};
use crate::identity::hex;
use crate::platform::{Node, Place, Platform, Saved};
use crate::storage;
use crate::transfer::{MAX_FILES, Phase, PhaseName, TransferFile, portable_name, unique_name};

/// The list of a received folder, beside the folder. No folder can have such a name.
const CONTENTS: &str = ".onyx-contents";
/// The user interface shows the first of the skipped entries.
const MAX_SHOWN: usize = 100;
/// A list that is older than this is read again before the folder is sent.
const FRESH: Duration = Duration::from_secs(60);
const REPORT_INTERVAL: Duration = Duration::from_millis(250);
/// Larger files are made durable on their own, all others together.
const LARGE: u64 = 16 * 1024 * 1024;
/// Creating a file takes about as long as writing this many bytes. Without it, the progress of
/// a folder with thousands of small files would stand still.
const ENTRY_COST: u64 = 256 * 1024;
/// How long a preview can look into directories that are left out.
const MEASURE_TIME: Duration = Duration::from_secs(4);

/// An entry that cannot be sent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Skipped {
    pub path: String,
    pub reason: String,
}

/// What the rules of the user leave out.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Excluded {
    pub files: u64,
    pub bytes: u64,
    /// Whether the numbers include everything in the directories that are left out.
    pub complete: bool,
    /// Every rule that applied.
    pub rules: Vec<Applied>,
}

/// What is known about a selected folder.
#[derive(Clone, Debug, Default, Serialize)]
pub struct SelectedFolder {
    /// The folder is still being read. The numbers grow.
    pub reading: bool,
    pub files: u32,
    pub skipped: u32,
    pub skipped_entries: Vec<Skipped>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub excluded: Option<Excluded>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

pub(super) struct Listing {
    manifest: Manifest,
    /// The identifiers of the files by their paths in the manifest.
    documents: HashMap<String, String>,
    skipped: Vec<Skipped>,
    /// Nothing if it was not counted.
    excluded: Option<Excluded>,
    read_at: Instant,
}

/// Counts what the rules leave out.
struct Counter<'a> {
    rules: &'a Matcher,
    counts: Vec<(u64, u64)>,
    /// Directories that were not read, with the rule for each of them.
    directories: Vec<(usize, String)>,
}

impl Counter<'_> {
    fn add(&mut self, rule: usize, node: Node) {
        if node.directory {
            self.directories.push((rule, node.id));
        } else {
            self.counts[rule].0 += 1;
            self.counts[rule].1 += node.bytes.unwrap_or_default();
        }
    }

    /// Look into the directories, but not for long. Some storages answer slowly.
    fn finish(
        mut self,
        platform: &dyn Platform,
        tree: &str,
        check: &mut dyn FnMut() -> io::Result<()>,
    ) -> io::Result<Excluded> {
        let deadline = Instant::now() + MEASURE_TIME;
        let mut complete = true;
        while let Some((rule, directory)) = self.directories.pop() {
            check()?;
            if Instant::now() > deadline {
                complete = false;
                break;
            }
            match platform.list_folder(tree, Some(&directory)) {
                Ok(nodes) => nodes.into_iter().for_each(|node| self.add(rule, node)),
                Err(_) => complete = false,
            }
        }
        let rules: Vec<_> = self
            .counts
            .iter()
            .enumerate()
            .filter(|(_, (files, _))| *files > 0)
            .map(|(rule, (files, bytes))| Applied {
                rule: self.rules.label(rule).to_owned(),
                files: *files,
                bytes: *bytes,
            })
            .collect();
        Ok(Excluded {
            files: rules.iter().map(|rule| rule.files).sum(),
            bytes: rules.iter().map(|rule| rule.bytes).sum(),
            complete,
            rules,
        })
    }
}

/// Read a whole folder without what the rules leave out, and count that if the user is going
/// to see it. The check learns how many files and bytes were found.
fn read_listing(
    platform: &dyn Platform,
    tree: &str,
    root: &str,
    exclusions: &Matcher,
    measure: bool,
    check: &mut dyn FnMut(u32, u64) -> io::Result<()>,
) -> io::Result<Listing> {
    let mut entries = Vec::new();
    let mut documents = HashMap::new();
    let mut skipped = Vec::new();
    let mut excluded = Counter {
        rules: exclusions,
        counts: vec![(0, 0); exclusions.len()],
        directories: Vec::new(),
    };
    let (mut visited, mut bytes) = (0, 0);
    let mut pending = vec![(None::<String>, String::new())];
    while let Some((directory, parent)) = pending.pop() {
        check(documents.len() as u32, bytes)?;
        let nodes = match platform.list_folder(tree, directory.as_deref()) {
            Ok(nodes) => nodes,
            Err(error) if parent.is_empty() => return Err(error),
            Err(error) => {
                skipped.push(Skipped {
                    path: parent,
                    reason: error.to_string(),
                });
                continue;
            }
        };
        visited += nodes.len();
        // Skipped entries count as well, which also limits their list.
        if visited > MAX_ENTRIES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("This folder has more than {MAX_ENTRIES} entries."),
            ));
        }
        let mut names = HashSet::new();
        for node in nodes {
            let path = match parent.as_str() {
                "" => node.name.clone(),
                parent => format!("{parent}/{}", node.name),
            };
            if let Some(rule) = exclusions.find(&path, node.directory) {
                excluded.add(rule, node);
                continue;
            }
            let kind = if node.is_virtual {
                Err("This online document is not a file".to_owned())
            } else if let Err(reason) = check_path(&path) {
                Err(reason.to_owned())
            } else if !names.insert(node.name.clone()) {
                // Cloud storages allow this, but no other device could keep both.
                Err("Another entry has the same name".to_owned())
            } else if node.directory {
                Ok(None)
            } else {
                let size = match node.bytes {
                    Some(size) => Some(size),
                    None => regular_size(platform, tree, &node.id),
                };
                size.ok_or_else(|| "The app that provides this file does not tell its size".into())
                    .and_then(|size| match validate_filesize(size) {
                        Ok(()) => Ok(Some(size)),
                        Err(error) => Err(error.to_string()),
                    })
            };
            match kind {
                Err(reason) => skipped.push(Skipped { path, reason }),
                Ok(None) => pending.push((Some(node.id), path)),
                Ok(Some(size)) => {
                    bytes += size;
                    let modified = node.modified;
                    entries.push(Entry {
                        path: path.clone(),
                        kind: Kind::File { size, modified },
                    });
                    documents.insert(path, node.id);
                }
            }
        }
        // Only now it is certain that the directory could be read.
        if !parent.is_empty() {
            entries.push(Entry {
                path: parent,
                kind: Kind::Directory,
            });
        }
    }
    entries.sort_unstable_by(|a, b| a.path.cmp(&b.path));
    skipped.sort_unstable_by(|a, b| a.path.cmp(&b.path));
    let files = documents.len() as u32;
    let excluded = (measure && !exclusions.is_empty())
        .then(|| excluded.finish(platform, tree, &mut || check(files, bytes)))
        .transpose()?;
    Ok(Listing {
        manifest: Manifest::new(root.to_owned(), entries)?,
        documents,
        skipped,
        excluded,
        read_at: Instant::now(),
    })
}

fn regular_size(platform: &dyn Platform, tree: &str, id: &str) -> Option<u64> {
    let file = platform.open_node(tree, id).ok()?;
    file.metadata().ok().filter(fs::Metadata::is_file).map(|metadata| metadata.len())
}

/// Whether the engine can read a file as often and from where it wants.
pub(super) fn is_seekable(file: &mut File) -> bool {
    file.metadata().is_ok_and(|metadata| metadata.is_file()) && file.rewind().is_ok()
}

fn selection_key(id: u64) -> String {
    format!("selection-{id}")
}

impl Core {
    /// Prepare a folder for sending and read it. Nothing is sent before the user has seen
    /// what is in it.
    pub fn add_folder(&self, tree: &str, name: &str) -> Result<(), String> {
        let id = {
            let mut state = self.0.state();
            if state.selection.iter().any(|item| item.uri == tree) {
                return Ok(());
            }
            if state.selection.len() >= MAX_FILES {
                return Err(format!("At most {MAX_FILES} items can be sent together."));
            }
            let name = unique_name(&portable_name(name), &|name| state.is_selected(name));
            let id = state.next_selection();
            state.selection.push(super::SelectedFile {
                id,
                name,
                bytes: None,
                scan: 0,
                uri: tree.to_owned(),
                folder: Some(SelectedFolder {
                    reading: true,
                    ..SelectedFolder::default()
                }),
            });
            self.0.touch(&mut state);
            id
        };
        self.0.start_reading(id).map_err(|error| {
            self.deselect(Some(id));
            error.to_string()
        })
    }

    /// Choose what the selected folders leave out. They are read again.
    pub fn set_exclusions(&self, rules: Rules) -> Result<(), String> {
        rules.compile()?;
        let folders: Vec<_> = {
            let mut state = self.0.state();
            state.exclusions = rules;
            let folders = state.selection.iter_mut().filter_map(|item| {
                item.folder.as_mut()?.reading = true;
                item.scan += 1;
                Some(item.id)
            });
            let folders = folders.collect();
            self.0.touch(&mut state);
            folders
        };
        for id in folders {
            self.0.start_reading(id).map_err(|error| error.to_string())?;
        }
        Ok(())
    }
}

impl State {
    pub(super) fn is_selected(&self, name: &str) -> bool {
        let name = name.to_lowercase();
        self.selection.iter().any(|item| item.name.to_lowercase() == name)
    }

    pub(super) fn next_selection(&mut self) -> u64 {
        self.selections += 1;
        self.selections
    }

    fn selected_folder(&mut self, id: u64) -> Option<&mut super::SelectedFile> {
        self.selection.iter_mut().find(|item| item.id == id && item.folder.is_some())
    }

    /// The folder, unless it is read once more with other rules.
    fn scanned_folder(&mut self, id: u64, scan: u64) -> Option<&mut super::SelectedFile> {
        self.selected_folder(id).filter(|item| item.scan == scan)
    }
}

impl Inner {
    fn listings(&self) -> MutexGuard<'_, HashMap<String, Arc<Listing>>> {
        self.listings.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn forget_listing(&self, key: &str) {
        self.listings().remove(key);
    }

    pub(super) fn forget_selected(&self, id: u64) {
        self.forget_listing(&selection_key(id));
    }

    /// The transfer of a selected folder uses the same list.
    pub(super) fn share_listing(&self, selected: u64, transfer: &str) {
        let mut listings = self.listings();
        if let Some(listing) = listings.get(&selection_key(selected)).cloned() {
            listings.insert(transfer.to_owned(), listing);
        }
    }

    fn start_reading(self: &Arc<Self>, id: u64) -> io::Result<()> {
        let inner = Arc::clone(self);
        thread::Builder::new()
            .name("onyx-scan".to_owned())
            .spawn(move || inner.read_selected(id))
            .map(drop)
    }

    fn read_selected(&self, id: u64) {
        let (tree, name, scan, rules) = {
            let mut state = self.state();
            let rules = state.exclusions.clone();
            let Some(item) = state.selected_folder(id) else {
                return;
            };
            (item.uri.clone(), item.name.clone(), item.scan, rules)
        };
        // They have been checked before.
        let exclusions = rules.compile().unwrap_or_default();
        let mut reported = Instant::now();
        let read = read_listing(&*self.platform, &tree, &name, &exclusions, true, &mut |files, bytes| {
            if reported.elapsed() < REPORT_INTERVAL {
                return Ok(());
            }
            reported = Instant::now();
            let mut state = self.state();
            // The user can remove the folder again before it was read.
            let item = state.scanned_folder(id, scan).ok_or(io::ErrorKind::Interrupted)?;
            item.bytes = Some(bytes);
            if let Some(folder) = &mut item.folder {
                folder.files = files;
            }
            self.touch(&mut state);
            Ok(())
        });
        let mut state = self.state();
        let Some(item) = state.scanned_folder(id, scan) else {
            return;
        };
        match read {
            Ok(listing) => {
                item.bytes = Some(listing.manifest.total_bytes());
                item.folder = Some(SelectedFolder {
                    reading: false,
                    files: listing.documents.len() as u32,
                    skipped: listing.skipped.len() as u32,
                    skipped_entries: listing.skipped.iter().take(MAX_SHOWN).cloned().collect(),
                    excluded: listing.excluded.clone(),
                    error: None,
                });
                self.listings().insert(selection_key(id), Arc::new(listing));
            }
            Err(error) => {
                item.folder = Some(SelectedFolder {
                    error: Some(error.to_string()),
                    ..SelectedFolder::default()
                });
            }
        }
        self.touch(&mut state);
    }

    /// The engine asks for the contents of a folder that it sends.
    pub(super) fn read_folder(
        &self,
        location: &Path,
        exclusions: &Matcher,
        check: &mut dyn FnMut() -> io::Result<()>,
    ) -> io::Result<Manifest> {
        let (id, file) = self.source(location)?;
        let missing = || io::Error::from(io::ErrorKind::NotFound);
        let folder = file.folder.ok_or_else(missing)?;
        let tree = file.source.ok_or_else(missing)?;
        let known = self.listings().get(&id).cloned();
        let listing = match known.filter(|listing| listing.read_at.elapsed() < FRESH) {
            Some(listing) => listing,
            None => {
                // Continuing uses the rules with which the transfer has started.
                let platform = &*self.platform;
                let read = read_listing(platform, &tree, &file.name, exclusions, false, &mut |_, _| {
                    check()
                })?;
                let listing = Arc::new(read);
                self.listings().insert(id, Arc::clone(&listing));
                listing
            }
        };
        if listing.skipped.len() > folder.skipped as usize {
            // The user has not agreed to leave these out.
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "Some items of “{}” cannot be read any more. Select the folder again.",
                    file.name
                ),
            ));
        }
        Ok(listing.manifest.clone())
    }

    pub(super) fn open_folder_file(
        &self,
        location: &Path,
        file: &folder::File<'_>,
    ) -> io::Result<File> {
        let missing = || io::Error::from(io::ErrorKind::NotFound);
        let (id, source) = self.source(location)?;
        let tree = source.source.ok_or_else(missing)?;
        let listing = self.listings().get(&id).cloned().ok_or_else(missing)?;
        let document = listing.documents.get(file.path).ok_or_else(missing)?;
        let mut opened = self.platform.open_node(&tree, document)?;
        if is_seekable(&mut opened) {
            return Ok(opened);
        }
        // Files from a cloud storage can be read only once. The copy has no name, so it
        // disappears with the last use.
        require_bytes(&self.outbox, file.size).map_err(|failure| failure.error)?;
        let mut copy = tempfile::tempfile_in(&self.outbox)?;
        io::copy(&mut opened.take(file.size + 1), &mut copy)?;
        copy.rewind()?;
        Ok(copy)
    }

    /// Give a received folder to the place that the user has chosen.
    pub(super) fn export_folder(
        &self,
        id: &str,
        index: usize,
        file: &TransferFile,
        place: &Place,
    ) -> io::Result<(Saved, bool)> {
        let directory = file.directory.as_deref().unwrap_or(Path::new(""));
        let (manifest, digests) = read_contents(&directory.join(CONTENTS))?;
        let root = directory.join(&file.name);
        let export = self.platform.begin_folder(place, &file.name)?;
        self.set_export(id, index, &export.uri);
        let mut saver = Saver {
            inner: self,
            id,
            total: manifest.total_bytes()
                + ENTRY_COST * (manifest.directories().count() + manifest.files().count()) as u64,
            done: 0,
            reported: Instant::now(),
        };
        saver.report();
        let saved = (|| {
            for path in manifest.directories() {
                match &export.path {
                    Some(export) => fs::create_dir(native(export, path))?,
                    None => self.platform.add_directory(&export.uri, path)?,
                }
                saver.advance(ENTRY_COST);
            }
            for (file, sha256) in manifest.files().zip(&digests) {
                let source = File::open(native(&root, file.path))?;
                let mut copy = match &export.path {
                    Some(export) => File::create_new(native(export, file.path))?,
                    None => self.platform.add_file(&export.uri, file.path)?,
                };
                copy_verified(source, &mut copy, Some(&hex(sha256)), &mut |bytes| {
                    saver.advance(bytes);
                })
                .map_err(|error| {
                    io::Error::new(error.kind(), format!("“{}”: {error}", file.path))
                })?;
                if file.size >= LARGE {
                    copy.sync_all()?;
                }
                set_modified(&copy, file.modified);
                saver.advance(ENTRY_COST);
            }
            // The private folder is deleted afterwards, so the copy must be on the disk.
            sync_all();
            self.platform.finish_folder(place, &export.uri, &file.name)
        })();
        if saved.is_ok()
            && let Err(error) = integrity::write_record(&self.records, id, &manifest, &digests)
        {
            // The folder is complete. It only cannot be checked later.
            eprintln!("Cannot save the digests of a received folder: {error}");
        }
        saved
            .map(|saved| (saved, export.atomic))
            .inspect_err(|_| self.platform.discard_folder(&export.uri))
    }
}

struct Saver<'a> {
    inner: &'a Inner,
    id: &'a str,
    total: u64,
    done: u64,
    reported: Instant,
}

impl Saver<'_> {
    fn advance(&mut self, bytes: u64) {
        self.done += bytes;
        if self.reported.elapsed() >= REPORT_INTERVAL {
            self.reported = Instant::now();
            self.report();
        }
    }

    fn report(&self) {
        let mut state = self.inner.state();
        if let Some(transfer) = state.transfer(self.id) {
            transfer.phase = Some(Phase {
                name: PhaseName::Saving,
                done: self.done,
                total: self.total,
            });
            self.inner.touch_progress(&mut state);
        }
    }
}

/// Keep the digests of a received folder until its files have been saved.
pub(super) fn write_contents(
    directory: &Path,
    manifest: &Manifest,
    digests: &[[u8; 32]],
) -> io::Result<()> {
    let encoded = manifest.encode();
    let mut data = (encoded.len() as u32).to_be_bytes().to_vec();
    data.extend(encoded);
    data.extend(digests.as_flattened());
    storage::write(&directory.join(CONTENTS), &data)
}

fn read_contents(path: &Path) -> io::Result<(Manifest, Vec<[u8; 32]>)> {
    let damaged = || {
        io::Error::new(io::ErrorKind::InvalidData, "The list of the received files is damaged")
    };
    let data = fs::read(path).map_err(|_| damaged())?;
    let (length, rest) = data.split_first_chunk().ok_or_else(damaged)?;
    let length = u32::from_be_bytes(*length) as usize;
    let (encoded, digests) = rest.split_at_checked(length).ok_or_else(damaged)?;
    let manifest = Manifest::decode(encoded)?;
    let (digests, left) = digests.as_chunks::<32>();
    if !left.is_empty() || digests.len() != manifest.files().count() {
        return Err(damaged());
    }
    Ok((manifest, digests.to_vec()))
}

/// The data must still be what the engine has verified.
pub(super) fn copy_verified(
    mut source: File,
    target: &mut File,
    sha256: Option<&str>,
    copied: &mut dyn FnMut(u64),
) -> io::Result<()> {
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; 256 * 1024];
    loop {
        let length = source.read(&mut buffer)?;
        if length == 0 {
            break;
        }
        hasher.update(&buffer[..length]);
        target.write_all(&buffer[..length])?;
        copied(length as u64);
    }
    if sha256.is_some_and(|expected| expected != hex(&hasher.finalize())) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "The file was damaged on this device",
        ));
    }
    Ok(())
}

/// Not every place can store every time, and the time is not essential.
fn set_modified(file: &File, milliseconds: i64) {
    let distance = Duration::from_millis(milliseconds.unsigned_abs());
    let time: Option<SystemTime> = match milliseconds {
        0 => None,
        1.. => UNIX_EPOCH.checked_add(distance),
        _ => UNIX_EPOCH.checked_sub(distance),
    };
    if let Some(time) = time {
        let _ = file.set_modified(time);
    }
}

/// Wait until everything is on the disk. For thousands of small files, this is much faster
/// than waiting for each of them.
fn sync_all() {
    #[cfg(unix)]
    // SAFETY: The call has no arguments and cannot fail.
    unsafe {
        libc::sync();
    }
}

/// The paths below which the engine looks for sources. They do not exist.
pub(super) fn source_location(data: &Path, id: &str, index: usize) -> PathBuf {
    data.join("sources").join(id).join(index.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{STREAM_FILE, TestPlatform};

    #[test]
    fn a_folder_is_read_completely_and_reports_what_it_leaves_out() {
        let root = tempfile::tempdir().unwrap();
        let tree = root.path().join("tree");
        fs::create_dir_all(tree.join("a/b/empty")).unwrap();
        fs::write(tree.join("a/b/Zażółć 東京.txt"), b"12345").unwrap();
        fs::write(tree.join("a.txt"), b"1").unwrap();
        fs::write(tree.join(STREAM_FILE), b"123").unwrap();
        fs::write(tree.join("CON"), b"").unwrap_or_default();
        let platform = TestPlatform::new(root.path());
        let all = &Matcher::default();
        let mut checks = 0;
        let listing = read_listing(&platform, tree.to_str().unwrap(), "Tree", all, false, &mut |_, _| {
            checks += 1;
            Ok(())
        })
        .unwrap();
        let directories: Vec<_> = listing.manifest.directories().collect();
        assert_eq!(directories, ["a", "a/b", "a/b/empty"]);
        let files: Vec<_> = listing.manifest.files().map(|file| file.path).collect();
        assert_eq!(files, ["a.txt", "a/b/Zażółć 東京.txt", STREAM_FILE]);
        assert_eq!(listing.manifest.total_bytes(), 9);
        assert_eq!(listing.documents.len(), 3);
        assert_eq!(checks, 4);
        if cfg!(unix) {
            assert_eq!(listing.skipped[0].path, "CON");
        }
        // Reading it again must give the same manifest, or nothing could be continued.
        let again = read_listing(&platform, tree.to_str().unwrap(), "Tree", all, false, &mut |_, _| Ok(()));
        assert_eq!(again.unwrap().manifest, listing.manifest);
        let stop = &mut |_, _| Err(io::ErrorKind::Interrupted.into());
        assert!(read_listing(&platform, tree.to_str().unwrap(), "Tree", all, false, stop).is_err());
    }

    #[test]
    fn rules_leave_out_files_and_tell_how_much() {
        let root = tempfile::tempdir().unwrap();
        let tree = root.path().join("tree");
        fs::create_dir_all(tree.join("target/debug")).unwrap();
        fs::create_dir(tree.join("src")).unwrap();
        fs::write(tree.join("target/debug/app"), b"1234").unwrap();
        fs::write(tree.join("target/note"), b"12").unwrap();
        fs::write(tree.join("src/main.rs"), b"12345").unwrap();
        fs::write(tree.join("src/old.log"), b"123").unwrap();
        let platform = TestPlatform::new(root.path());
        let rules = Rules {
            directories: vec!["target".to_owned()],
            extensions: vec!["log".to_owned()],
            ..Rules::default()
        };
        let rules = rules.compile().unwrap();
        let read = |measure| {
            let tree = tree.to_str().unwrap();
            read_listing(&platform, tree, "Tree", &rules, measure, &mut |_, _| Ok(())).unwrap()
        };
        let listing = read(true);
        let files: Vec<_> = listing.manifest.files().map(|file| file.path).collect();
        assert_eq!(files, ["src/main.rs"]);
        assert_eq!(listing.manifest.directories().collect::<Vec<_>>(), ["src"]);
        let excluded = listing.excluded.unwrap();
        assert_eq!((excluded.files, excluded.bytes, excluded.complete), (3, 9, true));
        assert_eq!(excluded.rules.len(), 2);
        assert!(read(false).excluded.is_none());
    }

    #[test]
    fn the_list_of_a_received_folder_survives_a_restart_but_no_damage() {
        let directory = tempfile::tempdir().unwrap();
        let file = |path: &str| Entry {
            path: path.to_owned(),
            kind: Kind::File { size: 1, modified: 2 },
        };
        let manifest = Manifest::new("Root".to_owned(), vec![file("a"), file("b")]).unwrap();
        let digests = [[1; 32], [2; 32]];
        write_contents(directory.path(), &manifest, &digests).unwrap();
        let path = directory.path().join(CONTENTS);
        assert_eq!(read_contents(&path).unwrap(), (manifest, digests.to_vec()));
        let data = fs::read(&path).unwrap();
        for damaged in [&data[..data.len() - 1], &data[..data.len() - 32], &data[..3]] {
            fs::write(&path, damaged).unwrap();
            assert!(read_contents(&path).is_err());
        }
    }
}
