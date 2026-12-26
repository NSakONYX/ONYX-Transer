//! A phone that sends files to itself. Both directions use the real protocol with its
//! encryption, but the ports are not those of an installed application.
//!
//! The engine allows one phone per process, so every file with tests has a single test.
#![allow(dead_code)] // No test needs all of it.
use std::fs;
use std::net::{TcpListener, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use onyx_mobile_core::app::{Config, Core, Document, Snapshot};
use onyx_mobile_core::identity::Identity;
use onyx_mobile_core::network::Ports;
use onyx_mobile_core::platform::SaveTarget;
use onyx_mobile_core::testing::TestPlatform;
use onyx_mobile_core::transfer::{Direction, Status, Transfer};
use serde_json::json;

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

pub struct Phone {
    pub core: Core,
    pub id: String,
    pub data: PathBuf,
    pub documents: PathBuf,
    pub downloads: PathBuf,
    pub platform: Arc<TestPlatform>,
    pub ports: Ports,
}

impl Phone {
    pub fn open(root: &Path) -> Self {
        Self::open_with(root, &[])
    }

    /// The others are paired as well.
    pub fn open_with(root: &Path, others: &[&Identity]) -> Self {
        let [data, documents, downloads] = ["data", "documents", "downloads"].map(|name| {
            let path = root.join(name);
            fs::create_dir(&path).unwrap();
            path
        });
        let platform = Arc::new(TestPlatform::new(&downloads));
        let identity = Identity::open(&data.join("identity"), &*platform).unwrap();
        let id = identity.fingerprint.clone();
        let ports = Ports {
            transfer: free_port(),
            responder: UdpSocket::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port(),
            pairing: free_port(),
        };
        fs::create_dir(data.join("peers")).unwrap();
        fs::write(
            data.join("peers").join(format!("{id}.json")),
            serde_json::to_vec(&identity.public("Itself")).unwrap(),
        )
        .unwrap();
        for other in others {
            let record = serde_json::to_vec(&other.public("Other")).unwrap();
            fs::write(data.join("peers").join(format!("{}.json", other.fingerprint)), record).unwrap();
        }
        let address = format!("127.0.0.1:{}", ports.transfer);
        let addresses = json!({ &id: address }).to_string();
        fs::write(data.join("addresses.json"), addresses).unwrap();
        // Nothing of a test should appear in the network.
        fs::write(data.join("settings.json"), r#"{"automatic_discovery": false}"#).unwrap();
        let config = Config {
            data: data.clone(),
            device_name: "Test phone".to_owned(),
            app_version: "0.0.0-test".to_owned(),
            system: "Test system".to_owned(),
            local: ports,
            remote: ports,
        };
        let core = Core::open(config, platform.clone()).unwrap();
        Self {
            core,
            id,
            data,
            documents,
            downloads,
            platform,
            ports,
        }
    }

    pub fn wait(&self, what: &str, condition: impl Fn(&Snapshot) -> bool) -> Snapshot {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let snapshot = self.core.snapshot();
            if condition(&snapshot) {
                return snapshot;
            }
            assert!(
                Instant::now() < deadline,
                "no {what}: {:?} {:?}",
                snapshot.requests,
                snapshot.transfers
            );
            thread::sleep(Duration::from_millis(5));
        }
    }

    pub fn document(&self, name: &str, data: &[u8]) -> Document {
        // Documents with the same name come from different directories.
        let directory = tempfile::tempdir_in(&self.documents).unwrap().keep();
        let path = directory.join("document");
        fs::write(&path, data).unwrap();
        Document {
            uri: path.to_str().unwrap().to_owned(),
            name: name.to_owned(),
            bytes: Some(data.len() as u64),
        }
    }

    pub fn send(&self, documents: Vec<Document>) -> String {
        assert_eq!(self.core.add_files(documents), 0);
        self.core.send(std::slice::from_ref(&self.id), false).unwrap().remove(0)
    }

    pub fn answer(&self, accept: bool) {
        let snapshot = self.wait("request", |snapshot| {
            snapshot.requests.iter().any(|request| !request.answered)
        });
        let waiting = snapshot.requests.iter().find(|request| !request.answered).unwrap();
        self.core.answer(waiting.id, accept, None, None).unwrap();
    }

    /// The finished transfers, the sent one first.
    pub fn finished(&self) -> [Transfer; 2] {
        self.wait("end", |snapshot| snapshot.transfers.is_empty());
        let mut history = self.core.history();
        assert_eq!(history.len(), 2, "{history:?}");
        history.sort_by_key(|transfer| transfer.direction == Direction::Receive);
        self.core.clear_history(None);
        history.try_into().unwrap()
    }

    /// Wait until nothing is on its way, and keep the history.
    pub fn finished_all(&self) {
        let snapshot = self.wait("end", |snapshot| snapshot.transfers.is_empty());
        assert!(snapshot.requests.is_empty());
    }

    pub fn assert_no_private_files(&self) {
        for name in ["inbox", "outbox"] {
            let left = fs::read_dir(self.data.join(name)).unwrap().count();
            assert_eq!(left, 0, "{name}");
        }
        assert!(
            fs::read_dir(self.data.join("resume")).unwrap().flatten().all(|entry| {
                let name = entry.file_name().into_string().unwrap();
                !name.ends_with(".json")
            })
        );
    }

    /// Save received files in a directory for which the core gets no path.
    pub fn save_to(&self, directory: &Path) {
        let mut settings = self.core.snapshot().settings;
        settings.save_target = SaveTarget::Folder {
            uri: directory.to_str().unwrap().to_owned(),
            label: "Chosen".to_owned(),
        };
        self.core.update_settings(settings).unwrap();
    }

    /// Select a folder and wait until it has been read.
    pub fn select_folder(&self, path: &Path) -> Snapshot {
        let name = path.file_name().unwrap().to_str().unwrap();
        self.core.add_folder(path.to_str().unwrap(), name).unwrap();
        self.wait("contents of the folder", |snapshot| {
            snapshot.selection.iter().all(|item| {
                item.folder.as_ref().is_none_or(|folder| !folder.reading)
            })
        })
    }

    pub fn transfer(&self, id: &str) -> Option<Transfer> {
        self.core.snapshot().transfers.into_iter().find(|transfer| transfer.id == id)
    }

    pub fn wait_for_status(&self, id: &str, status: Status) -> Transfer {
        self.wait("status", |snapshot| {
            snapshot.transfers.iter().any(|transfer| transfer.id == id && transfer.status == status)
        });
        self.transfer(id).unwrap()
    }
}

/// The relative paths of everything in a directory. Files come with their contents.
pub fn contents(root: &Path) -> Vec<(String, Option<Vec<u8>>)> {
    let mut found = Vec::new();
    let mut pending = vec![root.to_owned()];
    while let Some(directory) = pending.pop() {
        for entry in fs::read_dir(directory).unwrap() {
            let path = entry.unwrap().path();
            let relative = path.strip_prefix(root).unwrap().to_str().unwrap().replace('\\', "/");
            if path.is_dir() {
                found.push((relative, None));
                pending.push(path);
            } else {
                found.push((relative, Some(fs::read(&path).unwrap())));
            }
        }
    }
    found.sort();
    found
}
