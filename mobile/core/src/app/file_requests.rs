//! Asking a paired device for files, and answering when another one asks.
//!
//! A request only carries a text. It cannot name files of the other device, and nothing is
//! sent before the person there has chosen something. The files then arrive as an ordinary
//! transfer with the usual approval.
use std::io;
use std::path::Path;
use std::sync::Arc;
use std::thread;

use onyx_engine::approval::{self, Decision};
use onyx_engine::file_requests::{Answer, MAX_TEXT, MAX_VALIDITY, Message, send};
use serde::{Deserialize, Serialize};
use time::format_description::well_known::Rfc3339;
use time::{Duration, OffsetDateTime};

use super::{Core, Inner, State};
use crate::network::{now, timestamp};
use crate::platform::{Action, Notice, NoticeKind};
use crate::storage;

const MAX_OPEN: usize = 5;
/// A closed request stays known, so that nobody can deliver it a second time.
const KEPT: Duration = Duration::days(2);
const MAX_KEPT: usize = 200;
const FILE: &str = "file_requests.json";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RequestStatus {
    Sending,
    /// The other device has it.
    Waiting,
    /// The user of this phone has not answered yet.
    Pending,
    Accepted,
    Declined,
    Cancelled,
    /// The other device does not need the files any more.
    Withdrawn,
    Expired,
    Failed,
}

