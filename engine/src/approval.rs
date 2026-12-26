use std::collections::HashMap;
use std::io::{self, BufRead, Read};
use std::path::{Path, PathBuf};
use std::sync::{
    Mutex,
    OnceLock,
    mpsc::{self, Sender},
    atomic::{AtomicU64, Ordering},
};
use std::thread;
use std::time::{Duration, Instant};

use serde::Deserialize;

use crate::configuration::{self, Configuration};
use crate::events::{Event, FolderOffer, OfferedFile, emit, plain_path};
use crate::folder::Manifest;
use crate::folder_staging::available_name;
use crate::session::{self, Session};
use crate::tls::ServerTls;

static NEXT_REQUEST_ID: AtomicU64 = AtomicU64::new(1);
/// Every file waits this long for its decision to be noticed.
const DECISION_POLL: Duration = Duration::from_millis(10);
/// Choosing another directory starts this time again.
const DECISION_TIME: Duration = Duration::from_secs(60);

enum Answer {
    /// Whether to accept, and the earlier version that an update is based on.
    Decision(bool, Option<PathBuf>),
    /// Save this one transfer in another directory.
    Relocate(PathBuf),
}

type PendingRequests = HashMap<u64, Sender<Answer>>;

static PENDING: OnceLock<Mutex<PendingRequests>> =
    OnceLock::new();

fn pending() -> &'static Mutex<PendingRequests> {
    PENDING.get_or_init(|| Mutex::new(HashMap::new()))
}

#[derive(Deserialize)]
struct ApprovalCommand {
    request_id: u64,
    accept: bool,
    #[serde(default)]
    base: Option<PathBuf>,
}

/// What the user has chosen for an accepted transfer.
pub struct Approval {
    pub directory: PathBuf,
    pub base: Option<PathBuf>,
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
    PauseSession { session_id: u64 },
    Configure(Configuration),
    Relocate { request_id: u64, receive_directory: PathBuf },
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Command {
    Control(ControlCommand),
    Approval(ApprovalCommand),
}

/// Accept or refuse a request. An update can be based on an earlier version.
pub fn decide(request_id: u64, accept: bool, base: Option<PathBuf>) {
    answer(request_id, Answer::Decision(accept, base));
}

/// Save one transfer in another directory. The request is then announced again.
pub fn relocate(request_id: u64, receive_directory: PathBuf) {
    answer(request_id, Answer::Relocate(receive_directory));
}

fn answer(request_id: u64, answer: Answer) {
    if let Ok(requests) = pending().lock()
        && let Some(sender) = requests.get(&request_id)
    {
        let _ = sender.send(answer);
    }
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
                    Ok(Command::Control(ControlCommand::PauseSession { session_id })) => {
                        session::pause(session_id);
                    }
                    Ok(Command::Control(ControlCommand::Configure(settings))) => {
                        configuration::replace(settings);
                    }
                    Ok(Command::Control(ControlCommand::Relocate {
                        request_id,
                        receive_directory,
                    })) => {
                        relocate(request_id, receive_directory);
                    }
                    Ok(Command::Approval(command)) => {
                        decide(command.request_id, command.accept, command.base);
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
    pub contents: Contents<'a>,
}

/// A folder gets a free name if its own is taken. Files are never renamed.
pub enum Contents<'a> {
    File,
    Files(&'a Manifest),
    Folder {
        file_count: u32,
        /// The name that a resumed folder already has.
        saved_name: Option<&'a str>,
        update: bool,
    },
}

impl Offer<'_> {
    /// Tell the user what would be saved in the directory. A later message for the
    /// same request replaces the earlier one.
    fn announce(&self, request_id: u64, session_id: u64, directory: &Path) {
        let mut files = None;
        let mut names = Vec::new();
        let mut folder_name = None;
        match &self.contents {
            Contents::File => names.push(self.filename),
            Contents::Files(manifest) => {
                names.extend(manifest.files().map(|file| file.path));
                files = Some(
                    manifest
                        .files()
                        .map(|file| OfferedFile {
                            name: file.path,
                            bytes: file.size,
                        })
                        .collect::<Vec<_>>(),
                );
            }
            Contents::Folder { saved_name, .. } => {
                folder_name = Some(match saved_name {
                    Some(name) => (*name).to_owned(),
                    None => available_name(directory, self.filename)
                        .unwrap_or_else(|_| self.filename.to_owned()),
                });
            }
        }
        names.retain(|name| directory.join(name).symlink_metadata().is_ok());
        let folder = match (&self.contents, &folder_name) {
            (Contents::Folder { file_count, update, .. }, Some(saved_name)) => Some(FolderOffer {
                file_count: *file_count,
                saved_name,
                update: *update,
            }),
            _ => None,
        };
        emit(Event::IncomingRequest {
            request_id,
            session_id,
            peer_id: self.peer_id,
            filename: self.filename,
            total_bytes: self.total_bytes,
            receive_directory: &plain_path(directory)
                .unwrap_or_else(|| directory.to_string_lossy().into_owned()),
            resuming: self.resuming,
            folder,
            files: files.as_deref(),
            taken_names: &names,
        });
    }
}

/// Wait until the user accepts the offer. The directory in the answer is the offered
/// one unless they changed it.
pub fn request(
    session: &Session,
    stream: &mut ServerTls,
    offer: &Offer<'_>,
) -> io::Result<Approval> {
    session.check()?;
    let request_id = NEXT_REQUEST_ID.fetch_add(
        1,
        Ordering::Relaxed,
    );

    let (sender, receiver) = mpsc::channel();

    pending()
        .lock()
        .map_err(|_| io::Error::other("Approval state unavailable"))?
        .insert(request_id, sender);

    let mut directory = offer.receive_directory.to_owned();
    let mut base = None;
    offer.announce(request_id, session.id, &directory);

    let read_timeout = stream.sock.replace_read_timeout(DECISION_POLL);
    let mut deadline = Instant::now() + DECISION_TIME;
    let decision = (|| -> io::Result<Option<bool>> {
        while Instant::now() < deadline {
            session.check()?;
            match receiver.try_recv() {
                Ok(Answer::Decision(accepted, chosen)) => {
                    base = chosen;
                    return Ok(Some(accepted));
                }
                // The saved part of a resumed transfer stays where it is.
                Ok(Answer::Relocate(chosen)) if !offer.resuming => {
                    directory = chosen;
                    offer.announce(request_id, session.id, &directory);
                    deadline = Instant::now() + DECISION_TIME;
                }
                _ => {}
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

    Ok(Approval { directory, base })
}
