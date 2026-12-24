use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::file_limits::{validate_filename, validate_filesize};

const RETENTION: Duration = Duration::from_secs(7 * 24 * 60 * 60);
const MAX_INCOMING: usize = 64;
const MAX_OUTGOING: usize = 128;
const MAX_ACKNOWLEDGED: usize = 4096;
const MAX_RECEIPTS: usize = 512;
const MAX_RESERVED: u64 = 1024_u64.pow(4);
const SCHEMA: u8 = 1;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Metadata {
    pub version: u8,
    pub key: String,
    pub filename: String,
    pub peer_id: String,
    pub total_bytes: u64,
    pub sha256: [u8; 32],
    pub location: PathBuf,
    pub address: Option<String>,
    pub offset: u64,
    pub prefix_sha256: [u8; 32],
    #[serde(default)]
    pub discarded: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub verified: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub awaiting_receipt: bool,
}

fn is_false(value: &bool) -> bool {
    !value
}

impl Metadata {
    pub fn new(
        key: String,
        filename: String,
        peer_id: String,
        total_bytes: u64,
        sha256: [u8; 32],
        location: PathBuf,
        address: Option<String>,
    ) -> Self {
        Self {
            version: SCHEMA,
            key,
            filename,
            peer_id,
            total_bytes,
            sha256,
            location,
            address,
            offset: 0,
            prefix_sha256: Sha256::digest([]).into(),
            discarded: false,
            verified: false,
            awaiting_receipt: false,
        }
    }

    fn validate(&self, key: &str) -> io::Result<()> {
        let matches_peer = match self.address {
            Some(_) => key.starts_with("s-") && self.offset == 0,
            None => key
                .strip_prefix("r-")
                .is_some_and(|id| id.starts_with(&self.peer_id)),
        };
        if self.version != SCHEMA
            || self.key != key
            || !matches_peer
            || !is_hex(&self.peer_id, 64)
            || !self.location.is_absolute()
            || self.offset > self.total_bytes
            || (self.verified
                && (self.address.is_some()
                    || self.offset != self.total_bytes
                    || self.prefix_sha256 != self.sha256))
            || (self.awaiting_receipt && self.address.is_none())
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Invalid partial transfer metadata",
            ));
        }
        validate_filename(&self.filename)?;
        validate_filesize(self.total_bytes)
    }
}

pub struct Store {
    root: PathBuf,
    namespace: String,
}

pub struct Entry<'a> {
    store: &'a Store,
    key: String,
    _lock: File,
}

impl Store {
    pub fn open() -> io::Result<Self> {
        let root = match std::env::var_os("ONYX_RESUME_DIRECTORY") {
            Some(path) => PathBuf::from(path),
            None => std::env::current_dir()?.join(".onyx-resume"),
        };
        fs::create_dir_all(&root)?;
        let root = root.canonicalize()?;
        let namespace = hex(&Sha256::digest(root.as_os_str().as_encoded_bytes())[..16]);
        Ok(Self { root, namespace })
    }

