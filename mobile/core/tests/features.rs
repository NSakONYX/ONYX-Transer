//! Choosing files, leaving some out, asking for them, sorting them and checking them later.
mod common;

use std::{fs, thread};

use common::{Phone, contents};
use onyx_engine::folder::exclusions::Rules;
use onyx_engine::link;
use onyx_engine::tls::Peer;
use onyx_mobile_core::app::{RequestStatus, Side};
use onyx_mobile_core::organize::Organize;
use onyx_mobile_core::platform::NoticeKind;
use onyx_mobile_core::profile::Profile;
use onyx_mobile_core::transfer::{Direction, FileStatus, Status};
use serde_json::Value;

#[test]
fn both_users_decide_what_is_transferred() {
    let root = tempfile::tempdir().unwrap();
    let phone = Phone::open(root.path());
    phone.wait("receiver", |snapshot| snapshot.receiver.running);
    choose_some_files(&phone);
    leave_files_out(&phone);
    ask_for_files(&phone);
    use_a_preset(&phone);
    check_the_connection(&phone);
    refuse_other_codes(&phone);
    phone.assert_no_private_files();
}

/// A QR code starts nothing unless it belongs to another device.
fn refuse_other_codes(phone: &Phone) {
    let scan = |text: &str| phone.core.pair_with_invitation(text).unwrap_err();
    let stranger = "ab".repeat(32);
    assert!(scan("https://example.com").contains("not a pairing code"));
    assert!(scan(&format!("ONYX-PAIR|9|{stranger}|Desktop|10.0.0.1")).contains("newer version"));
    assert!(scan(&format!("ONYX-PAIR|1|{stranger}|Desktop|8.8.8.8")).contains("damaged"));
    let own = format!("ONYX-PAIR|1|{}|Phone|10.0.0.1", phone.core.snapshot().device.fingerprint);
    assert!(scan(&own).contains("this phone"));
    assert!(phone.core.snapshot().pairing.sessions.is_empty());

    let mut settings = phone.core.snapshot().settings;
    settings.incoming_pairing = false;
    phone.core.update_settings(settings.clone()).unwrap();
    assert!(phone.core.snapshot().device.invitation.is_none());
    settings.incoming_pairing = true;
    phone.core.update_settings(settings).unwrap();
}

/// The report of the last comparison.
fn verify(phone: &Phone, id: &str) -> Value {
    let checked = |phone: &Phone| {
        let history = phone.core.history();
        let transfer = history.iter().find(|transfer| transfer.id == id).unwrap();
        transfer.integrity.clone()
    };
    let before = checked(phone).map(|integrity| integrity.report);
    phone.core.verify(id).unwrap();
    phone.wait("end of the check", |snapshot| snapshot.integrity.is_none());
    let after = checked(phone).unwrap().report;
    assert_ne!(Some(&after), before.as_ref());
    after
}

fn received(phone: &Phone) -> String {
    let history = phone.core.history();
    history.iter().find(|transfer| transfer.direction == Direction::Receive).unwrap().id.clone()
}

