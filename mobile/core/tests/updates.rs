//! Smart Folder Updates that a phone receives. It is also the sender here.
mod common;

use std::fs;
use std::path::Path;

use common::{Phone, contents};
use onyx_mobile_core::app::Request;
use onyx_mobile_core::platform::SaveTarget;
use onyx_mobile_core::transfer::{Direction, Folder, Status, Transfer};

/// Offer the folder as an update and return the request for it.
fn offer(phone: &Phone, folder: &Path) -> (String, Request) {
    phone.select_folder(folder);
    let id = phone.core.send(std::slice::from_ref(&phone.id), true).unwrap().remove(0);
    let snapshot = phone.wait("request", |snapshot| {
        snapshot.requests.iter().any(|request| !request.answered)
    });
    (id, snapshot.requests.into_iter().find(|request| !request.answered).unwrap())
}

/// The newest finished transfers, the sent one first.
fn newest(phone: &Phone) -> [Transfer; 2] {
    phone.finished_all();
    let mut newest = phone.core.history();
    newest.truncate(2);
    newest.sort_by_key(|transfer| transfer.direction == Direction::Receive);
    newest.try_into().unwrap()
}

fn folder_of(transfer: &Transfer) -> &Folder {
    transfer.files[0].folder.as_ref().unwrap()
}

