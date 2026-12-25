use std::collections::HashMap;
use std::io::{self, BufRead, Read};
use std::path::Path;
use std::sync::{
    Mutex,
    OnceLock,
    mpsc::{self, Sender, SyncSender},
    atomic::{AtomicU64, Ordering},
};
use std::thread;
use std::time::{Duration, Instant};

use serde::Deserialize;

use crate::configuration::{self, Configuration};
use crate::events::{Event, FolderOffer, emit};
use crate::session::{self, Session};
use crate::tls::ServerTls;

static NEXT_REQUEST_ID: AtomicU64 = AtomicU64::new(1);
/// Every file waits this long for its decision to be noticed.
const DECISION_POLL: Duration = Duration::from_millis(10);

type PendingRequests = HashMap<u64, SyncSender<bool>>;

static PENDING: OnceLock<Mutex<PendingRequests>> =
    OnceLock::new();

fn pending() -> &'static Mutex<PendingRequests> {
    PENDING.get_or_init(|| Mutex::new(HashMap::new()))
}

#[derive(Deserialize)]
struct ApprovalCommand {
    request_id: u64,
    accept: bool,
}

#[derive(Deserialize)]
pub struct StopRequest {
    pub request_id: String,
    // Refuse new connections at once and let the active ones finish.
    #[serde(default)]
    pub drain: bool,
}

#[derive(Deserialize)]
#[serde(tag = "command", rename_all = "snake_case")]
enum ControlCommand {
    Stop(StopRequest),
    CancelSession { session_id: u64 },
    Configure(Configuration),
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Command {
    Control(ControlCommand),
    Approval(ApprovalCommand),
}

pub fn start_reader(stop_sender: Sender<StopRequest>, managed: bool) -> io::Result<()> {
    thread::Builder::new()
        .name(String::from("control-reader"))
        .spawn(move || {
            let stdin = io::stdin();

            for line in stdin.lock().lines().map_while(Result::ok) {
                match serde_json::from_str::<Command>(&line) {
                    Ok(Command::Control(ControlCommand::Stop(request))) => {
                        let _ = stop_sender.send(request);
                    }
                    Ok(Command::Control(ControlCommand::CancelSession { session_id })) => {
                        session::cancel(session_id);
                    }
                    Ok(Command::Control(ControlCommand::Configure(settings))) => {
                        configuration::replace(settings);
                    }
                    Ok(Command::Approval(command)) => {
                        let Ok(requests) = pending().lock() else {
                            continue;
                        };
                        if let Some(sender) = requests.get(&command.request_id) {
                            let _ = sender.try_send(command.accept);
                        }
                    }
                    Err(_) => {}
                }
            }

            // The backend owns the only writing end of stdin for managed engines.
            if managed {
                std::process::exit(0);
            }
        })
        .map(drop)
}

/// What the user decides about.
pub struct Offer<'a> {
    pub peer_id: &'a str,
    pub filename: &'a str,
    pub total_bytes: u64,
    pub receive_directory: &'a Path,
    pub resuming: bool,
    pub folder: Option<FolderOffer<'a>>,
}

pub fn request(session: &Session, stream: &mut ServerTls, offer: &Offer<'_>) -> io::Result<()> {
    session.check()?;
    let request_id = NEXT_REQUEST_ID.fetch_add(
        1,
        Ordering::Relaxed,
    );

    let (sender, receiver) = mpsc::sync_channel(1);

    pending()
        .lock()
        .map_err(|_| io::Error::other("Approval state unavailable"))?
        .insert(request_id, sender);

    emit(Event::IncomingRequest {
        request_id,
        session_id: session.id,
        peer_id: offer.peer_id,
        filename: offer.filename,
        total_bytes: offer.total_bytes,
        receive_directory: offer.receive_directory,
        resuming: offer.resuming,
        folder: offer.folder,
    });

    let read_timeout = stream.sock.replace_read_timeout(DECISION_POLL);
    let deadline = Instant::now() + Duration::from_secs(60);
    let decision = (|| -> io::Result<Option<bool>> {
        while Instant::now() < deadline {
            session.check()?;
            if let Ok(accepted) = receiver.try_recv() {
                return Ok(Some(accepted));
            }
            // The sender waits for Ready and cannot send file data yet. A TLS
            // read detects EOF, close_notify and reset without consuming valid
            // transfer data or changing the wire protocol.
            match stream.read(&mut [0_u8; 1]) {
                Ok(0) => return Err(io::Error::from(io::ErrorKind::UnexpectedEof)),
                Ok(_) => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "Data received before transfer approval",
                    ));
                }
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::TimedOut | io::ErrorKind::Interrupted
                    ) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(None)
    })();

    if let Ok(mut requests) = pending().lock() {
        requests.remove(&request_id);
    }

    stream.sock.replace_read_timeout(read_timeout);
    let decision = decision.and_then(|choice| {
        session.check()?;
        Ok(choice)
    });
    let cancelled = !matches!(decision, Ok(Some(true))) && session.finish();
    let status = match &decision {
        _ if cancelled => "cancelled",
        Ok(Some(true)) => "accepted",
        Ok(Some(false)) => "rejected",
        Ok(None) => "expired",
        Err(_) => "interrupted",
    };

    emit(Event::RequestClosed {
        request_id,
        decision: status,
    });

    if decision? != Some(true) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Incoming transfer not approved",
        ));
    }

    Ok(())
}