fn choose_some_files(phone: &Phone) {
    let mut settings = phone.core.snapshot().settings;
    settings.organize = Organize::Type;
    phone.core.update_settings(settings.clone()).unwrap();
    fs::create_dir(phone.downloads.join("Photos")).unwrap();
    fs::write(phone.downloads.join("Photos/1.jpg"), b"mine").unwrap();

    let names = ["0.txt", "1.jpg", "2.txt", "3.txt"];
    let documents =
        names.iter().map(|name| phone.document(name, name.repeat(1000).as_bytes())).collect();
    phone.send(documents);
    let request = phone.wait("request", |snapshot| !snapshot.requests.is_empty()).requests.remove(0);
    assert!(request.selectable);
    let folders: Vec<_> = request.files.iter().map(|file| file.subfolder.as_str()).collect();
    assert_eq!(folders, ["Documents", "Photos", "Documents", "Documents"]);
    assert_eq!(request.taken, ["1.jpg"]);
    for wrong in [vec![], vec![4]] {
        assert!(phone.core.answer(request.id, true, Some(wrong), None).is_err());
    }
    phone.core.answer(request.id, true, Some(vec![3, 1, 1]), None).unwrap();
    phone.wait("end", |snapshot| snapshot.transfers.is_empty());

    let mut history = phone.core.history();
    history.sort_by_key(|transfer| transfer.direction == Direction::Receive);
    let [sent, received] = &history[..] else { panic!("{history:?}") };
    let statuses: Vec<_> = sent.files.iter().map(|file| file.status).collect();
    use FileStatus::{Done, Skipped};
    assert_eq!(statuses, [Skipped, Done, Skipped, Done]);
    assert_eq!((sent.status, sent.total_bytes()), (Status::Completed, 10_000));
    assert_eq!(sent.selected, received.selected);
    let selected = sent.selected.unwrap();
    assert_eq!((selected.offered_files, selected.accepted_files), (4, 2));
    assert_eq!((selected.offered_bytes, selected.accepted_bytes), (20_000, 10_000));
    assert_eq!(received.files.len(), 2);
    let totals = phone.core.statistics(&[]).totals;
    assert_eq!((totals.files_sent, totals.sent), (2, 10_000));
    let steps = sent.steps.as_ref().unwrap();
    assert!(steps["total_ms"].as_f64().unwrap() > 0.0, "{steps}");

    let found = contents(&phone.downloads);
    let files: Vec<_> = found.iter().filter(|(_, data)| data.is_some()).collect();
    let paths: Vec<_> = files.iter().map(|(path, _)| path.as_str()).collect();
    assert_eq!(paths, ["Documents/3.txt", "Photos/1 (1).jpg", "Photos/1.jpg"]);
    assert_eq!(files[2].1.as_deref(), Some(&b"mine"[..]));

    let id = &received.id;
    assert_eq!(verify(phone, id)["outcome"], "verified");
    fs::write(phone.downloads.join("Documents/3.txt"), b"changed").unwrap();
    let report = verify(phone, id);
    assert_eq!((&report["outcome"], &report["matching"]), (&"modified".into(), &1.into()));
    assert_eq!(report["modified_names"][0], "3.txt");
    fs::remove_file(phone.downloads.join("Documents/3.txt")).unwrap();
    assert_eq!(verify(phone, id)["missing"], 1);
    assert!(phone.core.verify(&sent.id).is_err());

    // A device can have its own choice.
    let profile = Profile { organize: Organize::Off, ..Profile::default() };
    phone.core.update_profile(&phone.id, profile).unwrap();
    phone.send(vec![phone.document("plain.txt", b"1")]);
    phone.answer(true);
    phone.finished_all();
    assert!(phone.downloads.join("plain.txt").is_file());
    phone.core.update_profile(&phone.id, Profile::default()).unwrap();
    settings.organize = Organize::None;
    phone.core.update_settings(settings).unwrap();
}

fn leave_files_out(phone: &Phone) {
    let folder = phone.documents.join("project");
    fs::create_dir_all(folder.join("target/debug")).unwrap();
    fs::create_dir(folder.join("src")).unwrap();
    fs::write(folder.join("target/debug/app"), vec![1; 5000]).unwrap();
    fs::write(folder.join("src/main.rs"), b"fn main() {}").unwrap();
    fs::write(folder.join("data"), vec![7; 8_000_000]).unwrap();
    fs::write(folder.join("notes.log"), b"12345").unwrap();
    phone.select_folder(&folder);
    let rules = |directories: &[&str], patterns: &[&str]| Rules {
        directories: directories.iter().map(|name| (*name).to_owned()).collect(),
        patterns: patterns.iter().map(|name| (*name).to_owned()).collect(),
        ..Rules::default()
    };
    assert!(phone.core.set_exclusions(rules(&[], &["../secret"])).is_err());
    phone.core.set_exclusions(rules(&["target"], &["*.log"])).unwrap();
    let selected = phone.wait("excluded files", |snapshot| {
        let folder = snapshot.selection[0].folder.as_ref().unwrap();
        !folder.reading && folder.excluded.is_some()
    });
    let excluded = selected.selection[0].folder.clone().unwrap().excluded.unwrap();
    assert_eq!((excluded.files, excluded.bytes, excluded.rules.len()), (2, 5005, 2));
    assert_eq!(selected.selection[0].bytes, Some(8_000_012));

    // Continuing the transfer keeps the rules, although new files would match them.
    let mut settings = phone.core.snapshot().settings;
    settings.send_limit = Some(4_000_000);
    phone.core.update_settings(settings.clone()).unwrap();
    let id = phone.core.send(std::slice::from_ref(&phone.id), false).unwrap().remove(0);
    assert!(phone.core.snapshot().exclusions.is_empty());
    phone.answer(true);
    phone.wait("progress", |snapshot| {
        snapshot.transfers.iter().any(|transfer| {
            transfer.id == id && transfer.transferred_bytes() > 2_000_000
        })
    });
    phone.core.pause(&id);
    phone.wait("pause", |snapshot| {
        snapshot.transfers.iter().all(|transfer| transfer.status == Status::Paused)
    });
    settings.send_limit = None;
    phone.core.update_settings(settings).unwrap();
    fs::write(folder.join("more.log"), b"1").unwrap();
    phone.core.resume(&id).unwrap();
    phone.answer(true);
    phone.finished_all();
    let history = phone.core.history();
    let sent = history.iter().find(|transfer| transfer.id == id).unwrap();
    assert_eq!(sent.files[0].folder.as_ref().unwrap().excluded_files, 2);
    assert_eq!(sent.resumes, 1);
    let saved = phone.downloads.join("project");
    let paths: Vec<_> = contents(&saved).into_iter().map(|(path, _)| path).collect();
    assert_eq!(paths, ["data", "src", "src/main.rs"]);

    let received_id = received(phone);
    assert_eq!(verify(phone, &received_id)["outcome"], "verified");
    fs::write(saved.join("src/main.rs"), b"fn main() {;").unwrap();
    assert_eq!(verify(phone, &received_id)["modified_names"][0], "src/main.rs");

    // Without a path, the app also sees what was added.
    let chosen = phone.data.join("../chosen");
    fs::create_dir(&chosen).unwrap();
    phone.save_to(&chosen);
    phone.select_folder(&folder);
    phone.core.send(std::slice::from_ref(&phone.id), false).unwrap();
    phone.answer(true);
    phone.finished_all();
    fs::write(chosen.join("project/src/added.rs"), b"").unwrap();
    let received_id = received(phone);
    let report = verify(phone, &received_id);
    assert_eq!((&report["outcome"], &report["extra"]), (&"verified".into(), &1.into()));
    fs::remove_dir_all(chosen.join("project")).unwrap();
    assert_eq!(verify(phone, &received_id)["outcome"], "missing");
    // Without the digests of the transfer, nothing is claimed.
    fs::remove_dir_all(phone.data.join("integrity")).unwrap();
    let report = verify(phone, &received_id);
    assert_eq!((&report["outcome"], &report["matching"]), (&"unable".into(), &0.into()));
    fs::create_dir(phone.data.join("integrity")).unwrap();
}

