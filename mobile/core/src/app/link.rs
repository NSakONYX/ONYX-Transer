//! ONYX Link: checks of the connection to a paired device and how fast this phone is.
//!
//! The engine does all measurements. A speed test needs the consent of the other device, and
//! this module answers when another device asks for one. Results stay on this phone. They have
//! the same form as on the desktop, so both user interfaces can share their code.
use std::collections::HashMap;
use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;

use onyx_engine::approval::{self, Decision};
use onyx_engine::events::Event;
use onyx_engine::{link, local_test, session};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use time::{Duration, OffsetDateTime};

use super::{Core, Inner, State};
use crate::network::{now, timestamp};
use crate::platform::{Action, Notice, NoticeKind};
use crate::profile::LinkTests;
use crate::storage;

/// How long the engine waits for the consent to a test.
const ASK_TIME: Duration = Duration::seconds(45);
const TRANSFER_ACTIVE: &str = "A transfer is active. Run the speed test when it has finished.";

#[derive(Clone, Debug, Serialize)]
pub struct Check {
    pub peer_id: String,
    /// With a speed test.
    pub test: bool,
    pub started_at: String,
    /// The latest report of the engine.
    pub report: Option<Value>,
    #[serde(skip)]
    session: Option<u64>,
    #[serde(skip)]
    cancelled: bool,
}

/// The last check of a device, with its last speed test.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CheckResult {
    pub peer_id: String,
    pub checked_at: String,
    pub report: Value,
    pub speed: Option<Value>,
    pub last_contact: Option<String>,
}

/// Another device wants to run a speed test with this one.
#[derive(Clone, Debug, Serialize)]
pub struct LinkRequest {
    pub id: String,
    pub peer_id: String,
    pub seconds: u64,
    pub max_bytes: u64,
    pub expires_at: String,
    #[serde(skip)]
    request: u64,
}

#[derive(Clone, Debug, Serialize)]
pub struct Serving {
    pub id: String,
    pub peer_id: String,
    #[serde(skip)]
    session: u64,
}

/// The test of the storage and the checksums of this phone.
#[derive(Clone, Debug, Default, Serialize)]
pub struct LocalTest {
    pub active: bool,
    pub report: Option<Value>,
    pub error: Option<String>,
    pub finished_at: Option<String>,
    #[serde(skip)]
    cancelled: Arc<AtomicBool>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct LinkState {
    pub current: Option<Check>,
    pub results: Vec<CheckResult>,
    pub requests: Vec<LinkRequest>,
    /// Speed tests that other devices run with this one.
    pub serving: Vec<Serving>,
    pub local: Option<LocalTest>,
}

impl LinkState {
    pub(super) fn open(results: Vec<CheckResult>) -> Self {
        Self { results, ..Self::default() }
    }

    pub(super) fn is_active(&self) -> bool {
        self.current.is_some() || !self.serving.is_empty() || self.tests_storage()
    }

    fn tests_storage(&self) -> bool {
        self.local.as_ref().is_some_and(|local| local.active)
    }
}

impl Core {
    /// Check the connection to a paired device, with a speed test if the user wants one.
    pub fn check_link(&self, fingerprint: &str, test: bool) -> Result<(), String> {
        let peer = self.0.trust.peer(fingerprint).map_err(|_| "This device is not paired any more.")?;
        let address = {
            let mut state = self.0.state();
            if state.link.current.is_some() {
                return Err("Another connection check is still running.".to_owned());
            }
            if test && state.is_transferring() {
                return Err(TRANSFER_ACTIVE.to_owned());
            }
            if test && state.link.tests_storage() {
                return Err(
                    "The test of this phone is still running. Run the speed test after it.".to_owned(),
                );
            }
            let address = state.known_address(fingerprint).ok_or(
                "No address is known for this device. Use Connect by IP in Devices first.",
            )?;
            state.link.current = Some(Check {
                peer_id: fingerprint.to_owned(),
                test,
                started_at: now(),
                report: None,
                session: None,
                cancelled: false,
            });
            self.0.touch(&mut state);
            address.to_string()
        };
        let inner = Arc::clone(&self.0);
        let started = thread::Builder::new().name("onyx-link".to_owned()).spawn(move || {
            let result = link::check(&address, &peer, test);
            inner.check_finished(result.err());
        });
        started.map(drop).map_err(|error| {
            self.0.state().link.current = None;
            error.to_string()
        })
    }

    pub fn cancel_link_check(&self) {
        let session = {
            let mut state = self.0.state();
            let Some(check) = &mut state.link.current else {
                return;
            };
            check.cancelled = true;
            check.session
        };
        if let Some(session) = session {
            session::cancel(session);
        }
    }

