//! Whole folders between two devices.
mod common;

use std::fs;

use common::{Phone, contents};
use onyx_mobile_core::testing::STREAM_FILE;
use onyx_mobile_core::transfer::{Direction, Status};

#[test]
fn folders_arrive_complete_or_not_at_all() {
    let root = tempfile::tempdir().unwrap();
    let phone = Phone::open(root.path());
    phone.wait("receiver", |snapshot| snapshot.receiver.running);
    let large: Vec<u8> = (0..20_000_000_u32).map(|value| (value % 251) as u8).collect();
    let folder = phone.documents.join("Wakacje 東京");
    fs::create_dir_all(folder.join("zdjęcia/puste")).unwrap();
    fs::create_dir(folder.join("many")).unwrap();
    for number in 0..200 {
        fs::write(folder.join(format!("many/{number}.txt")), number.to_string()).unwrap();
    }
    fs::write(folder.join("zdjęcia/żółw.jpg"), &large[..500_000]).unwrap();
    fs::write(folder.join("empty"), b"").unwrap();
    // A file that can be read only once, like one from a cloud storage.
    fs::write(folder.join(STREAM_FILE), &large[..1_000_000]).unwrap();
    let expected = contents(&folder);

    // The user sees what is in the folder before anything is sent.
    let selected = phone.select_folder(&folder).selection.remove(0);
    let details = selected.folder.unwrap();
    assert_eq!((details.files, details.skipped, details.error), (203, 0, None));
    assert_eq!(selected.bytes, Some(1_500_000 + 490));
    // A folder with the same name is already there.
    fs::create_dir(phone.downloads.join("Wakacje 東京")).unwrap();
    fs::write(phone.downloads.join("Wakacje 東京/mine.txt"), b"mine").unwrap();
    phone.core.send(std::slice::from_ref(&phone.id), false).unwrap();
    let request = phone.wait("request", |snapshot| !snapshot.requests.is_empty()).requests;
    assert_eq!(request[0].folder.as_ref().unwrap().files, 203);
    assert_eq!(request[0].taken, ["Wakacje 東京"]);
    phone.answer(true);
    let [sent, received] = phone.finished();
    assert_eq!((sent.status, received.status), (Status::Completed, Status::Completed));
    assert_eq!(received.files[0].name, "Wakacje 東京 (1)");
    assert_eq!(contents(&phone.downloads.join("Wakacje 東京 (1)")), expected);
    assert_eq!(contents(&phone.downloads.join("Wakacje 東京")).len(), 1);
    assert_eq!(contents(&folder), expected);
    assert_eq!(received.files[0].folder.as_ref().unwrap().files_done, 203);
    phone.assert_no_private_files();

    // The same to a place where the core has no path.
    let chosen = root.path().join("chosen");
    fs::create_dir(&chosen).unwrap();
    phone.save_to(&chosen);
    phone.select_folder(&folder);
    // A file in the same selection is a transfer of its own.
    phone.core.add_files(vec![phone.document("beside.txt", b"file")]);
    assert_eq!(phone.core.send(std::slice::from_ref(&phone.id), false).unwrap().len(), 2);
    phone.answer(true);
    phone.answer(true);
    phone.wait("end", |snapshot| snapshot.transfers.is_empty());
    assert_eq!(contents(&chosen.join("Wakacje 東京")), expected);
    assert_eq!(fs::read(chosen.join("beside.txt")).unwrap(), b"file");
    phone.core.clear_history(None);
    phone.assert_no_private_files();

    // Nothing of a paused folder is visible. It continues where it stopped.
    fs::write(folder.join("many/large.bin"), &large).unwrap();
    let expected = contents(&folder);
    fs::remove_dir_all(chosen.join("Wakacje 東京")).unwrap();
    let mut settings = phone.core.snapshot().settings;
    settings.send_limit = Some(8_000_000);
    phone.core.update_settings(settings.clone()).unwrap();
    phone.select_folder(&folder);
    let id = phone.core.send(std::slice::from_ref(&phone.id), false).unwrap().remove(0);
    phone.answer(true);
    phone.wait("progress", |snapshot| {
        snapshot
            .transfers
            .iter()
            .any(|transfer| transfer.id == id && transfer.transferred_bytes() > 3_000_000)
    });
    phone.core.pause(&id);
    phone.wait("pause", |snapshot| {
        snapshot.transfers.len() == 2
            && snapshot.transfers.iter().all(|transfer| transfer.status == Status::Paused)
    });
    assert!(contents(&chosen).iter().all(|(name, _)| name == "beside.txt"));
    settings.send_limit = None;
    phone.core.update_settings(settings.clone()).unwrap();
    phone.core.resume(&id).unwrap();
    let request = phone.wait("request", |snapshot| !snapshot.requests.is_empty());
    assert!(request.requests[0].resuming);
    phone.answer(true);
    let [sent, _] = phone.finished();
    assert_eq!(contents(&chosen.join("Wakacje 東京")), expected);
    // The part before the pause counts once. Only what followed its last report is missing.
    let measured = sent.measured.unwrap();
    let total = sent.total_bytes();
    assert!(measured.bytes.abs_diff(total) < 4_000_000, "{measured:?} {total}");
    phone.assert_no_private_files();

    // A cancelled folder leaves nothing behind.
    fs::remove_dir_all(chosen.join("Wakacje 東京")).unwrap();
    settings.send_limit = Some(8_000_000);
    phone.core.update_settings(settings.clone()).unwrap();
    phone.select_folder(&folder);
    let id = phone.core.send(std::slice::from_ref(&phone.id), false).unwrap().remove(0);
    phone.answer(true);
    phone.wait("progress", |snapshot| {
        snapshot.transfers.iter().any(|transfer| {
            transfer.direction == Direction::Receive && transfer.transferred_bytes() > 0
        })
    });
    phone.core.cancel(&id);
    // The receiver only sees that the connection has ended, and could still continue.
    discard_received(&phone);
    let [sent, received] = phone.finished();
    assert_eq!((sent.status, received.status), (Status::Cancelled, Status::Failed));
    assert_eq!(contents(&chosen).len(), 1);
    phone.assert_no_private_files();
    settings.send_limit = None;
    phone.core.update_settings(settings).unwrap();

    // What is verified stays inside the application until it could be saved.
    phone.save_to(&root.path().join("missing"));
    phone.select_folder(&folder);
    phone.core.send(std::slice::from_ref(&phone.id), false).unwrap();
    phone.answer(true);
    let unsaved = phone.wait("unsaved folder", |snapshot| {
        snapshot.transfers.len() == 1 && snapshot.transfers[0].status == Status::Unsaved
    });
    phone.save_to(&chosen);
    phone.core.save_again(&unsaved.transfers[0].id);
    phone.finished();
    assert_eq!(contents(&chosen.join("Wakacje 東京")), expected);
    phone.assert_no_private_files();

    // A folder that changes in the meantime is not mixed from two versions.
    phone.select_folder(&folder);
    fs::write(folder.join("empty"), b"not empty any more").unwrap();
    let id = phone.core.send(std::slice::from_ref(&phone.id), false).unwrap().remove(0);
    phone.answer(true);
    let failed = phone.wait_for_status(&id, Status::Failed);
    assert!(failed.message.unwrap().contains("changed"));
    let received = phone.wait("interruption", |snapshot| {
        snapshot.transfers.iter().any(|transfer| transfer.status == Status::Interrupted)
    });
    phone.core.cancel(&received.transfers[0].id);
    assert!(!chosen.join("Wakacje 東京 (1)").exists());
    // Another attempt sends what is there now.
    phone.core.resume(&id).unwrap();
    phone.answer(true);
    phone.wait("end", |snapshot| snapshot.transfers.is_empty());
    assert_eq!(contents(&chosen.join("Wakacje 東京 (1)")), contents(&folder));
    phone.assert_no_private_files();

    let totals = phone.core.statistics(&[]).totals;
    assert_eq!((totals.folders_sent, totals.folders_received), (5, 5), "{totals:?}");
    // Five folders and one file, seen from both sides.
    // The receiver has given up two attempts. What the user has cancelled is no failure.
    assert_eq!((totals.successful, totals.failed), (12, 2), "{totals:?}");
    assert!(totals.average.unwrap() > 0.0);
}

fn discard_received(phone: &Phone) {
    let snapshot = phone.wait("interruption", |snapshot| {
        snapshot.transfers.len() == 1 && snapshot.transfers[0].status == Status::Interrupted
    });
    assert_eq!(snapshot.transfers[0].direction, Direction::Receive);
    phone.core.cancel(&snapshot.transfers[0].id);
}