fn ask_for_files(phone: &Phone) {
    let status = |phone: &Phone, side: Side| {
        let requests = phone.core.snapshot().file_requests;
        requests.iter().rfind(|request| request.direction == side).unwrap().clone()
    };
    phone.core.set_foreground(false);
    assert!(phone.core.request_files(&phone.id, &"x".repeat(501)).is_err());
    phone.core.request_files(&phone.id, " The photos, please ").unwrap();
    phone.wait("delivery", |snapshot| {
        snapshot.file_requests.len() == 2
            && snapshot.file_requests.iter().all(|request| {
                matches!(request.status, RequestStatus::Waiting | RequestStatus::Pending)
            })
    });
    let incoming = status(phone, Side::Incoming);
    assert_eq!(incoming.text, "The photos, please");
    let notices = phone.platform.notices.lock().unwrap().clone();
    let notice = notices.iter().find(|notice| notice.key.contains(&incoming.id)).unwrap();
    assert_eq!(notice.kind, NoticeKind::Request);
    phone.core.set_foreground(true);
    // Nothing was chosen, so nothing is sent, and the request stays open.
    assert!(phone.core.answer_file_request(&incoming.id, false).is_err());
    assert_eq!(status(phone, Side::Incoming).status, RequestStatus::Pending);
    phone.core.add_files(vec![phone.document("photo.jpg", b"photo")]);
    phone.core.answer_file_request(&incoming.id, false).unwrap();
    assert!(phone.core.answer_file_request(&incoming.id, false).is_err());
    phone.answer(true);
    phone.finished_all();
    phone.wait("answer", |snapshot| {
        snapshot.file_requests.iter().all(|request| request.status == RequestStatus::Accepted)
    });

    phone.core.request_files(&phone.id, "").unwrap();
    phone.wait("delivery", |snapshot| {
        snapshot.file_requests.iter().any(|request| request.status == RequestStatus::Waiting)
    });
    phone.core.decline_file_request(&status(phone, Side::Incoming).id).unwrap();
    phone.wait("refusal", |snapshot| {
        let declined = |request: &&onyx_mobile_core::app::FileRequest| {
            request.status == RequestStatus::Declined
        };
        snapshot.file_requests.iter().filter(declined).count() == 2
    });
    let id = status(phone, Side::Outgoing).id;
    phone.core.dismiss_file_request(Side::Outgoing, &id);
    assert_eq!(phone.core.snapshot().file_requests.len(), 3);
    // Nobody can deliver the same request again, not even after it was removed.
    let saved = fs::read_to_string(phone.data.join("file_requests.json")).unwrap();
    assert_eq!(saved.matches(&id).count(), 2);
}

