//! Single files and lists of files between two devices.
mod common;

use std::fs;

use common::Phone;
use onyx_mobile_core::app::Snapshot;
use onyx_mobile_core::platform::SaveTarget;
use onyx_mobile_core::testing::STREAM;
use onyx_mobile_core::transfer::{Direction, Status};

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
    assert!(phone.core.send(std::slice::from_ref(&phone.id), false).is_err());
}
