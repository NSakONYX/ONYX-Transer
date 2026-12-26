//! Groups of devices, and sending to several devices at once.
mod common;

use std::fs;

use common::Phone;
use onyx_mobile_core::app::Snapshot;
use onyx_mobile_core::identity::Identity;
use onyx_mobile_core::testing::TestPlatform;
use onyx_mobile_core::transfer::{Status, Wait};

#[test]
fn a_group_sends_to_every_device_on_its_own() {
    let root = tempfile::tempdir().unwrap();
    // A second paired device that is never there.
    let other = tempfile::tempdir().unwrap();
    let absent = Identity::open(other.path(), &TestPlatform::new(other.path())).unwrap();
    let phone = Phone::open_with(root.path(), &[&absent]);
    phone.wait("receiver", |snapshot| snapshot.receiver.running);
    let core = &phone.core;
    let both = vec![phone.id.clone(), absent.fingerprint.clone()];

    // Names are unique, and only paired devices can be members.
    core.save_group(None, " Home ", both.clone()).unwrap();
    core.save_group(None, "Empty", Vec::new()).unwrap();
    assert!(core.save_group(None, "HOME", Vec::new()).is_err());
    assert!(core.save_group(None, "", Vec::new()).is_err());
    assert!(core.save_group(None, "a\nb", Vec::new()).is_err());
    assert!(core.save_group(None, "Strangers", vec!["0".repeat(64)]).is_err());
    assert!(core.save_group(Some("unknown"), "Other", Vec::new()).is_err());
    let groups = core.snapshot().groups;
    let names: Vec<_> = groups.iter().map(|group| group.name.as_str()).collect();
    assert_eq!(names, ["Empty", "Home"]);
    let twice = [both.clone(), both.clone()].concat();
    core.save_group(Some(&groups[1].id), "Living room", twice).unwrap();
    core.delete_group(&groups[0].id);
    let groups = core.snapshot().groups;
    assert_eq!((groups.len(), groups[0].name.as_str()), (1, "Living room"));
    assert_eq!(groups[0].members, both);

    // One device answers, the other one is not there. Neither of them waits for the other.
    let results = |snapshot: &Snapshot| {
        let operation = &snapshot.operations[0];
        assert_eq!(operation.recipients, both);
        let known = snapshot.transfers.iter().cloned().chain(core.history());
        let mut parts: Vec<_> =
            known.filter(|transfer| operation.transfers.contains(&transfer.id)).collect();
        parts.sort_by_key(|transfer| transfer.peer_id != phone.id);
        parts
    };
    core.add_files(vec![phone.document("a.txt", b"a")]);
    assert_eq!(core.send(&groups[0].members, false).unwrap().len(), 2);
    phone.answer(false);
    let snapshot = phone.wait("answer of one device", |snapshot| {
        snapshot.transfers.len() == 1 && snapshot.transfers[0].wait == Some(Wait::Device)
    });
    let parts = results(&snapshot);
    assert_eq!((parts[0].status, parts[1].status), (Status::Declined, Status::Queued));

    // Only the device that has declined is asked again.
    let id = snapshot.operations[0].id.clone();
    core.retry_operation(&id, Some(&phone.id)).unwrap();
    phone.answer(true);
    let snapshot = phone.wait("second attempt", |snapshot| {
        snapshot.transfers.len() == 1 && results(snapshot)[0].status == Status::Completed
    });
    assert_eq!(results(&snapshot).len(), 2);
    assert_eq!(fs::read(phone.downloads.join("a.txt")).unwrap(), b"a");
    assert!(core.retry_operation(&id, Some(&phone.id)).is_err());
    assert!(core.retry_operation("unknown", None).is_err());

    // A single device needs no summary.
    phone.send(vec![phone.document("b.txt", b"b")]);
    phone.answer(true);
    phone.wait("end", |snapshot| snapshot.transfers.len() == 1);
    assert_eq!(core.snapshot().operations.len(), 1);

    // Without the trust, a device is in no group, and nothing waits for it any more.
    core.remove_device(&absent.fingerprint).unwrap();
    let snapshot = phone.wait("end of the waiting transfer", |snapshot| snapshot.transfers.is_empty());
    assert_eq!(snapshot.groups[0].members, std::slice::from_ref(&phone.id));
    assert_eq!(results(&snapshot)[1].status, Status::Cancelled);
    let saved = fs::read_to_string(phone.data.join("groups.json")).unwrap();
    assert!(!saved.contains(&absent.fingerprint));
    // Deleting a group is not about trust.
    core.delete_group(&groups[0].id);
    let snapshot = core.snapshot();
    assert!(snapshot.groups.is_empty() && snapshot.devices.iter().any(|device| device.paired));

    core.dismiss_operation(&id);
    assert!(core.snapshot().operations.is_empty());
    core.add_files(vec![phone.document("c.txt", b"c")]);
    assert!(core.send(&both, false).is_err());
}