    pub fn entry(&self, key: &str) -> io::Result<Entry<'_>> {
        if !valid_key(key) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Invalid transfer ID",
            ));
        }
        // A bounded lock table avoids leaving one lock file for every transfer.
        let hash = Sha256::digest(key);
        let bucket = format!("{:03x}", u16::from_be_bytes([hash[0], hash[1]]) & 0x0fff);
        let lock = self.lock_file(&format!("{bucket}.lock"))?;
        match lock.try_lock() {
            Ok(()) => Ok(Entry {
                store: self,
                key: key.to_owned(),
                _lock: lock,
            }),
            Err(TryLockError::WouldBlock) => Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "Partial transfer is already in use",
            )),
            Err(TryLockError::Error(error)) => Err(error),
        }
    }

    fn lock_file(&self, name: &str) -> io::Result<File> {
        OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.root.join(name))
    }

    fn keys_with_suffix(&self, suffix: &str) -> impl Iterator<Item = (String, fs::DirEntry)> {
        fs::read_dir(&self.root)
            .into_iter()
            .flatten()
            .filter_map(move |entry| {
                let entry = entry.ok()?;
                let name = entry.file_name().into_string().ok()?;
                let key = name.strip_suffix(suffix)?;
                valid_key(key).then(|| (key.to_owned(), entry))
            })
    }

    pub fn list(&self) -> Vec<Metadata> {
        self.expire_checkpoints();
        for (key, item) in self.keys_with_suffix(".receipt") {
            if let Ok(entry) = self.entry(&key)
                && let Err(error) = entry.maintain_receipt(&item.path())
            {
                eprintln!("Failed to maintain receipt: {error}");
            }
        }
        self.keys_with_suffix(".json")
            .chain(self.keys_with_suffix(".acknowledged"))
            .filter_map(|(key, item)| {
                let entry = self.entry(&key).ok()?;
                let metadata = entry.load().ok()?;
                let expired = item
                    .metadata()
                    .ok()?
                    .modified()
                    .ok()?
                    .elapsed()
                    .is_ok_and(|age| age >= RETENTION);
                if expired || metadata.discarded {
                    if let Err(error) = entry.remove(&metadata) {
                        eprintln!("Failed to expire partial transfer: {error}");
                    }
                    return None;
                }
                if metadata.address.is_none() {
                    let part = fs::symlink_metadata(entry.part_path(&metadata)).ok()?;
                    if !part.is_file() {
                        return None;
                    }
                }
                Some(metadata)
            })
            .collect()
    }

    fn expire_checkpoints(&self) {
        if let Ok(items) = fs::read_dir(&self.root) {
            for item in items.flatten() {
                if item
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".checkpoint-")
                    && item
                        .metadata()
                        .ok()
                        .and_then(|item| item.modified().ok())
                        .and_then(|modified| modified.elapsed().ok())
                        .is_some_and(|age| age >= RETENTION)
                {
                    let _ = remove_file(&item.path());
                }
            }
        }
    }
}