#[test]
fn an_update_takes_identical_files_from_an_earlier_version_and_never_changes_it() {
    let root = tempfile::tempdir().unwrap();
    let phone = Phone::open(root.path());
    phone.wait("receiver", |snapshot| snapshot.receiver.running);
    let large: Vec<u8> = (0..12_000_000_u32).map(|value| (value % 251) as u8).collect();
    let folder = phone.documents.join("Album");
    fs::create_dir_all(folder.join("2025/żółte")).unwrap();
    fs::write(folder.join("2025/żółte/large.bin"), &large).unwrap();
    fs::write(folder.join("2025/changed.txt"), b"before").unwrap();
    fs::write(folder.join("2025/deleted.txt"), b"old").unwrap();
    fs::write(folder.join("moved.txt"), b"moved").unwrap();

    // Without an earlier version, everything is transferred.
    let (_, request) = offer(&phone, &folder);
    assert!(request.folder.as_ref().unwrap().update && request.versions.is_empty());
    assert!(phone.core.answer(request.id, true, None, Some(0)).is_err());
    phone.answer(true);
    let [sent, received] = newest(&phone);
    assert_eq!((sent.status, received.status), (Status::Completed, Status::Completed));
    assert_eq!(folder_of(&received).unchanged, None);
    let first = contents(&phone.downloads.join("Album"));
    assert_eq!(first, contents(&folder));

    // A file of the same size can have other contents, and an old one is gone.
    fs::write(folder.join("2025/changed.txt"), b"after!").unwrap();
    fs::write(folder.join("2025/new.txt"), b"new").unwrap();
    fs::rename(folder.join("moved.txt"), folder.join("2025/moved.txt")).unwrap();
    fs::remove_file(folder.join("2025/deleted.txt")).unwrap();
    let (_, request) = offer(&phone, &folder);
    assert_eq!(request.versions.len(), 1);
    assert_eq!(request.versions[0].target, Some(SaveTarget::Downloads));
    assert_eq!((request.versions[0].files, request.versions[0].name.as_str()), (Some(4), "Album"));
    assert_eq!(request.taken, ["Album"]);
    phone.core.answer(request.id, true, None, Some(0)).unwrap();
    let [sent, received] = newest(&phone);
    assert_eq!((sent.status, received.status), (Status::Completed, Status::Completed));
    let details = folder_of(&received);
    assert_eq!((details.unchanged, details.reused_bytes), (Some(1), Some(large.len() as u64)));
    assert_eq!((details.new_files, details.changed_files), (Some(2), Some(1)));
    assert_eq!(details.offered.as_deref(), Some("Album"));
    assert_eq!(folder_of(&sent).unchanged, Some(1));
    assert!(sent.measured.unwrap().bytes < 1000, "{:?}", sent.measured);
    assert_eq!(received.files[0].name, "Album (1)");
    assert_eq!(contents(&phone.downloads.join("Album (1)")), contents(&folder));
    assert_eq!(contents(&phone.downloads.join("Album")), first);
    phone.assert_no_private_files();

    // The same between places without a path. The newest version comes first.
    let chosen = root.path().join("chosen");
    fs::create_dir(&chosen).unwrap();
    phone.save_to(&chosen);
    for (name, versions) in [("Album", 2), ("Album (1)", 3)] {
        fs::write(folder.join("2025/new.txt"), name).unwrap();
        let (_, request) = offer(&phone, &folder);
        assert_eq!(request.versions.len(), versions);
        phone.core.answer(request.id, true, None, Some(0)).unwrap();
        let [_, received] = newest(&phone);
        assert_eq!(received.status, Status::Completed);
        assert_eq!(folder_of(&received).unchanged, Some(3));
        assert_eq!(received.files[0].name, name);
        assert_eq!(contents(&chosen.join(name)), contents(&folder));
    }

    // The user can point to any folder. The access to it ends with the transfer.
    let other = root.path().join("other");
    fs::create_dir_all(other.join("2025/żółte")).unwrap();
    fs::write(other.join("2025/żółte/large.bin"), &large).unwrap();
    fs::write(other.join("private.txt"), b"private").unwrap();
    let other = other.to_str().unwrap();
    let (_, request) = offer(&phone, &folder);
    let position = phone.core.add_version(request.id, other, "other").unwrap();
    assert_eq!(phone.core.add_version(request.id, other, "other").unwrap(), position);
    assert_eq!(position, 4);
    phone.core.answer(request.id, true, None, Some(position)).unwrap();
    let [_, received] = newest(&phone);
    assert_eq!(folder_of(&received).unchanged, Some(1));
    assert_eq!(folder_of(&received).base, None);
    assert_eq!(contents(&chosen.join("Album (2)")), contents(&folder));
    assert_eq!(phone.platform.released(), [other]);
    assert!(phone.core.add_version(request.id, other, "other").is_err());

    // A paused update continues without its base.
    let mut settings = phone.core.snapshot().settings;
    settings.send_limit = Some(4_000_000);
    phone.core.update_settings(settings.clone()).unwrap();
    fs::write(folder.join("2025/more.bin"), &large).unwrap();
    let (id, request) = offer(&phone, &folder);
    phone.core.answer(request.id, true, None, Some(0)).unwrap();
    phone.wait("progress", |snapshot| {
        let mut transfers = snapshot.transfers.iter();
        transfers.any(|transfer| transfer.id == id && transfer.transferred_bytes() > 14_000_000)
    });
    phone.core.pause(&id);
    phone.wait("pause", |snapshot| {
        snapshot.transfers.len() == 2
            && snapshot.transfers.iter().all(|transfer| transfer.status == Status::Paused)
    });
    fs::remove_dir_all(chosen.join("Album (2)")).unwrap();
    settings.send_limit = None;
    phone.core.update_settings(settings).unwrap();
    phone.core.resume(&id).unwrap();
    let request = phone.wait("request", |snapshot| !snapshot.requests.is_empty()).requests.remove(0);
    assert!(request.resuming && request.versions.is_empty());
    phone.answer(true);
    let [_, received] = newest(&phone);
    assert_eq!((received.status, folder_of(&received).unchanged), (Status::Completed, Some(4)));
    assert_eq!(contents(&chosen.join("Album (2)")), contents(&folder));

    // A version that disappears before it was read ends the transfer.
    let (_, request) = offer(&phone, &folder);
    assert_eq!(request.versions[0].name, "Album (2)");
    fs::remove_dir_all(chosen.join("Album (2)")).unwrap();
    phone.core.answer(request.id, true, None, Some(0)).unwrap();
    let [sent, received] = newest(&phone);
    assert_eq!((sent.status, received.status), (Status::Declined, Status::Failed));
    assert!(received.message.unwrap().contains("earlier version"), "no reason");
    assert!(!chosen.join("Album (2)").exists());
    assert_eq!(contents(&phone.downloads.join("Album")), first);
    phone.assert_no_private_files();
}
