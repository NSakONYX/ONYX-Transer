//! Earlier versions of a folder on this phone. A Smart Folder Update takes identical files from
//! one of them, which is only read. The new version is always a folder of its own.
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io;
use std::path::Path;
use std::sync::Arc;

use onyx_engine::folder::{self, Manifest};
use onyx_engine::folder_update::Found;
use onyx_engine::host::Earlier;
use serde::Serialize;

use super::folders::is_seekable;
use super::{Core, Inner, State};
use crate::platform::{Platform, SaveTarget};
use crate::transfer::{Direction, Status, Transfer, TransferFile};

/// How many versions the user can choose from.
const LISTED: usize = 8;
/// Many of the received folders may have been deleted since.
const CHECKED: usize = 32;

/// A folder that a request can be based on.
#[derive(Clone, Debug, Serialize)]
pub struct Version {
    pub name: String,
    /// Where it was saved. Nothing for a folder that the user has just picked.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<SaveTarget>,
    pub subfolder: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub received_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub files: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bytes: Option<u64>,
    #[serde(skip)]
    pub(super) uri: String,
}

impl Version {
    /// The access to such a folder is only for this request.
    pub(super) fn is_picked(&self) -> bool {
        self.received_at.is_none()
    }
}

impl TransferFile {
    /// Whether this folder arrived under the given name. The saved one can have a number.
    fn was_offered_as(&self, name: &str) -> bool {
        let Some(folder) = &self.folder else {
            return false;
        };
        match &folder.offered {
            Some(offered) => offered == name,
            // Older versions of the application did not keep the original name.
            None => self.name == name || without_number(&self.name) == Some(name),
        }
    }
}

/// The name before a number that was added because the name was taken.
fn without_number(name: &str) -> Option<&str> {
    let (stem, number) = name.strip_suffix(')')?.rsplit_once(" (")?;
    (!number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit())).then_some(stem)
}

fn version_of(transfer: &Transfer, peer_id: &str, name: &str) -> Option<Version> {
    let known = transfer.direction == Direction::Receive
        && transfer.status == Status::Completed
        && transfer.peer_id == peer_id;
    let file = transfer.files.first().filter(|file| known && file.was_offered_as(name))?;
    Some(Version {
        name: file.name.clone(),
        target: Some(transfer.target.clone().unwrap_or_default()),
        subfolder: file.subfolder.clone(),
        received_at: Some(transfer.finished_at.clone().unwrap_or_default()),
        files: file.folder.as_ref().map(|folder| folder.files),
        bytes: Some(file.bytes),
        uri: file.uri.clone()?,
    })
}

impl Core {
    /// Offer a folder that the user has picked as the earlier version for a request. Returns
    /// its position among the versions.
    pub fn add_version(&self, request: u64, uri: &str, name: &str) -> Result<usize, String> {
        let added = {
            let mut state = self.0.state();
            let request = state.requests.iter_mut().find(|other| {
                other.id == request && !other.answered && other.is_new_update()
            });
            if let Some(request) = request {
                let known = request.versions.iter().position(|version| version.uri == uri);
                let position = known.unwrap_or(request.versions.len());
                if known.is_none() {
                    request.versions.push(Version {
                        name: name.to_owned(),
                        target: None,
                        subfolder: String::new(),
                        received_at: None,
                        files: None,
                        bytes: None,
                        uri: uri.to_owned(),
                    });
                }
                self.0.touch(&mut state);
                Ok(position)
            } else {
                state.released.push(uri.to_owned());
                Err("This request has ended.".to_owned())
            }
        };
        self.0.release_unused();
        added
    }
}

impl State {
    pub(super) fn is_offered(&self, uri: &str) -> bool {
        let mut versions = self.requests.iter().flat_map(|request| &request.versions);
        versions.any(|version| version.uri == uri)
    }
}

impl Inner {
    /// The received versions of a folder that still exist, the newest first.
    pub(super) fn folder_versions(&self, peer_id: &str, name: &str) -> Vec<Version> {
        let mut known = HashSet::new();
        let versions: Vec<_> = {
            let state = self.state();
            let versions = state.history.iter();
            versions
                .filter_map(|transfer| version_of(transfer, peer_id, name))
                .filter(|version| known.insert(version.uri.clone()))
                .take(CHECKED)
                .collect()
        };
        versions.into_iter().filter(|version| self.has_folder(&version.uri)).take(LISTED).collect()
    }

    fn has_folder(&self, uri: &str) -> bool {
        match self.platform.saved_path(uri) {
            Some(path) => path.is_dir(),
            None => self.platform.list_folder(uri, None).is_ok(),
        }
    }

    /// The engine asks for the folder that the user has chosen.
    pub(super) fn open_base(
        &self,
        location: &Path,
        manifest: &Manifest,
        check: &mut dyn FnMut() -> io::Result<()>,
    ) -> io::Result<Earlier> {
        let uri = location.to_str().ok_or(io::ErrorKind::InvalidInput)?.to_owned();
        if let Some(path) = self.platform.saved_path(&uri) {
            return Ok(Earlier::Directory(path));
        }
        let platform = Arc::clone(&self.platform);
        let documents = find_documents(&*platform, &uri, manifest, check)?;
        Ok(Earlier::Files(Box::new(move |file| {
            let document = documents.get(file.path).ok_or(Found::New)?;
            open_document(&*platform, &uri, document, file)
        })))
    }
}

struct Document {
    id: String,
    /// Unknown to some applications that provide files.
    bytes: Option<u64>,
}

