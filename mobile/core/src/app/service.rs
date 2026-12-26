//! Keeps the network services in the state that the settings and the system allow.
use std::io;
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use onyx_engine::approval::StopRequest;
use onyx_engine::discovery::{self, Presence};
use onyx_engine::server;

use super::{Inner, PRESENCE, ReceiverState};
use crate::platform::Activity;
use crate::transfer::{Direction, Status};

const TICK: Duration = Duration::from_millis(500);
/// How long other devices can still reach this one after the user has left the application.
/// The system stops the process at some later time without a warning.
const GRACE: Duration = Duration::from_secs(10);
const RETRY: Duration = Duration::from_secs(5);
/// The UDP responder of a stopped receiver needs a moment to release its port.
const RELEASE: Duration = Duration::from_millis(700);
const NETWORK_INTERVAL: Duration = Duration::from_secs(3);
const ACTIVITY_INTERVAL: Duration = Duration::from_secs(1);

/// A service on a thread of its own that ends when it is asked to.
struct Service {
    running: Arc<AtomicBool>,
    thread: JoinHandle<io::Result<()>>,
}

impl Service {
    fn start(
        name: &str,
        run: impl FnOnce(&dyn Fn() -> bool) -> io::Result<()> + Send + 'static,
    ) -> io::Result<Self> {
        let running = Arc::new(AtomicBool::new(true));
        let allowed = Arc::clone(&running);
        let thread = thread::Builder::new()
            .name(name.to_owned())
            .spawn(move || run(&|| allowed.load(Ordering::Relaxed)))?;
        Ok(Self { running, thread })
    }

    fn stop(&self) {
        self.running.store(false, Ordering::Relaxed);
    }
}

struct Receiver {
    stop: Sender<StopRequest>,
    stopping: bool,
    thread: JoinHandle<io::Result<()>>,
}

fn outcome(thread: JoinHandle<io::Result<()>>) -> io::Result<()> {
    thread
        .join()
        .unwrap_or_else(|_| Err(io::Error::other("The service has ended unexpectedly.")))
}

#[derive(Default)]
struct Services {
    receiver: Option<Receiver>,
    receiver_after: Option<Instant>,
    pairing: Option<Service>,
    pairing_after: Option<Instant>,
    advertiser: Option<(Presence, String, Service)>,
    advertiser_after: Option<Instant>,
}

fn is_due(time: Option<Instant>) -> bool {
    time.is_none_or(|time| Instant::now() >= time)
}

pub(super) fn supervise(inner: Arc<Inner>) {
    let mut services = Services::default();
    let mut activity = None;
    let mut reported = Instant::now();
    let mut network_checked = Instant::now();
    loop {
        // The system does not report every network, for example a hotspot of the phone.
        if network_checked.elapsed() >= NETWORK_INTERVAL {
            inner.check_network();
            network_checked = Instant::now();
        }
        // The pairing is asked before the state is locked.
        let pairing_active = inner.pairing().is_active();
        let (available, settings) = {
            let mut state = inner.state();
            let before = state.observations.len();
            state.observations.retain(|_, seen| seen.at.elapsed() < PRESENCE);
            if state.observations.len() != before {
                inner.touch(&mut state);
            }
            let visible = state.foreground
                || pairing_active
                || state.is_busy()
                || state.hidden_since.elapsed() < GRACE;
            (visible && !state.own_addresses.is_empty(), state.settings.clone())
        };
        inner.keep_receiver(&mut services, available && settings.incoming_transfers);
        inner.keep_pairing(&mut services, available && settings.incoming_pairing);
        inner.keep_advertiser(&mut services, available && settings.automatic_discovery);

        let current = inner.activity(pairing_active);
        let finished = current.is_none() || activity.is_none();
        if current != activity && (finished || reported.elapsed() >= ACTIVITY_INTERVAL) {
            inner.platform.set_activity(current.as_ref());
            activity = current;
            reported = Instant::now();
        }

        let state = inner.state();
        // Without anything to do, only a change can make a difference.
        let idle = !available && !state.foreground && services.is_stopped();
        let revision = state.revision;
        let _ = inner
            .changed
            .wait_timeout_while(state, if idle { Duration::from_secs(3600) } else { TICK }, |state| {
                state.revision == revision
            })
            .unwrap_or_else(PoisonError::into_inner);
    }
}

impl Services {
    fn is_stopped(&self) -> bool {
        self.receiver.is_none() && self.pairing.is_none() && self.advertiser.is_none()
    }
}

