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
use crate::tls::{FILES_ALPN, FOLDER_ALPN, RECEIPT_ALPN, UPDATE_ALPN};

type OpenSource = Box<dyn Fn(&Path) -> io::Result<File> + Send + Sync>;
type Report = Box<dyn Fn(&Event<'_>) + Send + Sync>;

/// A program that contains the engine.
pub struct Host {
    pub fingerprint: String,
    pub certificate_pem: Vec<u8>,
    pub private_key_pem: Zeroizing<Vec<u8>>,
    pub ca_pem: Vec<u8>,
    /// Records of the paired devices, named by their fingerprints.
    pub trust_directory: PathBuf,
    pub resume_directory: PathBuf,
    /// The sessions that the receiver accepts, the preferred kind first.
    pub protocols: Vec<&'static [u8]>,
    /// Opens the location of a source, which does not have to be a path in the file
    /// system. The file must have a size and allow seeking.
    pub open_source: OpenSource,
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

pub fn protocols() -> Vec<Vec<u8>> {
    // The first one that the sender offers as well is selected.
    const ALL: [&[u8]; 4] = [UPDATE_ALPN, FOLDER_ALPN, FILES_ALPN, RECEIPT_ALPN];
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

/// Returns false if the event belongs on the standard output.
pub fn report(event: &Event<'_>) -> bool {
    embedded().is_some_and(|host| {
        (host.report)(event);
        true
    })
}