    /// Agree to a speed test of another device, or decline it.
    pub fn answer_link_request(&self, id: &str, accept: bool) -> Result<(), String> {
        let (request, busy) = {
            let mut state = self.0.state();
            let position = state.link.requests.iter().position(|request| request.id == id);
            let position = position.ok_or("The other device no longer waits for an answer.")?;
            let request = state.link.requests.remove(position);
            self.0.touch(&mut state);
            (request, accept && state.is_transferring())
        };
        self.0.platform.withdraw(&notice_key(&request.id));
        approval::decide(
            request.request,
            Decision { accept: accept && !busy, busy, ..Decision::default() },
        );
        if busy { Err(TRANSFER_ACTIVE.to_owned()) } else { Ok(()) }
    }

    /// End the speed tests that other devices run with this one.
    pub fn stop_serving(&self) {
        let sessions: Vec<_> =
            self.0.state().link.serving.iter().map(|serving| serving.session).collect();
        for id in sessions {
            session::cancel(id);
        }
    }

    /// Measure the storage of this phone and how fast it calculates checksums.
    pub fn test_storage(&self) -> Result<(), String> {
        let cancelled = Arc::new(AtomicBool::new(false));
        {
            let mut state = self.0.state();
            if state.link.tests_storage() {
                return Err("Another test of this phone is still running.".to_owned());
            }
            if state.is_transferring() || state.link.is_active() {
                return Err("Something else is active. Run the test when it has finished.".to_owned());
            }
            state.link.local = Some(LocalTest {
                active: true,
                cancelled: Arc::clone(&cancelled),
                ..LocalTest::default()
            });
            self.0.touch(&mut state);
        }
        let inner = Arc::clone(&self.0);
        let started = thread::Builder::new().name("onyx-storage-test".to_owned()).spawn(move || {
            let mut check = || {
                if cancelled.load(Ordering::Relaxed) {
                    return Err(io::Error::other("The test was cancelled."));
                }
                Ok(())
            };
            // Received files arrive in this directory, and it is on the disk of the phone.
            let result = local_test::run(&inner.outbox, &mut check, &mut |report| {
                inner.change_local(|local| local.report = serde_json::to_value(report).ok());
            });
            inner.change_local(|local| {
                local.active = false;
                local.finished_at = Some(now());
                match result {
                    Ok(report) => local.report = serde_json::to_value(report).ok(),
                    Err(error) => local.error = Some(error.to_string()),
                }
            });
        });
        started.map(drop).map_err(|error| {
            self.0.change_local(|local| local.active = false);
            error.to_string()
        })
    }

    pub fn cancel_storage_test(&self) {
        if let Some(local) = &self.0.state().link.local {
            local.cancelled.store(true, Ordering::Relaxed);
        }
    }
}

fn notice_key(id: &str) -> String {
    format!("link:{id}")
}

impl Inner {
    fn change_local(&self, change: impl FnOnce(&mut LocalTest)) {
        let mut state = self.state();
        if let Some(local) = &mut state.link.local {
            change(local);
        }
        self.touch(&mut state);
    }

    pub(super) fn link_event(&self, event: &Event<'_>) {
        match event {
            Event::LinkReport { report } => {
                let mut state = self.state();
                let Some(check) = &mut state.link.current else {
                    return;
                };
                check.session = Some(report.session_id);
                check.report = serde_json::to_value(report).ok();
                let cancelled = check.cancelled;
                if report.remote.is_some() {
                    let peer = check.peer_id.clone();
                    self.contact(&mut state, &peer);
                }
                self.touch(&mut state);
                drop(state);
                if cancelled {
                    session::cancel(report.session_id);
                }
            }
            Event::LinkRequest { request_id, peer_id, seconds, max_bytes, .. } => {
                self.link_requested(*request_id, peer_id, *seconds, *max_bytes);
            }
            Event::LinkServing { session_id, peer_id, active } => {
                let mut state = self.state();
                state.link.serving.retain(|serving| serving.session != *session_id);
                if *active {
                    state.link.serving.push(Serving {
                        id: session_id.to_string(),
                        peer_id: (*peer_id).to_owned(),
                        session: *session_id,
                    });
                }
                self.touch(&mut state);
            }
            _ => {}
        }
    }