impl RequestStatus {
    fn is_open(self) -> bool {
        matches!(self, Self::Sending | Self::Waiting | Self::Pending)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    Incoming,
    Outgoing,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FileRequest {
    pub id: String,
    pub direction: Side,
    pub peer_id: String,
    pub text: String,
    pub created_at: String,
    pub expires_at: String,
    pub status: RequestStatus,
    pub error: Option<String>,
    /// The user has removed it from the list.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
}

impl FileRequest {
    fn new(id: String, direction: Side, peer_id: &str, text: &str, seconds: u64) -> Self {
        let validity = Duration::seconds(seconds.min(MAX_VALIDITY) as i64);
        Self {
            id,
            direction,
            peer_id: peer_id.to_owned(),
            text: text.to_owned(),
            created_at: now(),
            expires_at: timestamp(OffsetDateTime::now_utc() + validity),
            status: match direction {
                Side::Incoming => RequestStatus::Pending,
                Side::Outgoing => RequestStatus::Sending,
            },
            error: None,
            hidden: false,
        }
    }

    fn left(&self) -> Duration {
        OffsetDateTime::parse(&self.expires_at, &Rfc3339)
            .map_or(Duration::ZERO, |time| time - OffsetDateTime::now_utc())
    }

    fn notice_key(&self) -> String {
        format!("file-request:{}", self.id)
    }
}

pub(super) fn read(data: &Path, paired: &dyn Fn(&str) -> bool) -> Vec<FileRequest> {
    let mut requests: Vec<FileRequest> = storage::read_json(&data.join(FILE)).unwrap_or_default();
    requests.retain(|request| paired(&request.peer_id));
    for request in &mut requests {
        if request.status == RequestStatus::Sending {
            request.status = RequestStatus::Failed;
            request.error = Some("The app was closed before the request was sent.".to_owned());
        }
    }
    requests
}

fn is_current(request: &FileRequest) -> bool {
    request.status.is_open() || request.left() > -KEPT
}

impl State {
    fn open_request(
        &mut self,
        direction: Side,
        id: &str,
        states: &[RequestStatus],
    ) -> Result<&mut FileRequest, String> {
        self.file_requests
            .iter_mut()
            .find(|request| request.direction == direction && request.id == id)
            .filter(|request| states.contains(&request.status))
            .ok_or_else(|| "This request is no longer open.".to_owned())
    }

    fn open_requests(&self, direction: Side, peer_id: &str) -> usize {
        self.file_requests
            .iter()
            .filter(|request| {
                request.direction == direction
                    && request.peer_id == peer_id
                    && request.status.is_open()
            })
            .count()
    }
}

impl Core {
    /// Ask a paired device for files. The answer is a transfer like any other.
    pub fn request_files(&self, fingerprint: &str, text: &str) -> Result<(), String> {
        let text = text.trim();
        if text.chars().count() > MAX_TEXT {
            return Err(format!("The message can have up to {MAX_TEXT} characters."));
        }
        let id = Inner::new_id().map_err(|error| error.to_string())?;
        let request = FileRequest::new(id, Side::Outgoing, fingerprint, text, MAX_VALIDITY);
        let message = Message::Request {
            id: request.id.clone(),
            text: request.text.clone(),
            valid_seconds: MAX_VALIDITY,
        };
        message.check().map_err(|error| error.to_string())?;
        {
            let mut state = self.0.state();
            if !state.is_paired(fingerprint) {
                return Err("This device is not paired any more.".to_owned());
            }
            if !state.is_confirmed(fingerprint) {
                return Err("The pairing of this device is not confirmed.".to_owned());
            }
            if !state.settings.incoming_transfers {
                return Err("Turn on Receive files first, so that files can arrive.".to_owned());
            }
            if state.open_requests(Side::Outgoing, fingerprint) >= MAX_OPEN {
                return Err(format!("There are already {MAX_OPEN} open requests to this device."));
            }
            if state.known_address(fingerprint).is_none() {
                return Err(
                    "No address is known for this device. Use Connect by IP in Devices first."
                        .to_owned(),
                );
            }
            state.file_requests.push(request.clone());
            self.0.save_requests(&mut state);
        }
        let inner = Arc::clone(&self.0);
        self.0.follow(move || inner.deliver(&request, &message));
        Ok(())
    }

    /// Take back a request of this phone.
    pub fn cancel_file_request(&self, id: &str) -> Result<(), String> {
        use RequestStatus::{Sending, Waiting};
        let peer = {
            let mut state = self.0.state();
            let request = state.open_request(Side::Outgoing, id, &[Sending, Waiting])?;
            // One that is still on its way is taken back after it has arrived.
            let delivered = request.status == Waiting;
            request.status = RequestStatus::Cancelled;
            let peer = delivered.then(|| request.peer_id.clone());
            self.0.save_requests(&mut state);
            peer
        };
        if let Some(peer) = peer {
            self.0.tell(peer, Message::Cancel { id: id.to_owned() });
        }
        Ok(())
    }

    pub fn decline_file_request(&self, id: &str) -> Result<(), String> {
        let peer = {
            let mut state = self.0.state();
            let request = state.open_request(Side::Incoming, id, &[RequestStatus::Pending])?;
            request.status = RequestStatus::Declined;
            let (peer, notice) = (request.peer_id.clone(), request.notice_key());
            self.0.platform.withdraw(&notice);
            self.0.save_requests(&mut state);
            peer
        };
        self.0.tell(peer, Message::Decline { id: id.to_owned() });
        Ok(())
    }

    /// Send what the user has selected for a request.
    pub fn answer_file_request(&self, id: &str, update: bool) -> Result<Vec<String>, String> {
        let peer = {
            let mut state = self.0.state();
            let request = state.open_request(Side::Incoming, id, &[RequestStatus::Pending])?;
            if request.left() <= Duration::ZERO {
                return Err("This request is no longer open.".to_owned());
            }
            // A second tap must not send the files twice.
            request.status = RequestStatus::Accepted;
            request.peer_id.clone()
        };
        let sent = self.send(std::slice::from_ref(&peer), update);
        {
            let mut state = self.0.state();
            if let Some(request) = state
                .file_requests
                .iter_mut()
                .find(|request| request.direction == Side::Incoming && request.id == id)
            {
                if sent.is_err() {
                    request.status = RequestStatus::Pending;
                } else {
                    self.0.platform.withdraw(&request.notice_key());
                }
            }
            self.0.save_requests(&mut state);
        }
        if sent.is_ok() {
            self.0.tell(peer, Message::Accept { id: id.to_owned() });
        }
        sent
    }

    /// Remove a closed request from the list.
    pub fn dismiss_file_request(&self, direction: Side, id: &str) {
        let mut state = self.0.state();
        for request in &mut state.file_requests {
            if request.direction == direction && request.id == id && !request.status.is_open() {
                request.hidden = true;
            }
        }
        self.0.save_requests(&mut state);
    }
}

fn describe(answer: io::Result<Answer>) -> Result<(), String> {
    let problem = match answer {
        Ok(Answer::Delivered) => return Ok(()),
        Ok(Answer::Refused) => "The other device did not take the request.",
        Ok(Answer::TooMany) => {
            "The other device has too many open requests from this one. Try again later."
        }
        Ok(Answer::Unavailable) => "ONYX Transfer did not answer on the other device.",
        Ok(Answer::Unsupported) => {
            "The other device cannot receive requests. Update ONYX Transfer there."
        }
        Err(error) => return Err(error.to_string()),
    };
    Err(problem.to_owned())
}

impl Inner {
    fn save_requests(&self, state: &mut State) {
        let old = state.file_requests.len().saturating_sub(MAX_KEPT);
        let mut position = 0;
        state.file_requests.retain(|request| {
            position += 1;
            request.status.is_open() || (position > old && is_current(request))
        });
        self.store(FILE, &state.file_requests);
        self.touch(state);
    }

    /// Do something that waits for another device.
    fn follow(&self, run: impl FnOnce() + Send + 'static) {
        if let Err(error) = thread::Builder::new().name("onyx-request".to_owned()).spawn(run) {
            eprintln!("A message to another device could not be sent: {error}");
        }
    }

    fn deliver(&self, request: &FileRequest, message: &Message) {
        let result = describe(self.send_message(&request.peer_id, message));
        let cancelled = {
            let mut state = self.state();
            let Some(known) = state
                .file_requests
                .iter_mut()
                .find(|other| other.direction == Side::Outgoing && other.id == request.id)
            else {
                return;
            };
            if known.status == RequestStatus::Sending {
                match &result {
                    Ok(()) => known.status = RequestStatus::Waiting,
                    Err(error) => {
                        known.status = RequestStatus::Failed;
                        known.error = Some(error.clone());
                    }
                }
            }
            let cancelled = known.status == RequestStatus::Cancelled && result.is_ok();
            self.save_requests(&mut state);
            cancelled
        };
        if cancelled {
            let _ = self.send_message(&request.peer_id, &Message::Cancel { id: request.id.clone() });
        }
    }

    fn send_message(&self, peer_id: &str, message: &Message) -> io::Result<Answer> {
        let address = self.state().known_address(peer_id).ok_or_else(|| {
            io::Error::new(io::ErrorKind::NotFound, "No address is known for this device.")
        })?;
        send(&address.to_string(), &self.trust.peer(peer_id)?, message)
    }

    /// Tell the other device about a decision. It also finds out without this, because every
    /// request expires.
    fn tell(self: &Arc<Self>, peer_id: String, message: Message) {
        let inner = Arc::clone(self);
        self.follow(move || {
            if let Err(error) = describe(inner.send_message(&peer_id, &message)) {
                eprintln!("The other device did not get an answer: {error}");
            }
        });
    }

    /// Another device waits for a moment until its message is taken.
    pub(super) fn message_received(&self, request: u64, peer_id: &str, message: &Message) {
        let (decision, notice) = self.take_message(peer_id, message);
        approval::decide(request, decision);
        if let Some(notice) = notice {
            self.notify_hidden(&notice);
        }
    }

    fn take_message(&self, peer_id: &str, message: &Message) -> (Decision, Option<Notice>) {
        let refused = || (Decision::decline(), None);
        let mut state = self.state();
        if let Message::Request { id, text, valid_seconds } = message {
            let known = state
                .file_requests
                .iter()
                .any(|request| request.direction == Side::Incoming && request.id == *id);
            if known || !state.is_confirmed(peer_id) {
                return refused();
            }
            if state.open_requests(Side::Incoming, peer_id) >= MAX_OPEN {
                return (Decision { busy: true, ..Decision::default() }, None);
            }
            let request =
                FileRequest::new(id.clone(), Side::Incoming, peer_id, text, *valid_seconds);
            let notice = Notice {
                key: request.notice_key(),
                kind: NoticeKind::Request,
                title: format!("{} is requesting files", state.peer_name(peer_id)),
                text: if text.is_empty() {
                    "Open the request to choose what you want to send.".to_owned()
                } else {
                    text.clone()
                },
                open: request.notice_key(),
                actions: vec![Action::new(format!("decline_files:{id}"), "Decline")],
            };
            state.file_requests.push(request);
            self.save_requests(&mut state);
            return (Decision::accept(), Some(notice));
        }
        let outgoing = &[RequestStatus::Sending, RequestStatus::Waiting][..];
        let (direction, before, after, id) = match message {
            Message::Cancel { id } => {
                (Side::Incoming, &[RequestStatus::Pending][..], RequestStatus::Withdrawn, id)
            }
            Message::Decline { id } => (Side::Outgoing, outgoing, RequestStatus::Declined, id),
            Message::Accept { id } => (Side::Outgoing, outgoing, RequestStatus::Accepted, id),
            Message::Request { .. } => return refused(),
        };
        // Only the device that is part of a request can change it.
        let request = state.open_request(direction, id, before);
        let Some(request) = request.ok().filter(|request| request.peer_id == peer_id) else {
            return refused();
        };
        request.status = after;
        let key = request.notice_key();
        self.save_requests(&mut state);
        drop(state);
        if direction == Side::Incoming {
            self.platform.withdraw(&key);
        }
        (Decision::accept(), None)
    }

    /// Close requests that nobody has answered in time.
    pub(super) fn review_requests(&self) {
        let mut state = self.state();
        let mut expired = Vec::new();
        for request in &mut state.file_requests {
            if matches!(request.status, RequestStatus::Waiting | RequestStatus::Pending)
                && request.left() <= Duration::ZERO
            {
                request.status = RequestStatus::Expired;
                expired.push(request.notice_key());
            }
        }
        if !expired.is_empty() {
            self.save_requests(&mut state);
            drop(state);
            for key in expired {
                self.platform.withdraw(&key);
            }
        }
    }

    pub(super) fn forget_requests(&self, state: &mut State, fingerprint: &str) {
        for request in &state.file_requests {
            if request.peer_id == fingerprint && request.direction == Side::Incoming {
                self.platform.withdraw(&request.notice_key());
            }
        }
        state.file_requests.retain(|request| request.peer_id != fingerprint);
        self.save_requests(state);
    }
}