/// Find the files that have the path of an offered one. Nothing else of the folder matters, so
/// its other directories are not even listed.
fn find_documents(
    platform: &dyn Platform,
    tree: &str,
    manifest: &Manifest,
    check: &mut dyn FnMut() -> io::Result<()>,
) -> io::Result<HashMap<String, Document>> {
    let directories: HashSet<_> = manifest.directories().collect();
    let files: HashSet<_> = manifest.files().map(|file| file.path).collect();
    let mut found = HashMap::new();
    let mut pending = vec![(None::<String>, String::new())];
    while let Some((directory, parent)) = pending.pop() {
        check()?;
        let nodes = match platform.list_folder(tree, directory.as_deref()) {
            Ok(nodes) => nodes,
            Err(error) if parent.is_empty() => return Err(error),
            // What cannot be read is transferred like something new.
            Err(_) => continue,
        };
        for node in nodes {
            let path = match parent.as_str() {
                "" => node.name,
                parent => format!("{parent}/{}", node.name),
            };
            if node.directory {
                if directories.contains(path.as_str()) {
                    pending.push((Some(node.id), path));
                }
            } else if files.contains(path.as_str()) && !node.is_virtual {
                found.entry(path).or_insert(Document { id: node.id, bytes: node.bytes });
            }
        }
    }
    Ok(found)
}

fn open_document(
    platform: &dyn Platform,
    tree: &str,
    document: &Document,
    file: &folder::File<'_>,
) -> Result<File, Found> {
    if document.bytes.is_some_and(|bytes| bytes != file.size) {
        return Err(Found::Changed);
    }
    let mut opened = platform.open_node(tree, &document.id).map_err(|_| Found::Changed)?;
    // A stream comes from an online storage. The other device is the better source then.
    let same_size = opened.metadata().is_ok_and(|metadata| metadata.len() == file.size);
    if same_size && is_seekable(&mut opened) { Ok(opened) } else { Err(Found::Changed) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{STREAM_FILE, TestPlatform};
    use crate::transfer::Folder;
    use onyx_engine::folder::{Entry, Kind};
    use std::fs;

    fn received(name: &str, offered: Option<&str>) -> Transfer {
        let folder = Folder { files: 3, offered: offered.map(str::to_owned), ..Folder::default() };
        let mut file = TransferFile::new(name, 5);
        file.folder = Some(folder);
        file.uri = Some(format!("/{name}"));
        let mut transfer =
            Transfer::new(String::new(), Direction::Receive, "peer", "Peer", vec![file]);
        transfer.status = Status::Completed;
        transfer
    }

    #[test]
    fn a_version_belongs_to_the_same_folder_of_the_same_device() {
        let is_version = |transfer: &Transfer| version_of(transfer, "peer", "Photos").is_some();
        for (name, offered, expected) in [
            ("Photos", None, true),
            ("Photos (2)", None, true),
            ("Photos (2)", Some("Photos"), true),
            ("Photos (2)", Some("Photos (2)"), false),
            ("Photos (x)", None, false),
            ("Photos ()", None, false),
            ("Other", None, false),
        ] {
            assert_eq!(is_version(&received(name, offered)), expected, "{name} {offered:?}");
        }
        let mut transfer = received("Photos", None);
        transfer.peer_id = "another".to_owned();
        assert!(!is_version(&transfer));
        transfer = received("Photos", None);
        transfer.direction = Direction::Send;
        assert!(!is_version(&transfer));
        transfer = received("Photos", None);
        transfer.status = Status::Failed;
        assert!(!is_version(&transfer));
        transfer = received("Photos", None);
        transfer.files[0].folder = None;
        assert!(!is_version(&transfer));
    }

    #[test]
    fn only_readable_files_with_an_offered_path_and_size_are_used() {
        let root = tempfile::tempdir().unwrap();
        let tree = root.path().join("tree");
        for directory in ["a", "private"] {
            fs::create_dir_all(tree.join(directory)).unwrap();
            fs::write(tree.join(directory).join("same.txt"), b"12345").unwrap();
        }
        fs::write(tree.join("a/size.txt"), b"1").unwrap();
        fs::write(tree.join(STREAM_FILE), b"12345").unwrap();
        let entry = |path: &str, kind| Entry { path: path.to_owned(), kind };
        let file = |path| entry(path, Kind::File { size: 5, modified: 0 });
        let entries = vec![
            entry("a", Kind::Directory),
            file("a/missing.txt"),
            file("a/same.txt"),
            file("a/size.txt"),
            file(STREAM_FILE),
        ];
        let manifest = Manifest::new("Root".to_owned(), entries).unwrap();
        let platform = TestPlatform::new(root.path());
        let tree = tree.to_str().unwrap();
        let mut listed = 0;
        let documents = find_documents(&platform, tree, &manifest, &mut || {
            listed += 1;
            Ok(())
        })
        .unwrap();
        assert_eq!(listed, 2);
        let found = |path: &str| {
            let file = manifest.files().find(|file| file.path == path).unwrap();
            documents.get(path).map_or(Found::New, |document| {
                let opened = open_document(&platform, tree, document, &file);
                opened.map_or_else(|found| found, |_| Found::Identical)
            })
        };
        assert_eq!(found("a/missing.txt"), Found::New);
        assert_eq!(found("a/same.txt"), Found::Identical);
        assert_eq!(found("a/size.txt"), Found::Changed);
        if cfg!(unix) {
            assert_eq!(found(STREAM_FILE), Found::Changed);
        }
        let stop = &mut || Err(io::ErrorKind::ConnectionReset.into());
        assert!(find_documents(&platform, tree, &manifest, stop).is_err());
        assert!(find_documents(&platform, "missing", &manifest, &mut || Ok(())).is_err());
    }
}
