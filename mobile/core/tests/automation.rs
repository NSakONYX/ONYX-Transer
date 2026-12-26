//! What the phone does without asking: the queue, Auto-Accept and notifications.
mod common;

use std::fs;

use common::Phone;
use onyx_mobile_core::platform::{Conditions, Heat, NoticeKind};
use onyx_mobile_core::profile::Profile;
use onyx_mobile_core::transfer::{Direction, Status, Transfer, Wait};

#[test]
fn the_phone_decides_only_what_the_user_has_allowed() {
    let root = tempfile::tempdir().unwrap();
    let phone = Phone::open(root.path());
    phone.wait("receiver", |snapshot| snapshot.receiver.running);
    let data = vec![7; 2_000_000];

    // Every request needs an answer until the user decides otherwise.
    phone.send(vec![phone.document("asked.txt", b"1")]);
    phone.answer(true);
    phone.finished();
    let profile = Profile {
        alias: Some("My laptop".to_owned()),
        auto_accept: true,
        auto_accept_limit: 1_000_000,
        ..Profile::default()
    };
    phone.core.update_profile(&phone.id, profile.clone()).unwrap();
    assert!(phone.core.update_profile("unknown", profile.clone()).is_err());

    phone.send(vec![phone.document("accepted.txt", b"2")]);
    let [_, received] = phone.finished();
    assert!(received.auto_accepted);
    assert_eq!(received.peer_name, "My laptop");
    assert_eq!(fs::read(phone.downloads.join("accepted.txt")).unwrap(), b"2");

    // A taken name and a large file need the user.
    for (name, contents, reason) in [
        ("accepted.txt", &b"3"[..], "same name"),
        ("large.bin", &data, "size limit"),
    ] {
        phone.send(vec![phone.document(name, contents)]);
        let request = phone.wait("request", |snapshot| !snapshot.requests.is_empty());
        let notice = request.requests[0].notice.clone().unwrap();
        assert!(notice.starts_with("Auto-Accept did not apply.") && notice.contains(reason));
        phone.answer(true);
        let [_, received] = phone.finished();
        assert!(!received.auto_accepted);
    }
    assert_eq!(fs::read(phone.downloads.join("accepted.txt")).unwrap(), b"2");

    // Only two transfers run at the same time. The others follow on their own.
    let ids: Vec<_> = (0..4)
        .map(|number| phone.send(vec![phone.document(&format!("queued {number}"), &data)]))
        .collect();
    let waiting = |transfer: &&Transfer| transfer.status == Status::Queued;
    let snapshot = phone.wait("queue", |snapshot| snapshot.requests.len() == 2);
    let queued: Vec<_> = snapshot.transfers.iter().filter(waiting).collect();
    assert_eq!(queued.len(), 2);
    assert!(queued.iter().all(|transfer| transfer.wait == Some(Wait::Turn)));
    assert!(ids[2..].iter().all(|id| queued.iter().any(|transfer| transfer.id == *id)));
    // A waiting transfer survives the end of the application, and it can be cancelled.
    let saved = fs::read(phone.data.join("transfers.json")).unwrap();
    let saved: Vec<Transfer> = serde_json::from_slice(&saved).unwrap();
    assert_eq!(saved.iter().filter(waiting).count(), 2);
    phone.core.cancel(&ids[3]);
    for _ in 0..3 {
        phone.answer(true);
    }
    phone.wait("end", |snapshot| snapshot.transfers.is_empty());
    assert!(phone.downloads.join("queued 2").exists());
    assert!(!phone.downloads.join("queued 3").exists());
    phone.core.clear_history(None);

    // A hot phone does not start anything new.
    *phone.platform.conditions.lock().unwrap() =
        Conditions { heat: Heat::Critical, saves_power: false };
    let id = phone.send(vec![phone.document("hot.txt", b"4")]);
    // The first attempt can come before the system was asked.
    let cooled = |snapshot: &onyx_mobile_core::app::Snapshot| {
        snapshot.transfers.iter().any(|transfer| {
            transfer.id == id && transfer.wait == Some(Wait::Heat)
        })
    };
    if phone.transfer(&id).is_some_and(|transfer| transfer.status == Status::Queued) {
        phone.wait("heat", cooled);
    }
    *phone.platform.conditions.lock().unwrap() = Conditions::default();
    phone.wait("end", |snapshot| snapshot.transfers.is_empty());
    phone.core.clear_history(None);

    // Hidden, the phone tells about requests, also about one that the user has left without an
    // answer. The notice goes with the request.
    phone.core.update_profile(&phone.id, Profile::default()).unwrap();
    phone.send(vec![phone.document("noticed.txt", b"5")]);
    let request = phone.wait("request", |snapshot| !snapshot.requests.is_empty()).requests;
    let notices = || phone.platform.notices.lock().unwrap().clone();
    assert!(notices().is_empty());
    phone.core.set_foreground(false);
    phone.wait("notice", |_| !notices().is_empty());
    assert_eq!(notices()[0].kind, NoticeKind::Request);
    assert_eq!(notices()[0].open, format!("request:{}", request[0].id));
    phone.core.act(&notices()[0].actions[0].id);
    let [sent, received] = phone.finished();
    assert_eq!((sent.status, received.status), (Status::Declined, Status::Declined));
    assert!(notices().iter().all(|notice| notice.kind == NoticeKind::Problem));

    // The receiver stays only if the user wants it, and the notification can end that.
    let mut settings = phone.core.snapshot().settings;
    settings.keep_receiver = true;
    phone.core.update_settings(settings).unwrap();
    let activity = || phone.platform.activity.lock().unwrap().clone();
    phone.wait("kept receiver", |_| {
        activity().is_some_and(|activity| !activity.busy && activity.title.starts_with("Ready"))
    });
    phone.core.act(&activity().unwrap().actions[0].id);
    phone.wait("end of the activity", |snapshot| {
        activity().is_none() && !snapshot.settings.keep_receiver
    });
    phone.core.set_foreground(true);
    phone.wait("receiver", |snapshot| snapshot.receiver.running);

    // Shared documents do not replace what is prepared without asking.
    phone.core.add_files(vec![phone.document("prepared", b"6")]);
    assert_eq!(phone.core.share(vec![phone.document("shared", b"7")]), None);
    let snapshot = phone.core.snapshot();
    assert_eq!((snapshot.selection.len(), snapshot.shared.unwrap().count), (1, 1));
    phone.core.answer_share("add");
    assert_eq!(phone.core.snapshot().selection.len(), 2);
    phone.core.share(vec![phone.document("other", b"8")]);
    phone.core.answer_share("replace");
    let snapshot = phone.core.snapshot();
    assert_eq!(snapshot.selection[0].name, "other");
    assert!(snapshot.shared.is_none() && snapshot.selection.len() == 1);

    // Something sent earlier can be sent again as long as it still exists.
    let kept = phone.document("kept", b"9");
    let lost = phone.document("lost", b"10");
    let path = lost.uri.clone();
    phone.core.deselect(None);
    phone.send(vec![kept, lost]);
    phone.answer(true);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while phone.core.history().len() < 2 {
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    fs::remove_file(path).unwrap();
    let history = phone.core.history();
    let sent = history.iter().find(|transfer| transfer.direction == Direction::Send).unwrap();
    let resent = phone.core.resend(&sent.id).unwrap();
    assert_eq!((resent.added, resent.missing), (1, vec!["lost".to_owned()]));

    // Without trust, nothing of the profile is left.
    phone.core.update_profile(&phone.id, profile).unwrap();
    phone.core.remove_device(&phone.id).unwrap();
    let saved = fs::read_to_string(phone.data.join("profiles.json")).unwrap();
    assert_eq!(saved, "{}");
}
