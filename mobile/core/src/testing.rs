//! A platform for tests on a computer. It keeps files in ordinary directories.
use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::UNIX_EPOCH;

use zeroize::Zeroizing;

use crate::platform::{
    Activity, Conditions, Export, FolderExport, Node, Notice, Place, Platform, SaveTarget, Saved,
};

pub struct TestPlatform {
    downloads: PathBuf,
    /// What the user would see outside of the application.
    pub notices: Mutex<Vec<Notice>>,
    pub activity: Mutex<Option<Activity>>,
    pub conditions: Mutex<Conditions>,
    released: Mutex<Vec<String>>,
}

fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(PoisonError::into_inner)
}

fn free_name(directory: &Path, name: &str) -> String {
    let (stem, extension) = match name.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() => (stem, format!(".{extension}")),
        _ => (name, String::new()),
    };
    let numbered = (1..).map(|number| format!("{stem} ({number}){extension}"));
    std::iter::once(name.to_owned())
        .chain(numbered)
        .find(|name| !directory.join(name).exists())
        .unwrap_or_default()
}

/// A file that can be read only once.
fn stream(path: &Path) -> io::Result<File> {
    let mut source = File::open(path)?;
    let (reader, mut writer) = io::pipe()?;
    thread::spawn(move || io::copy(&mut source, &mut writer));
    #[cfg(unix)]
    let reader = std::os::fd::OwnedFd::from(reader);
    #[cfg(windows)]
    let reader = std::os::windows::io::OwnedHandle::from(reader);
    Ok(File::from(reader))
}

impl TestPlatform {
    /// Exported files appear in this directory.
    pub fn new(downloads: &Path) -> Self {
        Self {
            downloads: downloads.to_owned(),
            notices: Mutex::default(),
            activity: Mutex::default(),
            conditions: Mutex::default(),
            released: Mutex::default(),
        }
    }

    /// The documents and folders that the core does not need any more.
    pub fn released(&self) -> Vec<String> {
        lock(&self.released).clone()
    }

    fn root(&self, target: &SaveTarget) -> PathBuf {
        match target {
            SaveTarget::Downloads => self.downloads.clone(),
            SaveTarget::Folder { uri, .. } => PathBuf::from(uri),
        }
    }

    fn directory(&self, place: &Place) -> io::Result<PathBuf> {
        let root = self.root(&place.target);
        // The target itself is never created.
        fs::read_dir(&root)?;
        let directory = root.join(&place.folder);
        fs::create_dir_all(&directory)?;
        Ok(directory)
    }
}

/// A document with this prefix can be read only once, like one from a cloud storage.
pub const STREAM: &str = "stream:";
/// The same for a file with this name in a folder.
pub const STREAM_FILE: &str = "cloud stream.bin";

/// Stands for the encryption with a key of the system.
const SEAL: &[u8] = b"sealed for a test:";

fn flip(data: &[u8]) -> Vec<u8> {
    data.iter().map(|byte| !byte).collect()
}

impl Platform for TestPlatform {
    fn seal(&self, secret: &[u8]) -> io::Result<Vec<u8>> {
        Ok([SEAL, &flip(secret)].concat())
    }

    fn unseal(&self, sealed: &[u8]) -> io::Result<Zeroizing<Vec<u8>>> {
        sealed
            .strip_prefix(SEAL)
            .map(|secret| Zeroizing::new(flip(secret)))
            .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidData))
    }

    fn open_document(&self, uri: &str) -> io::Result<File> {
        let Some(path) = uri.strip_prefix(STREAM) else {
            return File::open(uri);
        };
        stream(Path::new(path))
    }

    fn release_document(&self, uri: &str) {
        lock(&self.released).push(uri.to_owned());
    }

    fn list_folder(&self, tree: &str, directory: Option<&str>) -> io::Result<Vec<Node>> {
        let mut nodes = Vec::new();
        for entry in fs::read_dir(directory.unwrap_or(tree))? {
            let entry = entry?;
            let metadata = entry.metadata()?;
            let modified = metadata.modified()?.duration_since(UNIX_EPOCH).unwrap_or_default();
            nodes.push(Node {
                id: entry.path().to_string_lossy().into_owned(),
                name: entry.file_name().to_string_lossy().into_owned(),
                directory: metadata.is_dir(),
                bytes: Some(metadata.len()),
                modified: modified.as_millis() as i64,
                is_virtual: false,
            });
        }
        Ok(nodes)
    }

    fn open_node(&self, _: &str, id: &str) -> io::Result<File> {
        // Windows reports a pipe as an ordinary file.
        if cfg!(unix) && id.ends_with(STREAM_FILE) { stream(Path::new(id)) } else { File::open(id) }
    }

    fn begin_export(&self, place: &Place, name: &str) -> io::Result<Export> {
        let path = self.directory(place)?.join(format!("{name}.pending"));
        let file = OpenOptions::new().write(true).create_new(true).open(&path)?;
        Ok(Export {
            uri: path.to_string_lossy().into_owned(),
            file,
        })
    }

    fn finish_export(&self, place: &Place, uri: &str, name: &str) -> io::Result<Saved> {
        let directory = self.directory(place)?;
        let free = free_name(&directory, name);
        let path = directory.join(&free);
        fs::rename(uri, &path)?;
        Ok(Saved {
            uri: path.to_string_lossy().into_owned(),
            name: free,
        })
    }

    fn discard_export(&self, uri: &str) {
        let _ = fs::remove_file(uri);
    }

    /// The downloads stand for a place with paths, all others for one without them.
    fn begin_folder(&self, place: &Place, name: &str) -> io::Result<FolderExport> {
        let path = self.directory(place)?.join(format!("{name}.pending"));
        fs::create_dir(&path)?;
        Ok(FolderExport {
            uri: path.to_string_lossy().into_owned(),
            path: (place.target == SaveTarget::Downloads).then_some(path),
            atomic: true,
        })
    }

    fn add_directory(&self, folder: &str, path: &str) -> io::Result<()> {
        fs::create_dir(Path::new(folder).join(path))
    }

    fn add_file(&self, folder: &str, path: &str) -> io::Result<File> {
        File::create_new(Path::new(folder).join(path))
    }

    fn finish_folder(&self, place: &Place, uri: &str, name: &str) -> io::Result<Saved> {
        self.finish_export(place, uri, name)
    }

    fn discard_folder(&self, uri: &str) {
        let _ = fs::remove_dir_all(uri);
    }

    fn saved_path(&self, uri: &str) -> Option<PathBuf> {
        Path::new(uri).starts_with(&self.downloads).then(|| PathBuf::from(uri))
    }

    fn taken_names(&self, place: &Place, names: &[&str]) -> io::Result<Vec<String>> {
        let root = self.root(&place.target);
        fs::read_dir(&root)?;
        let directory = root.join(&place.folder);
        let taken = names.iter().filter(|name| directory.join(name).exists());
        Ok(taken.map(|name| (*name).to_owned()).collect())
    }

    fn conditions(&self) -> Conditions {
        *lock(&self.conditions)
    }

    fn set_activity(&self, activity: Option<&Activity>) {
        *lock(&self.activity) = activity.cloned();
    }

    fn notify(&self, notice: &Notice) {
        self.withdraw(&notice.key);
        lock(&self.notices).push(notice.clone());
    }

    fn withdraw(&self, key: &str) {
        lock(&self.notices).retain(|notice| notice.key != key);
    }
}
