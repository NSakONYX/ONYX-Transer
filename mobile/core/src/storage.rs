//! Small files that are replaced as a whole.
use std::fs;
use std::io::{self, Write};
use std::path::Path;

use serde::Serialize;
use serde::de::DeserializeOwned;

/// A crash leaves either the old or the new content.
pub fn write(path: &Path, data: &[u8]) -> io::Result<()> {
    let directory = path
        .parent()
        .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
    let mut file = tempfile::Builder::new()
        .prefix(".new-")
        .tempfile_in(directory)?;
    file.write_all(data)?;
    file.as_file().sync_all()?;
    file.persist(path).map_err(io::Error::from)?;
    sync_directory(directory)
}

pub fn write_json(path: &Path, value: &impl Serialize) -> io::Result<()> {
    write(path, &serde_json::to_vec(value)?)
}

/// Returns nothing if the file does not exist or cannot be understood.
pub fn read_json<T: DeserializeOwned>(path: &Path) -> Option<T> {
    match fs::read(path) {
        Ok(data) => serde_json::from_slice(&data)
            .inspect_err(|error| {
                eprintln!("Ignoring the damaged file {}: {error}", path.display());
                // The next change would otherwise overwrite what could still be repaired.
                let _ = fs::rename(path, path.with_extension("damaged"));
            })
            .ok(),
        Err(_) => None,
    }
}

#[cfg(unix)]
pub fn sync_directory(directory: &Path) -> io::Result<()> {
    fs::File::open(directory)?.sync_all()
}

#[cfg(not(unix))]
pub fn sync_directory(_: &Path) -> io::Result<()> {
    Ok(())
}
