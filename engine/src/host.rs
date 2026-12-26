//! What the engine takes from the program that runs it.
//!
//! The desktop starts the engine as a process of its own and passes these values in
//! environment variables, which are read when they are needed. A program that links the
//! engine as a library calls `embed` once, before it uses anything else.
use std::env;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use zeroize::Zeroizing;

use crate::events::Event;
use crate::folder::exclusions::Matcher;
use crate::folder::{self, Manifest};
use crate::folder_update::Found;
use crate::tls::{
    FILES_ALPN, FOLDER_ALPN, LINK_ALPN, RECEIPT_ALPN, REQUEST_ALPN, SELECTION_ALPN, UPDATE_ALPN,
};

type OpenSource = Box<dyn Fn(&Path) -> io::Result<File> + Send + Sync>;
type ReadFolder = Box<
    dyn Fn(&Path, &Matcher, &mut dyn FnMut() -> io::Result<()>) -> io::Result<Manifest>
        + Send
        + Sync,
>;
type OpenFolderFile = Box<dyn Fn(&Path, &folder::File<'_>) -> io::Result<File> + Send + Sync>;
/// Opens the file at the path of an offered one, for reading it once from its beginning.
/// Without a file of the offered size, it tells what is there instead.
pub type OpenEarlier = Box<dyn Fn(&folder::File<'_>) -> Result<File, Found>>;
type OpenBase = Box<
    dyn Fn(&Path, &Manifest, &mut dyn FnMut() -> io::Result<()>) -> io::Result<Earlier>
        + Send
        + Sync,
>;
type FolderVerified = Box<dyn Fn(&Path, &Manifest, &[[u8; 32]]) -> io::Result<()> + Send + Sync>;
type Report = Box<dyn Fn(&Event<'_>) + Send + Sync>;

/// An earlier version of a folder, which an update is based on.
pub enum Earlier {
    Directory(PathBuf),
    /// A folder that only its provider can read.
    Files(OpenEarlier),
}

/// A program that contains the engine.
pub struct Host {
    pub fingerprint: String,
    pub certificate_pem: Vec<u8>,
    pub private_key_pem: Zeroizing<Vec<u8>>,
    pub ca_pem: Vec<u8>,
    /// Records of the paired devices, named by their fingerprints.
    pub trust_directory: PathBuf,
    pub resume_directory: PathBuf,
    /// Keeps the digests of received folders. Nothing if the program does so itself.
    pub integrity_directory: Option<PathBuf>,
    pub app_version: String,
    /// The sessions that the receiver accepts, the preferred kind first.
    pub protocols: Vec<&'static [u8]>,
    /// Opens the location of a source, which does not have to be a path in the file
    /// system. The file must have a size and allow seeking.
    pub open_source: OpenSource,
    /// Lists a folder at such a location without what the rules leave out. The check runs
    /// often, and its error ends the listing. Listing an unchanged folder again must give
    /// the same manifest.
    pub read_folder: ReadFolder,
    /// Opens one file of such a folder, under the same conditions as a single source.
    pub open_folder_file: OpenFolderFile,
    /// Finds the folder at the location that `Decision::base` has named. It is only read. The
    /// check runs often, and its error ends the search.
    pub open_base: OpenBase,
    /// Learns the contents of a received folder and the SHA-256 digests of its files, in
    /// the order of the manifest, before the folder appears in the given directory.
    pub folder_verified: FolderVerified,
    /// Takes all events, on the thread that works on the transfer.
    pub report: Report,
}

static HOST: OnceLock<Host> = OnceLock::new();

/// Returns whether this is the first call. The identity stays the same afterwards.
pub fn embed(host: Host) -> bool {
    HOST.set(host).is_ok()
}

fn embedded() -> Option<&'static Host> {
    HOST.get()
}

pub fn variable(name: &str) -> io::Result<String> {
    env::var(name).map_err(|error| io::Error::other(error.to_string()))
}

fn read(name: &str) -> io::Result<Vec<u8>> {
    fs::read(variable(name)?)
}

pub fn fingerprint() -> io::Result<String> {
    embedded().map_or_else(|| variable("ONYX_IDENTITY_ID"), |host| Ok(host.fingerprint.clone()))
}

pub fn certificate_pem() -> io::Result<Vec<u8>> {
    embedded().map_or_else(|| read("ONYX_TLS_CERT"), |host| Ok(host.certificate_pem.clone()))
}

pub fn private_key_pem() -> io::Result<Zeroizing<Vec<u8>>> {
    embedded().map_or_else(
        || read("ONYX_TLS_KEY").map(Zeroizing::new),
        |host| Ok(host.private_key_pem.clone()),
    )
}

pub fn ca_pem() -> io::Result<Vec<u8>> {
    embedded().map_or_else(|| read("ONYX_LOCAL_CA"), |host| Ok(host.ca_pem.clone()))
}

/// Nothing if the trusted devices do not change while the receiver runs.
pub fn trust_directory() -> Option<PathBuf> {
    match embedded() {
        Some(host) => Some(host.trust_directory.clone()),
        None => env::var_os("ONYX_TRUST_DIRECTORY").map(PathBuf::from),
    }
}

pub fn resume_directory() -> io::Result<PathBuf> {
    if let Some(host) = embedded() {
        return Ok(host.resume_directory.clone());
    }
    match env::var_os("ONYX_RESUME_DIRECTORY") {
        Some(path) => Ok(PathBuf::from(path)),
        None => Ok(env::current_dir()?.join(".onyx-resume")),
    }
}

/// Nothing if this program does not check received folders later.
pub fn integrity_directory() -> Option<PathBuf> {
    match embedded() {
        Some(host) => host.integrity_directory.clone(),
        None => env::var_os("ONYX_INTEGRITY_DIRECTORY").map(PathBuf::from),
    }
}

/// The version that the user sees.
pub fn app_version() -> String {
    embedded().map_or_else(
        || env!("CARGO_PKG_VERSION").to_owned(),
        |host| host.app_version.clone(),
    )
}

pub fn protocols() -> Vec<Vec<u8>> {
    // The first one that the sender offers as well is selected.
    const ALL: [&[u8]; 7] = [
        UPDATE_ALPN,
        FOLDER_ALPN,
        SELECTION_ALPN,
        FILES_ALPN,
        LINK_ALPN,
        REQUEST_ALPN,
        RECEIPT_ALPN,
    ];
    let protocols = embedded().map_or(&ALL[..], |host| &host.protocols);
    protocols.iter().map(|protocol| protocol.to_vec()).collect()
}

/// Whether a separate program confirms that it has recorded a completed transfer.
pub fn is_managed() -> bool {
    embedded().is_none() && env::var("ONYX_MANAGED_ENGINE").is_ok_and(|value| value == "1")
}

pub fn open_source(location: &Path) -> io::Result<File> {
    embedded().map_or_else(|| File::open(location), |host| (host.open_source)(location))
}

/// Nothing if folders are read from the file system.
pub fn read_folder(
    location: &Path,
    exclusions: &Matcher,
    check: &mut dyn FnMut() -> io::Result<()>,
) -> Option<io::Result<Manifest>> {
    embedded().map(|host| (host.read_folder)(location, exclusions, check))
}

/// Nothing if folders are read from the file system.
pub fn open_folder_file(location: &Path, file: &folder::File<'_>) -> Option<io::Result<File>> {
    embedded().map(|host| (host.open_folder_file)(location, file))
}

/// Nothing if the location is a path in the file system.
pub fn open_base(
    location: &Path,
    manifest: &Manifest,
    check: &mut dyn FnMut() -> io::Result<()>,
) -> Option<io::Result<Earlier>> {
    embedded().map(|host| (host.open_base)(location, manifest, check))
}

pub fn folder_verified(
    directory: &Path,
    manifest: &Manifest,
    digests: &[[u8; 32]],
) -> io::Result<()> {
    embedded().map_or(Ok(()), |host| (host.folder_verified)(directory, manifest, digests))
}

/// Whether this process belongs to a device that should save its battery. Services then
/// wait for the network instead of looking for changes many times per second.
pub fn saves_power() -> bool {
    embedded().is_some()
}

/// Returns false if the event belongs on the standard output.
pub fn report(event: &Event<'_>) -> bool {
    embedded().is_some_and(|host| {
        (host.report)(event);
        true
    })
}