impl Inner {
    fn keep_receiver(self: &Arc<Self>, services: &mut Services, wanted: bool) {
        if let Some(receiver) = services.receiver.take_if(|receiver| receiver.thread.is_finished()) {
            let result = outcome(receiver.thread);
            services.receiver_after =
                Some(Instant::now() + if result.is_err() { RETRY } else { RELEASE });
            self.set_receiver(result.err());
        }
        match &mut services.receiver {
            Some(receiver) if !wanted && !receiver.stopping => {
                receiver.stopping = true;
                // Running transfers can still finish.
                let _ = receiver.stop.send(StopRequest {
                    request_id: String::new(),
                    drain: true,
                });
            }
            None if wanted && is_due(services.receiver_after) => {
                let (stop, requests) = mpsc::channel();
                let ports = self.config.local;
                let started = thread::Builder::new()
                    .name("onyx-receiver".to_owned())
                    .spawn(move || server::start_server(ports.transfer, ports.responder, requests));
                match started {
                    Ok(thread) => {
                        services.receiver = Some(Receiver {
                            stop,
                            stopping: false,
                            thread,
                        });
                    }
                    Err(error) => self.set_receiver(Some(error)),
                }
            }
            None if !wanted => {
                // An old error says nothing about a receiver that is turned off.
                self.set_receiver(None);
            }
            _ => {}
        }
    }

    fn set_receiver(&self, error: Option<io::Error>) {
        let mut state = self.state();
        let receiver = ReceiverState {
            running: false,
            error: error.map(|error| error.to_string()),
        };
        if state.receiver != receiver {
            state.receiver = receiver;
            self.touch(&mut state);
        }
    }

    fn keep_pairing(self: &Arc<Self>, services: &mut Services, wanted: bool) {
        if let Some(service) = services.pairing.take_if(|service| service.thread.is_finished()) {
            if let Err(error) = outcome(service.thread) {
                eprintln!("Pairing requests are not available: {error}");
            }
            services.pairing_after = Some(Instant::now() + RETRY);
        }
        match &services.pairing {
            Some(service) if !wanted => {
                service.stop();
                services.pairing_after = None;
            }
            None if wanted && is_due(services.pairing_after) => {
                let pairing = Arc::clone(self.pairing());
                let port = self.config.local.pairing;
                services.pairing = Service::start("onyx-pairing-listener", move |running| {
                    let listener = TcpListener::bind(("0.0.0.0", port))?;
                    pairing.listen(&listener, running);
                    Ok(())
                })
                .ok();
            }
            _ => {}
        }
    }

    fn keep_advertiser(self: &Arc<Self>, services: &mut Services, wanted: bool) {
        let ended = services
            .advertiser
            .take_if(|(_, _, service)| service.thread.is_finished());
        if let Some((_, _, service)) = ended
            && let Err(error) = outcome(service.thread)
        {
            eprintln!("Automatic discovery is not available: {error}");
            services.advertiser_after = Some(Instant::now() + RETRY);
        }
        let (receiver, name) = {
            let state = self.state();
            (state.receiver.running, state.settings.device_name.clone())
        };
        let presence = Presence {
            tcp_port: self.config.local.transfer,
            receiver_available: receiver
                && services.receiver.as_ref().is_some_and(|receiver| !receiver.stopping),
            pairing_available: services.pairing.is_some(),
        };
        match &services.advertiser {
            Some((announced, announced_name, service))
                if !wanted || *announced != presence || *announced_name != name =>
            {
                service.stop();
            }
            None if wanted && is_due(services.advertiser_after) => {
                let service = Service::start("onyx-advertiser", move |running| {
                    discovery::advertise(&presence, running)
                });
                services.advertiser =
                    service.ok().map(|service| (presence, name, service));
            }
            _ => {}
        }
    }

    /// What the system shows while the application has to keep running.
    fn activity(&self, pairing: bool) -> Option<Activity> {
        let state = self.state();
        let running: Vec<_> =
            state.transfers.iter().filter(|transfer| transfer.status.is_running()).collect();
        if let Some(request) = state.requests.first() {
            return Some(Activity {
                title: "Waiting for your answer".to_owned(),
                text: format!("{} wants to send files.", request.peer_name),
                percent: None,
            });
        }
        match running[..] {
            [] if pairing => Some(Activity {
                title: "Pairing devices".to_owned(),
                text: "Open ONYX Transfer to continue.".to_owned(),
                percent: None,
            }),
            [] => None,
            [transfer] => Some(Activity {
                title: match transfer.direction {
                    Direction::Send => format!("Sending to {}", transfer.peer_name),
                    Direction::Receive => format!("Receiving from {}", transfer.peer_name),
                },
                text: transfer.title(),
                percent: (transfer.status == Status::Active).then(|| transfer.percent()),
            }),
            _ => {
                let total: u64 = running.iter().map(|transfer| transfer.total_bytes()).sum();
                let done: u64 = running.iter().map(|transfer| transfer.transferred_bytes()).sum();
                Some(Activity {
                    title: format!("{} transfers", running.len()),
                    text: "ONYX Transfer is working.".to_owned(),
                    percent: Some((done as f64 / total.max(1) as f64 * 100.0).min(100.0) as u8),
                })
            }
        }
    }
}
