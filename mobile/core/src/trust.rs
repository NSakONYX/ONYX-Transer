//! The paired devices. The format is the one of the desktop, and the engine reads the same
//! records for every incoming connection.
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use onyx_engine::tls::Peer;
use serde::{Deserialize, Serialize};

use crate::identity::PublicIdentity;
use crate::storage;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TrustedDevice {
    #[serde(flatten)]
    pub identity: PublicIdentity,
    /// The other device has not confirmed that it saved its part of the pairing.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pairing_unconfirmed: bool,
}

pub struct TrustStore {
    directory: PathBuf,
}

/// A device that is not trusted before both users have confirmed. The file is ignored by
/// the engine and removed with this value.
pub struct Staged {
    path: PathBuf,
    fingerprint: String,
}

impl Drop for Staged {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

pub fn is_fingerprint(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

impl TrustStore {
    pub fn open(directory: &Path) -> io::Result<Self> {
        fs::create_dir_all(directory)?;
        for entry in fs::read_dir(directory)?.flatten() {
            let path = entry.path();
            if path.extension().is_some_and(|extension| extension == "pairing") {
                fs::remove_file(path)?;
            }
        }
        Ok(Self {
            directory: directory.to_owned(),
        })
    }

    pub fn directory(&self) -> &Path {
        &self.directory
    }

    fn path(&self, fingerprint: &str) -> io::Result<PathBuf> {
        if !is_fingerprint(fingerprint) {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        }
        Ok(self.directory.join(format!("{fingerprint}.json")))
    }

    pub fn list(&self) -> io::Result<Vec<TrustedDevice>> {
        let mut devices = Vec::new();
        for entry in fs::read_dir(&self.directory)? {
            let path = entry?.path();
            if path.extension().is_some_and(|extension| extension == "json") {
                devices.push(serde_json::from_slice(&fs::read(path)?)?);
            }
        }
        devices.sort_by(|a: &TrustedDevice, b| {
            (&a.identity.name, &a.identity.fingerprint)
                .cmp(&(&b.identity.name, &b.identity.fingerprint))
        });
        Ok(devices)
    }

    pub fn get(&self, fingerprint: &str) -> io::Result<TrustedDevice> {
        let data = fs::read(self.path(fingerprint)?).map_err(|error| match error.kind() {
            io::ErrorKind::NotFound => {
                io::Error::new(io::ErrorKind::NotFound, "This device is not paired.")
            }
            _ => error,
        })?;
        Ok(serde_json::from_slice(&data)?)
    }

    /// The part of a device that the engine needs for a connection.
    pub fn peer(&self, fingerprint: &str) -> io::Result<Peer> {
        let device = self.get(fingerprint)?;
        Ok(Peer {
            id: device.identity.fingerprint,
            ca_pem: device.identity.ca_pem.into_bytes(),
        })
    }

    pub fn contains(&self, fingerprint: &str) -> bool {
        self.path(fingerprint).is_ok_and(|path| path.is_file())
    }

    pub fn stage(&self, identity: PublicIdentity, session_id: &str) -> io::Result<Staged> {
        let fingerprint = identity.fingerprint.clone();
        self.require_new(&fingerprint)?;
        let path = self.directory.join(format!("{session_id}.pairing"));
        storage::write_json(
            &path,
            &TrustedDevice {
                identity,
                pairing_unconfirmed: true,
            },
        )?;
        Ok(Staged { path, fingerprint })
    }

    pub fn activate(&self, staged: Staged) -> io::Result<()> {
        self.require_new(&staged.fingerprint)?;
        fs::rename(&staged.path, self.path(&staged.fingerprint)?)?;
        storage::sync_directory(&self.directory)
    }

    pub fn confirm(&self, fingerprint: &str) -> io::Result<()> {
        let mut device = self.get(fingerprint)?;
        device.pairing_unconfirmed = false;
        storage::write_json(&self.path(fingerprint)?, &device)
    }

    pub fn remove(&self, fingerprint: &str) -> io::Result<()> {
        fs::remove_file(self.path(fingerprint)?)?;
        storage::sync_directory(&self.directory)
    }

    fn require_new(&self, fingerprint: &str) -> io::Result<()> {
        if self.path(fingerprint)?.exists() {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "This device is already paired. Remove its trust before pairing again.",
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::tests::identity;

    #[test]
    fn a_device_is_trusted_only_between_activation_and_removal() {
        let directory = tempfile::tempdir().unwrap();
        let store = TrustStore::open(directory.path()).unwrap();
        let peer = identity().public("Desktop");
        let id = peer.fingerprint.clone();

        drop(store.stage(peer.clone(), "abandoned").unwrap());
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 0);

        let staged = store.stage(peer.clone(), "session").unwrap();
        assert!(!store.contains(&id));
        assert!(store.list().unwrap().is_empty());
        store.activate(staged).unwrap();
        assert!(store.get(&id).unwrap().pairing_unconfirmed);
        store.confirm(&id).unwrap();
        assert!(!store.get(&id).unwrap().pairing_unconfirmed);
        assert_eq!(store.peer(&id).unwrap().id, id);
        assert!(store.stage(peer, "again").is_err());

        store.remove(&id).unwrap();
        assert!(!store.contains(&id));
        assert!(store.get("../settings").is_err());
    }

    #[test]
    fn leftovers_of_a_crash_are_removed() {
        let directory = tempfile::tempdir().unwrap();
        fs::write(directory.path().join("old.pairing"), b"{}").unwrap();
        TrustStore::open(directory.path()).unwrap();
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 0);
    }
}
