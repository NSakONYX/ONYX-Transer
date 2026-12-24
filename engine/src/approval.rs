use std::collections::HashMap;
use std::io::{self, BufRead};
use std::sync::{
    Mutex,
    OnceLock,
    mpsc::{self, Sender, SyncSender},
    atomic::{AtomicU64, Ordering},
};
use std::thread;
use std::time::Duration;

use serde::Deserialize;

use crate::events::{Event, emit};

static NEXT_REQUEST_ID: AtomicU64 = AtomicU64::new(1);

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
#[serde(tag = "command", rename_all = "snake_case")]
enum ServerCommand {
    Stop { request_id: String },
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Command {
    Server(ServerCommand),
    Approval(ApprovalCommand),
}

pub fn start_reader(stop_sender: Sender<String>, managed: bool) -> io::Result<()> {
    thread::Builder::new()
        .name(String::from("control-reader"))
        .spawn(move || {
            let stdin = io::stdin();

            for line in stdin.lock().lines().map_while(Result::ok) {
                match serde_json::from_str::<Command>(&line) {
                    Ok(Command::Server(ServerCommand::Stop { request_id })) => {
                        let _ = stop_sender.send(request_id);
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

pub fn request(
    peer_id: &str,
    filename: &str,
    filesize: u64,
) -> io::Result<()> {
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
        peer_id,
        filename,
        total_bytes: filesize,
    });

    let decision = receiver.recv_timeout(
        Duration::from_secs(60),
    );

    if let Ok(mut requests) = pending().lock() {
        requests.remove(&request_id);
    }

    let status = match decision {
        Ok(true) => "accepted",
        Ok(false) => "rejected",
        Err(_) => "expired",
    };

    emit(Event::RequestClosed {
        request_id,
        decision: status,
    });

    if !matches!(decision, Ok(true)) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Incoming transfer not approved",
        ));
    }

    Ok(())
}