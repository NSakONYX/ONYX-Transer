//! A phone that sends files to itself. Both directions use the real protocol with its
//! encryption, but the ports are not those of an installed application.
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
use onyx_mobile_core::testing::{STREAM, TestPlatform};
use onyx_mobile_core::transfer::{Direction, Status, Transfer};
use serde_json::json;

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

struct Phone {
    core: Core,
    id: String,
    data: PathBuf,
    documents: PathBuf,
    downloads: PathBuf,
}

impl Phone {
    fn open(root: &Path) -> Self {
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
        let address = format!("127.0.0.1:{}", ports.transfer);
        let addresses = json!({ &id: address }).to_string();
        fs::write(data.join("addresses.json"), addresses).unwrap();
        // Nothing of a test should appear in the network.
        fs::write(data.join("settings.json"), r#"{"automatic_discovery": false}"#).unwrap();
        let config = Config {
            data: data.clone(),
            device_name: "Test phone".to_owned(),
            local: ports,
            remote: ports,
        };
        let core = Core::open(config, platform).unwrap();
        Self {
            core,
            id,
            data,
            documents,
            downloads,
        }
    }

    fn wait(&self, what: &str, condition: impl Fn(&Snapshot) -> bool) -> Snapshot {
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

    fn document(&self, name: &str, data: &[u8]) -> Document {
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

    fn send(&self, documents: Vec<Document>) -> String {
        assert_eq!(self.core.add_files(documents), 0);
        self.core.send(&self.id).unwrap()
    }

    fn answer(&self, accept: bool) {
        let snapshot = self.wait("request", |snapshot| {
            snapshot.requests.iter().any(|request| !request.answered)
        });
        self.core.answer(snapshot.requests[0].id, accept);
    }

    /// The finished transfers, the sent one first.
    fn finished(&self) -> [Transfer; 2] {
        self.wait("end", |snapshot| snapshot.transfers.is_empty());
        let mut history = self.core.history();
        assert_eq!(history.len(), 2, "{history:?}");
        history.sort_by_key(|transfer| transfer.direction == Direction::Receive);
        self.core.clear_history(None);
        history.try_into().unwrap()
    }

    fn assert_no_private_files(&self) {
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
}

#[test]
fn files_travel_from_a_document_to_the_downloads() {
    let root = tempfile::tempdir().unwrap();
    let phone = Phone::open(root.path());
    phone.wait("receiver", |snapshot| snapshot.receiver.running);
    let large: Vec<u8> = (0..20_000_000_u32).map(|value| (value % 251) as u8).collect();

    // One file whose name is already taken in the downloads.
    fs::write(phone.downloads.join("photo.jpg"), "older").unwrap();
    phone.send(vec![phone.document("photo.jpg", &large)]);
    phone.answer(true);
    let [sent, received] = phone.finished();
    assert_eq!((sent.status, received.status), (Status::Completed, Status::Completed));
    assert_eq!(received.files[0].name, "photo (1).jpg");
    assert_eq!(sent.files[0].sha256, received.files[0].sha256);
    assert_eq!(fs::read(phone.downloads.join("photo (1).jpg")).unwrap(), large);
    assert_eq!(fs::read(phone.downloads.join("photo.jpg")).unwrap(), b"older");
    phone.assert_no_private_files();

    // Several files with one answer. One of them can be read only once, and its size is
    // not known.
    let mut stream = phone.document("cloud.bin", &large[..3_000_000]);
    // Windows reports a pipe as an ordinary file.
    if cfg!(unix) {
        stream.uri.insert_str(0, STREAM);
    }
    stream.bytes = None;
    phone.send(vec![
        phone.document("notes: 1.txt", b"first"),
        phone.document("notes: 1.txt", b"second"),
        phone.document("empty", b""),
        stream,
    ]);
    phone.answer(true);
    let [sent, received] = phone.finished();
    assert_eq!((sent.status, received.status), (Status::Completed, Status::Completed));
    assert_eq!(received.files.len(), 4);
    for (name, expected) in [
        ("notes_ 1.txt", &b"first"[..]),
        ("notes_ 1 (1).txt", b"second"),
        ("empty", b""),
        ("cloud.bin", &large[..3_000_000]),
    ] {
        assert_eq!(fs::read(phone.downloads.join(name)).unwrap(), expected, "{name}");
    }
    phone.assert_no_private_files();

    // The other user declines.
    phone.send(vec![phone.document("unwanted", b"data")]);
    phone.answer(false);
    let [sent, received] = phone.finished();
    assert_eq!((sent.status, received.status), (Status::Declined, Status::Declined));
    assert!(!phone.downloads.join("unwanted").exists());
    phone.assert_no_private_files();

    // The sender changes their mind before the answer.
    let id = phone.send(vec![phone.document("withdrawn", b"data")]);
    phone.wait("request", |snapshot| !snapshot.requests.is_empty());
    phone.core.cancel(&id);
    let [sent, received] = phone.finished();
    assert_eq!((sent.status, received.status), (Status::Cancelled, Status::Cancelled));
    phone.assert_no_private_files();

    // A pause keeps what has arrived, and the transfer continues there.
    onyx_engine::bandwidth::set_limit(Some(10_000_000));
    let id = phone.send(vec![phone.document("a long.bin", &large), phone.document("b", b"next")]);
    phone.answer(true);
    let sending = |snapshot: &Snapshot| {
        snapshot
            .transfers
            .iter()
            .any(|transfer| transfer.id == id && transfer.transferred_bytes() > 3_000_000)
    };
    phone.wait("progress", sending);
    phone.core.pause(&id);
    phone.wait("pause", |snapshot| {
        snapshot.transfers.len() == 2
            && snapshot.transfers.iter().all(|transfer| transfer.status == Status::Paused)
    });
    assert!(!phone.downloads.join("a long.bin").exists());
    onyx_engine::bandwidth::set_limit(None);
    phone.core.resume(&id).unwrap();
    let request = phone.wait("request", |snapshot| !snapshot.requests.is_empty());
    assert!(request.requests[0].resuming);
    phone.answer(true);
    // The second file has not started before the pause and needs its own answer.
    phone.wait("second request", |snapshot| {
        snapshot.requests.iter().any(|request| !request.resuming)
    });
    phone.answer(true);
    phone.wait("end", |snapshot| snapshot.transfers.is_empty());
    assert_eq!(fs::read(phone.downloads.join("a long.bin")).unwrap(), large);
    assert_eq!(fs::read(phone.downloads.join("b")).unwrap(), b"next");
    phone.core.clear_history(None);
    phone.assert_no_private_files();

    // The receiver cancels in the middle.
    onyx_engine::bandwidth::set_limit(Some(10_000_000));
    phone.send(vec![phone.document("stopped.bin", &large)]);
    phone.answer(true);
    let receiving = phone.wait("progress", |snapshot| {
        snapshot.transfers.iter().any(|transfer| {
            transfer.direction == Direction::Receive && transfer.transferred_bytes() > 0
        })
    });
    let receiving = receiving
        .transfers
        .iter()
        .find(|transfer| transfer.direction == Direction::Receive)
        .unwrap();
    phone.core.cancel(&receiving.id);
    // The sender sees an ended connection and can only give up.
    let id = phone
        .wait("interruption", |snapshot| {
            snapshot.transfers.len() == 1 && !snapshot.transfers[0].status.is_running()
        })
        .transfers[0]
        .id
        .clone();
    phone.core.cancel(&id);
    let [sent, received] = phone.finished();
    assert_eq!((sent.status, received.status), (Status::Cancelled, Status::Cancelled));
    onyx_engine::bandwidth::set_limit(None);
    phone.assert_no_private_files();

    // A folder that has disappeared does not cost the received file.
    let mut settings = phone.core.snapshot().settings;
    let missing = root.path().join("missing");
    settings.save_target = SaveTarget::Folder {
        uri: missing.to_str().unwrap().to_owned(),
        label: "Missing".to_owned(),
    };
    phone.core.update_settings(settings.clone()).unwrap();
    phone.send(vec![phone.document("kept.txt", b"valuable")]);
    phone.answer(true);
    let unsaved = phone.wait("unsaved file", |snapshot| {
        snapshot.transfers.len() == 1 && snapshot.transfers[0].status == Status::Unsaved
    });
    settings.save_target = SaveTarget::Downloads;
    phone.core.update_settings(settings).unwrap();
    phone.core.save_again(&unsaved.transfers[0].id);
    let [_, received] = phone.finished();
    assert_eq!(received.status, Status::Completed);
    assert_eq!(fs::read(phone.downloads.join("kept.txt")).unwrap(), b"valuable");
    phone.assert_no_private_files();

    // Without trust, the device can neither send nor receive.
    phone.core.remove_device(&phone.id).unwrap();
    phone.core.add_files(vec![phone.document("secret", b"data")]);
    assert!(phone.core.send(&phone.id).is_err());
}
