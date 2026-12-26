//! What the core needs from the operating system of the phone.
use std::fs::File;
use std::io;

use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

/// Where completed files are saved for other applications to see.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SaveTarget {
    /// The folder of this application in the shared downloads.
    #[default]
    Downloads,
    /// A folder that the user has chosen and granted access to.
    Folder { uri: String, label: String },
}

/// A file that is being saved. Nobody else sees it as a complete file yet.
pub struct Export {
    /// Identifies the file until it is finished or discarded.
    pub uri: String,
    pub file: File,
}

/// A file under its final name.
pub struct Saved {
    pub uri: String,
    /// Differs from the requested name if that one was taken.
    pub name: String,
}

/// What the user can read about running transfers while the application is hidden.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Activity {
    pub title: String,
    pub text: String,
    /// Nothing if the progress is unknown.
    pub percent: Option<u8>,
}

/// All methods can block and are called on threads of the core. They must not call it.
pub trait Platform: Send + Sync + 'static {
    /// Encrypt a secret with a key that never leaves the key store of the system.
    fn seal(&self, secret: &[u8]) -> io::Result<Vec<u8>>;
    fn unseal(&self, sealed: &[u8]) -> io::Result<Zeroizing<Vec<u8>>>;

    /// Open a document that the user has selected. It does not have to allow seeking.
    fn open_document(&self, uri: &str) -> io::Result<File>;
    /// Give up the access to a document that is no longer needed.
    fn release_document(&self, uri: &str);

    /// Create an empty file. An existing file with the same name stays as it is.
    fn begin_export(&self, target: &SaveTarget, name: &str) -> io::Result<Export>;
    /// Give a complete file its name and make it visible.
    fn finish_export(&self, target: &SaveTarget, uri: &str, name: &str) -> io::Result<Saved>;
    fn discard_export(&self, uri: &str);

    /// Keep the process alive while there is an activity.
    fn set_activity(&self, activity: Option<&Activity>);
    /// Tell the user about something that happened while the application was hidden.
    fn notify(&self, title: &str, text: &str);
}