    fn check_finished(&self, error: Option<io::Error>) {
        let mut state = self.state();
        let Some(check) = state.link.current.take() else {
            return;
        };
        let mut report = check.report.unwrap_or_else(|| json!({ "address": null }));
        let answered = !report["remote"].is_null() || !report["problem"].is_null();
        if report["stage"] != "finished" || !answered {
            let (code, message) = if check.cancelled {
                ("cancelled", "The check was cancelled.".to_owned())
            } else {
                let error = error.map(|error| error.to_string());
                ("connection", error.unwrap_or_else(|| "The check ended unexpectedly.".to_owned()))
            };
            report["stage"] = "finished".into();
            report["problem"] = json!({ "code": code, "message": message });
        }
        if state.is_paired(&check.peer_id) {
            let position =
                state.link.results.iter().position(|result| result.peer_id == check.peer_id);
            let previous = position.map(|position| state.link.results.remove(position));
            // A failed or shorter check does not replace the last speeds.
            let (mut speed, mut last_contact) =
                previous.map(|result| (result.speed, result.last_contact)).unwrap_or_default();
            let checked_at = now();
            if !report["remote"].is_null() {
                last_contact = Some(checked_at.clone());
            }
            if !report["download"].is_null() {
                speed = Some(json!({
                    "tested_at": checked_at,
                    "latency": report["latency"],
                    "upload": report["upload"],
                    "download": report["download"],
                }));
            }
            state.link.results.push(CheckResult {
                peer_id: check.peer_id,
                checked_at,
                report,
                speed,
                last_contact,
            });
            self.store("links.json", &state.link.results);
        }
        self.touch(&mut state);
    }

    fn link_requested(&self, request: u64, peer_id: &str, seconds: u64, max_bytes: u64) {
        let mut state = self.state();
        let confirmed = state.is_confirmed(peer_id);
        let choice = state.profiles.get(peer_id).map(|profile| profile.link_tests);
        let decision = match choice.unwrap_or_default() {
            LinkTests::Never => Some(Decision::decline()),
            _ if !confirmed => Some(Decision::decline()),
            _ if state.is_transferring() || state.link.is_active() => {
                Some(Decision { busy: true, ..Decision::default() })
            }
            LinkTests::Always => Some(Decision::accept()),
            LinkTests::Ask => None,
        };
        if let Some(decision) = decision {
            drop(state);
            approval::decide(request, decision);
            return;
        }
        let id = request.to_string();
        let notice = Notice {
            key: notice_key(&id),
            kind: NoticeKind::Request,
            title: "Connection test".to_owned(),
            text: format!(
                "{} wants to test the connection for up to {} seconds.",
                state.peer_name(peer_id),
                2 * seconds
            ),
            open: notice_key(&id),
            actions: vec![Action::new(format!("decline_link:{id}"), "Decline")],
        };
        state.link.requests.push(LinkRequest {
            id,
            peer_id: peer_id.to_owned(),
            seconds,
            max_bytes,
            expires_at: timestamp(OffsetDateTime::now_utc() + ASK_TIME),
            request,
        });
        self.touch(&mut state);
        drop(state);
        self.notify_hidden(&notice);
    }

    /// Returns whether the closed request was one for a speed test.
    pub(super) fn link_request_closed(&self, request: u64) -> bool {
        let mut state = self.state();
        let Some(position) =
            state.link.requests.iter().position(|other| other.request == request)
        else {
            return false;
        };
        let request = state.link.requests.remove(position);
        self.touch(&mut state);
        drop(state);
        self.platform.withdraw(&notice_key(&request.id));
        true
    }

    /// End what a device that is not trusted any more still does or waits for.
    pub(super) fn stop_link(&self, fingerprint: &str) {
        let (requests, sessions) = {
            let state = self.state();
            let requests = state.link.requests.iter();
            let serving = state.link.serving.iter();
            (
                requests
                    .filter(|request| request.peer_id == fingerprint)
                    .map(|request| request.request)
                    .collect::<Vec<_>>(),
                serving
                    .filter(|serving| serving.peer_id == fingerprint)
                    .map(|serving| serving.session)
                    .collect::<Vec<_>>(),
            )
        };
        for request in requests {
            approval::decide(request, Decision::decline());
        }
        for id in sessions {
            session::cancel(id);
        }
    }

    /// Results do not outlive the trust in a device.
    pub(super) fn forget_link(&self, state: &mut State, fingerprint: &str) {
        state.link.results.retain(|result| result.peer_id != fingerprint);
        self.store("links.json", &state.link.results);
    }
}

pub(super) fn read_results(data: &std::path::Path, paired: &dyn Fn(&str) -> bool) -> Vec<CheckResult> {
    let mut results: Vec<CheckResult> =
        storage::read_json(&data.join("links.json")).unwrap_or_default();
    results.retain(|result| paired(&result.peer_id));
    // A damaged list could name a device twice.
    let mut latest: HashMap<String, CheckResult> = HashMap::new();
    for result in results {
        latest.insert(result.peer_id.clone(), result);
    }
    latest.into_values().collect()
}
