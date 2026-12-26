//! What the core needs from the operating system of the phone.
use std::fs::File;
use std::io;
use std::path::PathBuf;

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

/// A folder below a save target, such as `Phone/2026-12-26`. An empty one is the target itself.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Place {
    pub target: SaveTarget,
    pub folder: String,
}

/// A file that is being saved. Nobody else sees it as a complete file yet.
pub struct Export {
    /// Identifies the file until it is finished or discarded.
    pub uri: String,
    pub file: File,
}

/// A file or a folder under its final name.
pub struct Saved {
    pub uri: String,
    /// Differs from the requested name if that one was taken.
    pub name: String,
}

/// A folder that is being saved.
pub struct FolderExport {
    /// Identifies the folder until it is finished or discarded.
    pub uri: String,
    /// The core fills the folder itself if the system gives access to its path.
    pub path: Option<PathBuf>,
    /// Whether the folder gets its name in one step after everything is in it. Otherwise,
    /// others can see the incomplete folder.
    pub atomic: bool,
}

/// An entry of a folder that the user has chosen for sending.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Node {
    /// Identifies the entry within its tree.
    pub id: String,
    pub name: String,
    pub directory: bool,
    /// Unknown to some applications that provide files.
    pub bytes: Option<u64>,
    /// Milliseconds since the Unix epoch, or zero.
    pub modified: i64,
    /// An online document without any contents that could be read.
    pub is_virtual: bool,
}

/// A button in a notification.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Action {
    /// What `Core::act` understands.
    pub id: String,
    pub label: String,
}

impl Action {
    pub fn new(id: String, label: &str) -> Self {
        Self {
            id,
            label: label.to_owned(),
        }
    }
}

/// What the user can read about the work of the application as long as it runs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Activity {
    pub title: String,
    pub text: String,
    /// Nothing if the progress is unknown.
    pub percent: Option<u8>,
    /// The phone must stay awake for this. Waiting for other devices is not worth it.
    pub busy: bool,
    pub actions: Vec<Action>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum NoticeKind {
    /// Somebody waits for an answer.
    Request,
    Completed,
    Problem,
}

/// Something that happened while the application was hidden.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Notice {
    /// A later notice with the same key replaces this one.
    pub key: String,
    pub kind: NoticeKind,
    pub title: String,
    pub text: String,
    /// What the application shows after a tap on the notice.
    pub open: String,
    pub actions: Vec<Action>,
}

/// The state of the phone, as far as it limits the work.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Conditions {
    pub heat: Heat,
    pub saves_power: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Heat {
    #[default]
    Normal,
    /// The system already slows the phone down.
    Hot,
    Critical,
}

/// All methods can block and are called on threads of the core. They must not call it.
pub trait Platform: Send + Sync + 'static {
    /// Encrypt a secret with a key that never leaves the key store of the system.
    fn seal(&self, secret: &[u8]) -> io::Result<Vec<u8>>;
    fn unseal(&self, sealed: &[u8]) -> io::Result<Zeroizing<Vec<u8>>>;

    /// Open a document that the user has selected, or a file that was saved. It does not have to
    /// allow seeking. The kind of the error is `NotFound` if it does not exist any more.
    fn open_document(&self, uri: &str) -> io::Result<File>;
    /// Give up the access to a document or a folder that is no longer needed.
    fn release_document(&self, uri: &str);

    /// List a directory of a folder that the user has selected, or the folder itself. This also
    /// works for a saved folder.
    fn list_folder(&self, tree: &str, directory: Option<&str>) -> io::Result<Vec<Node>>;
    /// Open a file of such a folder. It does not have to allow seeking.
    fn open_node(&self, tree: &str, id: &str) -> io::Result<File>;

    /// Create an empty file, and the folder for it if that is missing. An existing file with the
    /// same name stays as it is.
    fn begin_export(&self, place: &Place, name: &str) -> io::Result<Export>;
    /// Give a complete file its name and make it visible.
    fn finish_export(&self, place: &Place, uri: &str, name: &str) -> io::Result<Saved>;
    fn discard_export(&self, uri: &str);

    /// Create an empty folder. An existing one with the same name stays as it is.
    fn begin_folder(&self, place: &Place, name: &str) -> io::Result<FolderExport>;
    /// Create a directory in a folder without a path. Its parent exists already.
    fn add_directory(&self, folder: &str, path: &str) -> io::Result<()>;
    /// Create a file in a folder without a path.
    fn add_file(&self, folder: &str, path: &str) -> io::Result<File>;
    /// Give a complete folder its name and make it visible.
    fn finish_folder(&self, place: &Place, uri: &str, name: &str) -> io::Result<Saved>;
    /// Delete an incomplete folder.
    fn discard_folder(&self, uri: &str);
    /// The path of a saved folder if the system gives access to it. The core then does not see
    /// what other applications have added. `list_folder` works for all others.
    fn saved_path(&self, uri: &str) -> Option<PathBuf>;

    /// Which of these names already exist there. Some disks ignore the case. This fails if
    /// nothing can be saved at the target. A folder that is missing there is no failure.
    fn taken_names(&self, place: &Place, names: &[&str]) -> io::Result<Vec<String>>;

    fn conditions(&self) -> Conditions;

    /// Keep the process alive while there is an activity.
    fn set_activity(&self, activity: Option<&Activity>);
    fn notify(&self, notice: &Notice);
    /// Remove a notice that is out of date.
    fn withdraw(&self, key: &str);
}