impl Entry<'_> {
    fn path(&self) -> PathBuf {
        self.store.root.join(format!("{}.json", self.key))
    }

    fn receipt_path(&self) -> PathBuf {
        self.store.root.join(format!("{}.receipt", self.key))
    }

    fn acknowledged_path(&self) -> PathBuf {
        self.store.root.join(format!("{}.acknowledged", self.key))
    }

    pub fn acknowledged(&self) -> io::Result<bool> {
        self.acknowledged_path().try_exists()
    }

    pub fn record_acknowledgement(&self) -> io::Result<()> {
        if self.acknowledged()? {
            return Ok(());
        }
        let quota = self.store.lock_file("quota.lock")?;
        quota.lock()?;
        if self.store.keys_with_suffix(".acknowledged").count() >= MAX_ACKNOWLEDGED {
            return Err(io::Error::new(
                io::ErrorKind::StorageFull,
                "Acknowledgement backlog is full",
            ));
        }
        // A confirmed send no longer consumes the quota for unfinished sends.
        fs::rename(self.path(), self.acknowledged_path())?;
        sync_directory(&self.store.root)
    }

    pub fn receipt(&self) -> io::Result<Metadata> {
        let path = self.receipt_path();
        let metadata = self.read_verified(&path)?;
        if receipt_expired(&path)? {
            self.remove_receipt(&metadata)?;
            return Err(io::Error::new(io::ErrorKind::NotFound, "Receipt expired"));
        }
        Ok(metadata)
    }

    pub fn record_receipt(&self) -> io::Result<()> {
        self.read_verified(&self.path())?;
        let quota = self.store.lock_file("quota.lock")?;
        quota.lock()?;
        let mut receipts: Vec<_> = self.store.keys_with_suffix(".receipt").collect();
        if receipts.len() >= MAX_RECEIPTS {
            receipts.sort_by_cached_key(|(_, item)| {
                item.metadata().and_then(|item| item.modified()).ok()
            });
            let mut freed = false;
            for (key, _) in receipts {
                // Other transfers take their key lock before taking the quota lock.
                let Ok(entry) = self.store.entry(&key) else {
                    continue;
                };
                match entry
                    .read_verified(&entry.receipt_path())
                    .and_then(|metadata| entry.remove_receipt(&metadata))
                {
                    Ok(()) => {
                        freed = true;
                        break;
                    }
                    Err(error) => eprintln!("Failed to evict receipt: {error}"),
                }
            }
            if !freed {
                return Err(io::Error::new(
                    io::ErrorKind::StorageFull,
                    "Receipt store is busy",
                ));
            }
        }
        // The verified manifest becomes the receipt only after publication is durable.
        fs::rename(self.path(), self.receipt_path())?;
        self.sync_receipts()
    }

    pub fn sync_receipts(&self) -> io::Result<()> {
        // Keep the witness until the receipt's directory entry is durable.
        sync_directory(&self.store.root)
    }

    pub fn cleanup_published_part(&self, metadata: &Metadata) -> io::Result<()> {
        match fs::remove_file(self.part_path(metadata)) {
            Ok(()) => sync_directory(&metadata.location),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        }
    }

    fn remove_receipt(&self, metadata: &Metadata) -> io::Result<()> {
        self.sync_receipts()?;
        self.cleanup_published_part(metadata)?;
        remove_file(&self.receipt_path())?;
        sync_directory(&self.store.root)
    }

    fn maintain_receipt(&self, path: &Path) -> io::Result<()> {
        let metadata = self.read_verified(path)?;
        if receipt_expired(path)? {
            self.remove_receipt(&metadata)?;
        } else if self.part_path(&metadata).try_exists()? {
            self.sync_receipts()?;
            self.cleanup_published_part(&metadata)?;
        }
        Ok(())
    }

    fn read_verified(&self, path: &Path) -> io::Result<Metadata> {
        let metadata = read_metadata(path, &self.key)?;
        if !metadata.verified || metadata.discarded {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Invalid verified transfer",
            ));
        }
        Ok(metadata)
    }

    pub fn part_path(&self, metadata: &Metadata) -> PathBuf {
        metadata
            .location
            .join(format!(".onyx-{}-{}.part", self.store.namespace, self.key))
    }

    pub fn load(&self) -> io::Result<Metadata> {
        match read_metadata(&self.path(), &self.key) {
            Err(error) if error.kind() == io::ErrorKind::NotFound && self.key.starts_with("s-") => {
                read_metadata(&self.acknowledged_path(), &self.key)
            }
            result => result,
        }
    }

    pub fn create(&self, metadata: &Metadata) -> io::Result<()> {
        let quota = self.store.lock_file("quota.lock")?;
        quota.lock()?;
        if metadata.address.is_some() && self.acknowledged()? {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "Transfer ID already exists",
            ));
        }
        match self.path().symlink_metadata() {
            Ok(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "Transfer ID already exists",
                ));
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        let mut count = 0;
        let mut reserved = metadata.total_bytes;
        for (key, item) in self.store.keys_with_suffix(".json") {
            if key.as_bytes()[0] != self.key.as_bytes()[0] {
                continue;
            }
            count += 1;
            if metadata.address.is_none()
                && let Ok(saved) = read_metadata(&item.path(), &key)
            {
                reserved = reserved.saturating_add(saved.total_bytes);
            }
        }
        if (metadata.address.is_some() && count >= MAX_OUTGOING)
            || (metadata.address.is_none() && (count >= MAX_INCOMING || reserved > MAX_RESERVED))
        {
            return Err(io::Error::new(
                io::ErrorKind::StorageFull,
                "Partial transfer storage limit reached",
            ));
        }
        // On Windows, the quota lock also protects the manifest reads above from replacement.
        self.persist_metadata(self.prepare_metadata(metadata)?)
    }

    pub fn save(&self, metadata: &Metadata) -> io::Result<()> {
        let temporary = self.prepare_metadata(metadata)?;
        // Windows can reject replacement while a quota scan has the old file open.
        // Acquire the quota lock after flushing the temporary file.
        #[cfg(windows)]
        let _quota = {
            let quota = self.store.lock_file("quota.lock")?;
            quota.lock()?;
            quota
        };
        self.persist_metadata(temporary)
    }

    fn prepare_metadata(&self, metadata: &Metadata) -> io::Result<tempfile::NamedTempFile> {
        metadata.validate(&self.key)?;
        let mut temporary = tempfile::Builder::new()
            .prefix(".checkpoint-")
            .tempfile_in(&self.store.root)?;
        // Serialize the small manifest before writing to avoid many small file writes.
        temporary.write_all(&serde_json::to_vec(metadata)?)?;
        temporary.flush()?;
        temporary.as_file().sync_all()?;
        Ok(temporary)
    }

    fn persist_metadata(&self, temporary: tempfile::NamedTempFile) -> io::Result<()> {
        temporary.persist(self.path()).map_err(io::Error::from)?;
        sync_directory(&self.store.root)
    }

    pub fn remove(&self, metadata: &Metadata) -> io::Result<()> {
        metadata.validate(&self.key)?;
        if metadata.address.is_some() {
            remove_file(&self.acknowledged_path())?;
            return self.forget();
        }
        match self.path().symlink_metadata() {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
            Ok(_) => {}
        }
        if !metadata.discarded {
            let mut discarded = metadata.clone();
            discarded.discarded = true;
            self.save(&discarded)?;
        }
        remove_file(&self.part_path(metadata))?;
        match sync_directory(&metadata.location) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            result => result?,
        }
        self.forget()
    }

    pub fn forget(&self) -> io::Result<()> {
        remove_file(&self.path())?;
        sync_directory(&self.store.root)
    }
}