fn use_a_preset(phone: &Phone) {
    let folder = phone.documents.join("project");
    phone.select_folder(&folder);
    let lost = phone.document("lost.txt", b"1");
    let path = lost.uri.clone();
    phone.core.add_files(vec![lost]);
    let rules = Rules { extensions: vec!["log".to_owned()], ..Rules::default() };
    phone.core.set_exclusions(rules.clone()).unwrap();
    let recipients = vec![phone.id.clone(), "unknown".to_owned()];
    phone.core.save_transfer("Backup", recipients.clone(), true).unwrap();
    phone.core.save_transfer("backup", recipients, true).unwrap();
    phone.core.save_exclusions("Logs", rules.clone()).unwrap();
    assert!(phone.core.save_exclusions(" ", rules.clone()).is_err());
    phone.core.deselect(None);
    assert!(phone.core.snapshot().exclusions.is_empty());
    let presets = phone.core.snapshot().presets;
    let names: Vec<_> = presets.iter().map(|preset| preset.name.as_str()).collect();
    assert_eq!(names, ["backup", "Logs"]);
    assert!(fs::read_to_string(phone.data.join("presets.json")).unwrap().contains("Logs"));

    fs::remove_file(path).unwrap();
    let prepared = phone.core.use_preset(&presets[0].id).unwrap();
    assert_eq!((prepared.missing, prepared.update), (vec!["lost.txt".to_owned()], true));
    assert_eq!(prepared.recipients, std::slice::from_ref(&phone.id));
    let snapshot = phone.core.snapshot();
    assert_eq!((snapshot.selection.len(), &snapshot.exclusions), (1, &rules));
    // Nothing starts on its own.
    assert!(snapshot.transfers.is_empty() && snapshot.requests.is_empty());
    phone.core.deselect(None);
    phone.core.rename_preset(&presets[1].id, "No logs").unwrap();
    phone.core.delete_preset(&presets[0].id);
    assert_eq!(phone.core.snapshot().presets.len(), 1);
}

fn check_the_connection(phone: &Phone) {
    phone.core.check_link(&phone.id, false).unwrap();
    assert!(phone.core.check_link(&phone.id, false).is_err());
    let link = phone.wait("end", |snapshot| snapshot.link.current.is_none()).link;
    let result = &link.results[0];
    assert_eq!(result.report["problem"], Value::Null, "{result:?}");
    assert_eq!(result.report["remote"]["app"], "0.0.0-test");
    assert!(result.last_contact.is_some() && result.speed.is_none());

    // A device that is testing does not take part in the test of another one.
    phone.core.check_link(&phone.id, true).unwrap();
    let link = phone.wait("end", |snapshot| snapshot.link.current.is_none()).link;
    assert_eq!(link.results[0].report["problem"]["code"], "busy");
    assert!(link.requests.is_empty() && link.serving.is_empty());

    phone.core.test_storage().unwrap();
    phone.core.cancel_storage_test();
    let done = |local: &Option<onyx_mobile_core::app::LocalTest>| {
        local.as_ref().is_some_and(|local| !local.active)
    };
    let link = phone.wait("end", |snapshot| done(&snapshot.link.local)).link;
    assert!(link.local.unwrap().error.is_some());

    for json in [false, true] {
        let saved = phone.core.save_link_report(&phone.id, json, true).unwrap();
        let text = fs::read_to_string(&saved.uri).unwrap();
        assert!(text.contains("0.0.0-test"));
        for private in ["127.0.0.1", "Itself", phone.id.as_str()] {
            assert!(!text.contains(private), "{private}: {text}");
        }
        assert_eq!(serde_json::from_str::<Value>(&text).is_ok(), json);
    }
    assert!(phone.core.check_link("unknown", false).is_err());

    // The request of another device ends with the trust in it.
    let address = format!("127.0.0.1:{}", phone.ports.transfer);
    let record = fs::read(phone.data.join("peers").join(format!("{}.json", phone.id))).unwrap();
    let record: Value = serde_json::from_slice(&record).unwrap();
    let peer = Peer {
        id: phone.id.clone(),
        ca_pem: record["ca_pem"].as_str().unwrap().as_bytes().to_vec(),
    };
    let asking = thread::spawn(move || link::check(&address, &peer, true).unwrap());
    phone.wait("request for a test", |snapshot| !snapshot.link.requests.is_empty());
    phone.core.remove_device(&phone.id).unwrap();
    assert_eq!(asking.join().unwrap().problem.unwrap().code, "declined");
    let snapshot = phone.core.snapshot();
    assert!(snapshot.link.requests.is_empty());
    assert!(snapshot.link.results.is_empty() && snapshot.file_requests.is_empty());
}
