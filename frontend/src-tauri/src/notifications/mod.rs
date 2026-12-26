//! Native notifications for requests that need an answer while the window is in
//! the background, and for transfers that Auto-Accept has answered. A notification
//! only leads back to the app. It carries no peer-supplied text and has no buttons
//! that could answer the request.
#[cfg(target_os = "linux")]
#[path = "linux.rs"]
mod platform;
#[cfg(target_os = "macos")]
#[path = "macos.rs"]
mod platform;
#[cfg(windows)]
#[path = "windows.rs"]
mod platform;

use std::sync::{Mutex, MutexGuard, PoisonError};

use serde::Serialize;
use tauri::{AppHandle, Emitter};

use crate::backend::{
    api::ApiError,
    model::{ApprovalStatus, FileRequestStatus, Snapshot, Status, View},
};
use crate::tray;

const OPENED_EVENT: &str = "notification-opened";

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Permission {
    Allowed,
    // Linux desktops do not report this.
    #[cfg_attr(target_os = "linux", allow(dead_code))]
    Blocked,
    Unavailable,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Transfer,
    AutoAccepted,
    Pairing,
    FileRequest,
    LinkTest,
}

impl Kind {
    // These texts can appear on a lock screen, so they name no file or device.
    fn text(self) -> (&'static str, &'static str) {
        match self {
            Self::Transfer => (
                "Incoming transfer request",
                "A paired device wants to send you a file or folder. Open ONYX Transfer to review it.",
            ),
            Self::AutoAccepted => (
                "Transfer accepted automatically",
                "A paired device is sending you a file or folder. Open ONYX Transfer to see it.",
            ),
            Self::Pairing => (
                "Pairing request",
                "A device on your network wants to pair. Open ONYX Transfer to review it.",
            ),
            Self::FileRequest => (
                "File request",
                "A paired device is requesting files. Open ONYX Transfer to choose what to send.",
            ),
            Self::LinkTest => (
                "Speed test",
                "A paired device wants to test the connection. Open ONYX Transfer to review it.",
            ),
        }
    }
}

type Request = (String, Kind);

#[derive(Default)]
struct State {
    focused: bool,
    known: Vec<Request>,
}

#[derive(Default)]
struct Changes {
    show: Vec<Request>,
    withdraw: Vec<Request>,
}

impl State {
    fn apply(&mut self, status: Status, snapshot: Option<&Snapshot>) -> Changes {
        let current = match snapshot {
            Some(snapshot) => requests(snapshot),
            // The same requests can still be waiting after a short interruption.
            None if status == Status::Reconnecting => return Changes::default(),
            None => Vec::new(),
        };
        let known = std::mem::replace(&mut self.known, current);
        let added = |request: &&Request| !known.contains(request);
        let enabled = snapshot.is_some_and(|snapshot| snapshot.settings.notifications);
        Changes {
            show: if enabled && !self.focused {
                self.known.iter().filter(added).cloned().collect()
            } else {
                Vec::new()
            },
            withdraw: known
                .into_iter()
                .filter(|request| !self.known.contains(request))
                .collect(),
        }
    }
}

fn requests(snapshot: &Snapshot) -> Vec<Request> {
    let transfers = snapshot
        .pending_requests
        .iter()
        .filter(|request| request.status == ApprovalStatus::Pending)
        .map(|request| (request.id.clone(), Kind::Transfer));
    let accepted = snapshot
        .auto_accepted
        .iter()
        .map(|transfer| (transfer.id.clone(), Kind::AutoAccepted));
    let pairing = snapshot
        .pairing
        .sessions
        .iter()
        .filter(|session| session.role == "receiver" && session.phase == "request")
        .map(|session| (session.id.clone(), Kind::Pairing));
    let files = snapshot
        .file_requests
        .iter()
        .filter(|request| request.status == FileRequestStatus::Pending)
        .map(|request| (request.id.clone(), Kind::FileRequest));
    let tests = snapshot
        .link
        .requests
        .iter()
        .map(|request| (request.id.clone(), Kind::LinkTest));
    transfers
        .chain(accepted)
        .chain(pairing)
        .chain(files)
        .chain(tests)
        .collect()
}

#[derive(Default)]
pub struct Notifications(Mutex<State>);

impl Notifications {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn update(&self, app: &AppHandle, view: &View) {
        // The platform calls can need the main thread, which also takes this
        // lock when the focus changes. Release it first.
        let changes = self.state().apply(view.status, view.snapshot.as_ref());
        for (id, _) in changes.withdraw {
            platform::withdraw(app, id);
        }
        for (id, kind) in changes.show {
            let (title, body) = kind.text();
            platform::show(app, id, title, body);
        }
    }

    pub fn set_focused(&self, app: &AppHandle, focused: bool) {
        let mut state = self.state();
        state.focused = focused;
        if !focused {
            return;
        }
        // The requests are visible in the window now.
        let shown: Vec<_> = state.known.iter().map(|(id, _)| id.clone()).collect();
        drop(state);
        for id in shown {
            platform::withdraw(app, id);
        }
    }
}

pub fn initialize(app: &AppHandle) {
    platform::initialize(app);
}

