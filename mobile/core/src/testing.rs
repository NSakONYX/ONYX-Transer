//! A platform for tests on a computer. It keeps files in ordinary directories.
use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::thread;

use zeroize::Zeroizing;

use crate::platform::{Activity, Export, Platform, SaveTarget, Saved};

pub struct TestPlatform {
    downloads: PathBuf,
    /// What the user would have been told.
    pub notifications: Mutex<Vec<(String, String)>>,
    pub activity: Mutex<Option<Activity>>,
}

impl TestPlatform {
    /// Exported files appear in this directory.
    pub fn new(downloads: &Path) -> Self {
        Self {
            downloads: downloads.to_owned(),
            notifications: Mutex::default(),
            activity: Mutex::default(),
        }
    }

    fn directory(&self, target: &SaveTarget) -> PathBuf {
        match target {
            SaveTarget::Downloads => self.downloads.clone(),
            SaveTarget::Folder { uri, .. } => PathBuf::from(uri),
        }
    }
}

/// A document with this prefix can be read only once, like one from a cloud storage.
pub const STREAM: &str = "stream:";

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
        let mut source = File::open(path)?;
        let (reader, mut writer) = io::pipe()?;
        thread::spawn(move || io::copy(&mut source, &mut writer));
        #[cfg(unix)]
        let reader = std::os::fd::OwnedFd::from(reader);
        #[cfg(windows)]
        let reader = std::os::windows::io::OwnedHandle::from(reader);
        Ok(File::from(reader))
    }

    fn release_document(&self, _: &str) {}

    fn begin_export(&self, target: &SaveTarget, name: &str) -> io::Result<Export> {
        let path = self.directory(target).join(format!("{name}.pending"));
        let file = OpenOptions::new().write(true).create_new(true).open(&path)?;
        Ok(Export {
            uri: path.to_string_lossy().into_owned(),
            file,
        })
    }

    fn finish_export(&self, target: &SaveTarget, uri: &str, name: &str) -> io::Result<Saved> {
        let (stem, extension) = match name.rsplit_once('.') {
            Some((stem, extension)) if !stem.is_empty() => (stem, format!(".{extension}")),
            _ => (name, String::new()),
        };
        let mut free = name.to_owned();
        for number in 1.. {
            if !self.directory(target).join(&free).exists() {
                break;
            }
            free = format!("{stem} ({number}){extension}");
        }
        let path = self.directory(target).join(&free);
        fs::rename(uri, &path)?;
        Ok(Saved {
            uri: path.to_string_lossy().into_owned(),
            name: free,
        })
    }

    fn discard_export(&self, uri: &str) {
        let _ = fs::remove_file(uri);
    }

    fn set_activity(&self, activity: Option<&Activity>) {
        *self.activity.lock().unwrap_or_else(PoisonError::into_inner) = activity.cloned();
    }

    fn notify(&self, title: &str, text: &str) {
        self.notifications
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((title.to_owned(), text.to_owned()));
    }
}