fn receipt_expired(path: &Path) -> io::Result<bool> {
    Ok(path
        .metadata()?
        .modified()?
        .elapsed()
        .is_ok_and(|age| age >= RETENTION))
}

fn read_metadata(path: &Path, key: &str) -> io::Result<Metadata> {
    if !path.symlink_metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Invalid metadata file",
        ));
    }
    let reader = File::open(path)?.take(16 * 1024);
    let metadata: Metadata = serde_json::from_reader(reader)?;
    metadata.validate(key)?;
    Ok(metadata)
}

fn remove_file(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

pub fn sync_directory(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    File::open(path)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

pub fn valid_key(key: &str) -> bool {
    if let Some(id) = key.strip_prefix("s-") {
        return is_hex(id, 32);
    }
    key.strip_prefix("r-")
        .and_then(|value| value.split_once('-'))
        .is_some_and(|(peer, id)| is_hex(peer, 64) && is_hex(id, 32))
}

fn is_hex(value: &str, len: usize) -> bool {
    value.len() == len
        && value
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

pub fn wire_id(key: &str) -> [u8; 16] {
    let id = key.rsplit('-').next().unwrap();
    std::array::from_fn(|i| u8::from_str_radix(&id[i * 2..i * 2 + 2], 16).unwrap())
}

pub fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut result = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        result.push(char::from(DIGITS[(byte >> 4) as usize]));
        result.push(char::from(DIGITS[(byte & 15) as usize]));
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::FileTimes;
    use std::time::SystemTime;

    #[cfg(windows)]
    #[test]
    fn checkpoint_waits_for_the_quota_scan_to_close_the_manifest() {
        use std::os::windows::fs::OpenOptionsExt;
        use std::sync::mpsc;
        use std::thread;
        use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};

        let temporary = tempfile::tempdir().unwrap();
        let store = Store {
            root: temporary.path().to_owned(),
            namespace: "test".to_owned(),
        };
        let peer = "a".repeat(64);
        let key = format!("r-{peer}-{}", "b".repeat(32));
        let entry = store.entry(&key).unwrap();
        let mut metadata = Metadata::new(
            key,
            "file.bin".to_owned(),
            peer,
            3,
            Sha256::digest(b"abc").into(),
            temporary.path().to_owned(),
            None,
        );
        entry.create(&metadata).unwrap();

        let quota = store.lock_file("quota.lock").unwrap();
        quota.lock().unwrap();
        let reader = File::options()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .open(entry.path())
            .unwrap();
        metadata.offset = 3;
        metadata.prefix_sha256 = metadata.sha256;

        thread::scope(|scope| {
            let (done, result) = mpsc::channel();
            let checkpoint = &entry;
            scope.spawn(move || done.send(checkpoint.save(&metadata)).unwrap());
            let while_reading = result.recv_timeout(Duration::from_millis(100));
            drop(reader);
            drop(quota);
            assert!(matches!(while_reading, Err(mpsc::RecvTimeoutError::Timeout)));
            result.recv_timeout(Duration::from_secs(3)).unwrap().unwrap();
        });
        assert_eq!(entry.load().unwrap().offset, 3);
    }

    #[test]
    fn store_locks_a_partial_and_expires_its_data_later() {
        let temporary = tempfile::tempdir().unwrap();
        let store = Store {
            root: temporary.path().to_owned(),
            namespace: "test".to_owned(),
        };
        let peer = "a".repeat(64);
        let key = format!("r-{peer}-{}", "b".repeat(32));
        let entry = store.entry(&key).unwrap();
        let metadata = Metadata::new(
            key.clone(),
            "file.bin".to_owned(),
            peer,
            64,
            [0; 32],
            temporary.path().to_owned(),
            None,
        );
        entry.create(&metadata).unwrap();
        let part = entry.part_path(&metadata);
        fs::write(&part, b"partial").unwrap();
        assert!(store.entry(&key).is_err());
        assert!(store.list().is_empty());
        let manifest = entry.path();
        File::options()
            .write(true)
            .open(&manifest)
            .unwrap()
            .set_times(
                FileTimes::new()
                    .set_modified(SystemTime::now() - RETENTION - Duration::from_secs(60)),
            )
            .unwrap();
        drop(entry);
        assert!(store.list().is_empty());
        assert!(!part.exists() && !manifest.exists());
    }

    #[test]
    fn receipts_have_a_capacity_and_retention_limit() {
        let temporary = tempfile::tempdir().unwrap();
        let store = Store {
            root: temporary.path().to_owned(),
            namespace: "test".to_owned(),
        };
        let peer = "a".repeat(64);
        let hash = Sha256::digest([]).into();
        let verified_metadata = |id| {
            let mut metadata = Metadata::new(
                format!("r-{peer}-{id:032x}"),
                "file.bin".to_owned(),
                peer.clone(),
                0,
                hash,
                temporary.path().to_owned(),
                None,
            );
            metadata.verified = true;
            metadata
        };
        let set_age = |file: File, age| {
            file.set_times(FileTimes::new().set_modified(SystemTime::now() - age))
                .unwrap();
        };
        for id in 0..MAX_RECEIPTS {
            let metadata = verified_metadata(id);
            let file = File::create(store.root.join(format!("{}.receipt", metadata.key))).unwrap();
            serde_json::to_writer(&file, &metadata).unwrap();
            if id == 0 {
                set_age(file, Duration::from_secs(60));
            }
        }

        let metadata = verified_metadata(MAX_RECEIPTS);
        let entry = store.entry(&metadata.key).unwrap();
        let destination = metadata.location.join(&metadata.filename);
        let part = entry.part_path(&metadata);
        File::create(&part).unwrap();
        fs::hard_link(&part, &destination).unwrap();
        entry.create(&metadata).unwrap();
        entry.record_receipt().unwrap();
        assert_eq!(store.keys_with_suffix(".receipt").count(), MAX_RECEIPTS);
        assert!(
            !store
                .root
                .join(format!("r-{peer}-{:032x}.receipt", 0))
                .exists()
        );
        assert!(entry.receipt().is_ok());

        set_age(
            File::options()
                .write(true)
                .open(entry.receipt_path())
                .unwrap(),
            RETENTION + Duration::from_secs(60),
        );
        assert_eq!(
            entry.receipt().err().unwrap().kind(),
            io::ErrorKind::NotFound
        );
        assert!(!entry.receipt_path().exists() && !part.exists());
        assert!(destination.exists());
    }

    #[test]
    fn acknowledged_sends_remain_recoverable_outside_the_partial_quota() {
        let temporary = tempfile::tempdir().unwrap();
        let store = Store {
            root: temporary.path().to_owned(),
            namespace: "test".to_owned(),
        };
        let key = format!("s-{}", "b".repeat(32));
        let metadata = Metadata::new(
            key.clone(),
            "file.bin".to_owned(),
            "a".repeat(64),
            1,
            Sha256::digest(b"x").into(),
            temporary.path().join("file.bin"),
            Some("127.0.0.1:7878".to_owned()),
        );
        {
            let entry = store.entry(&key).unwrap();
            entry.create(&metadata).unwrap();
            entry.record_acknowledgement().unwrap();
        }
        assert_eq!(store.keys_with_suffix(".json").count(), 0);
        assert_eq!(store.list().len(), 1);
        let entry = store.entry(&key).unwrap();
        assert!(entry.acknowledged().unwrap());
        assert_eq!(entry.load().unwrap().sha256, metadata.sha256);
        entry.remove(&metadata).unwrap();
        assert!(!entry.acknowledged().unwrap());
    }
}
