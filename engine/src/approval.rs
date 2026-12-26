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

use crate::categories;
use crate::configuration::{self, Configuration};
use crate::diagnostics::{Step, within};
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

/// What the user or a rule of the user has decided.
#[derive(Default, Deserialize)]
pub struct Decision {
    pub accept: bool,
    /// The earlier version that an update is based on.
    #[serde(default)]
    pub base: Option<PathBuf>,
    /// The numbers of the chosen files, if not all of them.
    #[serde(default)]
    pub files: Option<Vec<u32>>,
    /// Why this device does not accept now, for a check that a person did not refuse.
    #[serde(default)]
    pub busy: bool,
}

impl Decision {
    pub fn accept() -> Self {
        Self { accept: true, ..Self::default() }
    }

    pub fn decline() -> Self {
        Self::default()
    }
}

enum Answer {
    Decision(Decision),
    Relocate(Place),
}

/// Where one transfer is saved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub directory: PathBuf,
    /// Whether every file goes to a subfolder for its type.
    pub by_type: bool,
}

impl Place {
    /// The directory for a file that is not part of a folder.
    pub fn of_file(&self, name: &str) -> PathBuf {
        if self.by_type {
            self.directory.join(categories::of_file(name))
        } else {
            self.directory.clone()
        }
    }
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
    #[serde(flatten)]
    decision: Decision,
}

/// What the user has chosen for an accepted transfer.
pub struct Approval {
    pub place: Place,
    pub base: Option<PathBuf>,
    /// The numbers of the chosen files in ascending order, if not all of them.
    pub files: Option<Vec<u32>>,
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
    Relocate {
        request_id: u64,
        receive_directory: PathBuf,
        #[serde(default)]
        by_type: bool,
    },
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Command {
    Control(ControlCommand),
    Approval(ApprovalCommand),
}

/// Accept or refuse a request.
pub fn decide(request_id: u64, decision: Decision) {
    answer(request_id, Answer::Decision(decision));
}

/// Save one transfer in another place. The request is then announced again.
pub fn relocate(request_id: u64, place: Place) {
    answer(request_id, Answer::Relocate(place));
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
                        by_type,
                    })) => {
                        relocate(request_id, Place { directory: receive_directory, by_type });
                    }
                    Ok(Command::Approval(command)) => {
                        decide(command.request_id, command.decision);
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
    Files {
        manifest: &'a Manifest,
        /// Whether the user can accept some of them.
        selectable: bool,
    },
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
    fn announce(&self, request_id: u64, session_id: u64, place: &Place) {
        let directory = &place.directory;
        let mut files = None;
        let mut choice = false;
        let mut names = Vec::new();
        let mut folder_name = None;
        match &self.contents {
            Contents::File => names.push(self.filename),
            Contents::Files { manifest, selectable } => {
                choice = *selectable;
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
        let subfolders: Vec<_> = if place.by_type {
            names.iter().map(|name| categories::of_file(name)).collect()
        } else {
            Vec::new()
        };
        names.retain(|name| place.of_file(name).join(name).symlink_metadata().is_ok());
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
            selectable: choice,
            taken_names: &names,
            subfolders: &subfolders,
        });
    }

    /// Check the numbers of the chosen files.
    fn selection(&self, files: Option<Vec<u32>>) -> io::Result<Option<Vec<u32>>> {
        let Some(files) = files else {
            return Ok(None);
        };
        let count = match &self.contents {
            Contents::Files { manifest, selectable: true } => manifest.files().count(),
            _ => 0,
        };
        let ascending = files.windows(2).all(|pair| pair[0] < pair[1]);
        if files.is_empty() || !ascending || files.last().is_some_and(|last| *last as usize >= count) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "The selected files do not belong to this transfer",
            ));
        }
        Ok((files.len() < count).then_some(files))
    }
}

/// Wait until the user accepts the offer. The place in the answer is the offered
/// directory unless they changed it.
pub fn request(
    session: &Session,
    stream: &mut ServerTls,
    offer: &Offer<'_>,
) -> io::Result<Approval> {
    let mut place = Place {
        directory: offer.receive_directory.to_owned(),
        by_type: false,
    };
    let decision = within(Step::Wait, || {
        ask(session, stream, DECISION_TIME, |request_id, relocated| {
            // The saved part of a resumed transfer stays where it is.
            match relocated {
                Some(_) if offer.resuming => return false,
                Some(chosen) => place = chosen,
                None => {}
            }
            offer.announce(request_id, session.id, &place);
            true
        })
    })?;
    match decision {
        Some(decision) if decision.accept => Ok(Approval {
            place,
            base: decision.base,
            files: offer.selection(decision.files)?,
        }),
        _ => Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Incoming transfer not approved",
        )),
    }
}

/// Announce a question and wait for its answer. The announcement gets the number of the
/// question, and again another place whenever the user chooses one. It returns whether
/// that is possible, which restarts the time. Returns nothing if the time is over. A
/// session whose question was not accepted is finished.
pub fn ask(
    session: &Session,
    stream: &mut ServerTls,
    time: Duration,
    mut announce: impl FnMut(u64, Option<Place>) -> bool,
) -> io::Result<Option<Decision>> {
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

    announce(request_id, None);

    let read_timeout = stream.sock.replace_read_timeout(DECISION_POLL);
    let mut deadline = Instant::now() + time;
    let decision = (|| -> io::Result<Option<Decision>> {
        while Instant::now() < deadline {
            session.check()?;
            match receiver.try_recv() {
                Ok(Answer::Decision(decision)) => return Ok(Some(decision)),
                Ok(Answer::Relocate(chosen)) => {
                    if announce(request_id, Some(chosen)) {
                        deadline = Instant::now() + time;
                    }
                }
                Err(_) => {}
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
    let accepted = matches!(&decision, Ok(Some(decision)) if decision.accept);
    let cancelled = !accepted && session.finish();
    let status = match &decision {
        _ if cancelled => "cancelled",
        _ if accepted => "accepted",
        Ok(Some(_)) => "rejected",
        Ok(None) => "expired",
        Err(_) => "interrupted",
    };

    emit(Event::RequestClosed {
        request_id,
        decision: status,
    });

    decision
}