// The request may have expired by now. The page then has nothing to focus and
// shows the outcome instead.
fn open(app: &AppHandle, id: &str) {
    tray::show_window(app);
    let _ = app.emit_to("main", OPENED_EVENT, id);
}

#[tauri::command]
pub async fn get_notification_permission(app: AppHandle) -> Result<Permission, ApiError> {
    tauri::async_runtime::spawn_blocking(move || platform::permission(&app))
        .await
        .map_err(|_| {
            ApiError::new(
                "notifications",
                "Could not check the notification permission.",
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot(transfers: &[(&str, &str)], pairing: &[(&str, &str, &str)]) -> Snapshot {
        serde_json::from_value(serde_json::json!({
            "jobs": [], "devices": [], "transfers": [],
            "settings": {
                "device_name": "Test", "receive_directory": "/tmp",
                "max_outgoing_sessions": 4, "automatic_discovery": true
            },
            "pending_requests": transfers.iter().map(|(id, status)| serde_json::json!({
                "id": id, "peer_id": "a", "filename": "secret plans.txt",
                "total_bytes": 1, "status": status
            })).collect::<Vec<_>>(),
            "pairing": {
                "results": [],
                "sessions": pairing.iter().map(|(id, role, phase)| serde_json::json!({
                    "id": id, "role": role, "phase": phase, "name": "Neighbor",
                    "fingerprint": "b", "expires_at": "", "remaining": 3, "incorrect": false
                })).collect::<Vec<_>>()
            }
        }))
        .unwrap()
    }

    fn ids(requests: &[Request]) -> Vec<&str> {
        requests.iter().map(|(id, _)| id.as_str()).collect()
    }

    #[test]
    fn each_open_request_is_shown_once_and_withdrawn_when_it_closes() {
        let mut state = State::default();
        let first = snapshot(
            &[("job:1", "pending"), ("job:2", "responded"), ("job:3", "preparing")],
            &[("in", "receiver", "request"), ("out", "initiator", "waiting")],
        );
        let changes = state.apply(Status::Connected, Some(&first));
        assert_eq!(
            changes.show,
            [("job:1".into(), Kind::Transfer), ("in".into(), Kind::Pairing)]
        );
        assert!(changes.withdraw.is_empty());

        // A reconnect must not repeat a notification.
        let changes = state.apply(Status::Reconnecting, None);
        assert!(changes.show.is_empty() && changes.withdraw.is_empty());
        let changes = state.apply(Status::Connected, Some(&first));
        assert!(changes.show.is_empty() && changes.withdraw.is_empty());

        // The transfer expired and the pairing was accepted.
        let next = snapshot(&[], &[("in", "receiver", "code")]);
        let changes = state.apply(Status::Connected, Some(&next));
        assert!(changes.show.is_empty());
        assert_eq!(ids(&changes.withdraw), ["job:1", "in"]);

        state.apply(Status::Connected, Some(&first));
        let changes = state.apply(Status::Error, None);
        assert_eq!(ids(&changes.withdraw), ["job:1", "in"]);
    }

    #[test]
    fn a_focused_window_or_the_setting_suppresses_notifications() {
        let mut state = State { focused: true, ..State::default() };
        let first = snapshot(&[("job:1", "pending")], &[]);
        assert!(state.apply(Status::Connected, Some(&first)).show.is_empty());

        state.focused = false;
        let mut second = snapshot(&[("job:1", "pending"), ("job:2", "pending")], &[]);
        let changes = state.apply(Status::Connected, Some(&second));
        assert_eq!(ids(&changes.show), ["job:2"]);

        // A transfer that needs no answer is reported once under its own text.
        let mut accepted = second.clone();
        accepted.pending_requests.pop();
        accepted.auto_accepted = serde_json::from_value(serde_json::json!([{
            "id": "job:3", "peer_id": "a", "filename": "secret plans.txt", "total_bytes": 1,
            "receive_directory": "/tmp", "accepted_at": ""
        }]))
        .unwrap();
        let changes = state.apply(Status::Connected, Some(&accepted));
        assert_eq!(changes.show, [("job:3".into(), Kind::AutoAccepted)]);
        assert!(state.apply(Status::Connected, Some(&accepted)).show.is_empty());

        // Someone else's text never appears in a notification.
        let mut asked = accepted.clone();
        asked.file_requests = serde_json::from_value(serde_json::json!([{
            "id": "ask", "direction": "incoming", "peer_id": "a", "text": "secret",
            "created_at": "", "expires_at": "", "status": "pending", "error": null
        }]))
        .unwrap();
        let changes = state.apply(Status::Connected, Some(&asked));
        assert_eq!(changes.show, [("ask".into(), Kind::FileRequest)]);
        asked.file_requests[0].status = FileRequestStatus::Withdrawn;
        let changes = state.apply(Status::Connected, Some(&asked));
        assert_eq!(ids(&changes.withdraw), ["ask"]);

        second.settings.notifications = false;
        second.pending_requests[0].id = "job:4".into();
        assert!(state.apply(Status::Connected, Some(&second)).show.is_empty());
    }
}
