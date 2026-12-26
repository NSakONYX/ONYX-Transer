//! Messages about files that one user asks another one for (`onyx-requests/1`).
//!
//! A request holds an ID, a short text and the time for which it is valid. It neither
//! names nor describes files of the other device, and no answer says anything about them.
//! The other user chooses what to send, and an ordinary transfer follows, which has to be
//! accepted like every other one. One connection carries one message and one answer.
use std::collections::{HashMap, VecDeque};
use std::io::{self, Read, Write};
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::approval;
use crate::client;
use crate::events::{Direction, Event, emit};
use crate::file_limits::is_bidi_control;
use crate::session::Session;
use crate::tls::{self, Peer, ServerTls};

pub const MAX_TEXT: usize = 500;
pub const MAX_VALIDITY: u64 = 24 * 60 * 60;
const MAX_SIZE: usize = 4096;
/// Covers the whole session, including the answer of the app.
const DEADLINE: Duration = Duration::from_secs(20);
const APP_TIME: Duration = Duration::from_secs(5);
/// A device can send this many messages and new requests within the time.
const WINDOW: Duration = Duration::from_secs(10 * 60);
const MAX_MESSAGES: usize = 60;
const MAX_REQUESTS: usize = 6;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Message {
    Request {
        id: String,
        #[serde(default)]
        text: String,
        /// Seconds from now on, because the clocks of two devices can differ.
        valid_seconds: u64,
    },
    /// The user who asked does not need the files any more.
    Cancel { id: String },
    Decline { id: String },
    /// The files that the other user has chosen follow.
    Accept { id: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Answer {
    Delivered,
    /// The device does not take this message, for example because of its limits.
    Refused,
    TooMany,
    /// The app on the other device did not answer.
    Unavailable,
    /// The other device has an older version.
    Unsupported,
}

impl Message {
    pub fn id(&self) -> &str {
        match self {
            Self::Request { id, .. }
            | Self::Cancel { id }
            | Self::Decline { id }
            | Self::Accept { id } => id,
        }
    }

    pub fn check(&self) -> io::Result<()> {
        let invalid = |reason: &str| Err(io::Error::new(io::ErrorKind::InvalidData, reason));
        let id = self.id();
        if id.len() != 32 || !id.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f')) {
            return invalid("Invalid request ID");
        }
        if let Self::Request { text, valid_seconds, .. } = self {
            if text.chars().count() > MAX_TEXT {
                return invalid("The message is too long");
            }
            // The text appears beside the name of the device and must not imitate the app.
            if text
                .chars()
                .any(|character| is_bidi_control(character) || (character.is_control() && character != '\n'))
            {
                return invalid("The message contains an invisible control character");
            }
            if !(1..=MAX_VALIDITY).contains(valid_seconds) {
                return invalid("Invalid validity of a request");
            }
        }
        Ok(())
    }
}

/// Counts what every device has sent. Only paired devices get this far, so the number of
/// entries is small.
#[derive(Default)]
struct Limits(HashMap<String, VecDeque<(Instant, bool)>>);

impl Limits {
    fn allow(&mut self, peer: &str, request: bool, now: Instant) -> bool {
        self.0.retain(|_, times| {
            while times.front().is_some_and(|(time, _)| now.duration_since(*time) >= WINDOW) {
                times.pop_front();
            }
            !times.is_empty()
        });
        let times = self.0.entry(peer.to_owned()).or_default();
        let requests = times.iter().filter(|(_, request)| *request).count();
        if times.len() >= MAX_MESSAGES || (request && requests >= MAX_REQUESTS) {
            return false;
        }
        times.push_back((now, request));
        true
    }
}

static LIMITS: LazyLock<Mutex<Limits>> = LazyLock::new(Mutex::default);

fn write_json(stream: &mut impl Write, value: &impl Serialize) -> io::Result<()> {
    let data = serde_json::to_vec(value)?;
    if data.len() > MAX_SIZE {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "The message is too long"));
    }
    stream.write_all(&(data.len() as u16).to_be_bytes())?;
    stream.write_all(&data)?;
    stream.flush()
}

fn read_json<T: serde::de::DeserializeOwned>(stream: &mut impl Read) -> io::Result<T> {
    let mut length = [0; 2];
    stream.read_exact(&mut length)?;
    let length = usize::from(u16::from_be_bytes(length));
    if length > MAX_SIZE {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "The message is too long"));
    }
    let mut data = vec![0; length];
    stream.read_exact(&mut data)?;
    serde_json::from_slice(&data).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

/// Deliver one message and return what the other device made of it.
pub fn send(address: &str, peer: &Peer, message: &Message) -> io::Result<Answer> {
    message.check()?;
    let mut socket = client::open(address)?;
    socket.set_deadline(Some(Instant::now() + DEADLINE));
    let mut stream =
        tls::connect(socket, &[tls::REQUEST_ALPN], peer).map_err(tls::explain)?;
    if stream.conn.alpn_protocol() != Some(tls::REQUEST_ALPN) {
        return Ok(Answer::Unsupported);
    }
    write_json(&mut stream, message)?;
    read_json(&mut stream)
}

/// Take one message of an authenticated device. The app stores it and decides whether its
/// own limits allow it.
pub fn receive(mut stream: ServerTls, peer_id: &str) -> io::Result<()> {
    stream.sock.set_deadline(Some(Instant::now() + DEADLINE));
    let session = Session::register(&mut stream.sock, Direction::Receive)?;
    let message: Message = read_json(&mut stream)?;
    message.check()?;
    let allowed = LIMITS.lock().unwrap_or_else(PoisonError::into_inner).allow(
        peer_id,
        matches!(message, Message::Request { .. }),
        Instant::now(),
    );
    let answer = if allowed {
        let decision = approval::ask(&session, &mut stream, APP_TIME, |request_id, _| {
            emit(Event::FileRequest {
                request_id,
                peer_id,
                message: &message,
            });
            false
        })?;
        match decision {
            Some(decision) if decision.accept => Answer::Delivered,
            Some(decision) if decision.busy => Answer::TooMany,
            Some(_) => Answer::Refused,
            None => Answer::Unavailable,
        }
    } else {
        Answer::TooMany
    };
    write_json(&mut stream, &answer)
}

/// The program for the desktop.
pub fn main(address: &str, peer: &Peer, message: &str) -> io::Result<()> {
    let message: Message = serde_json::from_str(message)?;
    let status = send(address, peer, &message)?;
    emit(Event::FileRequestAnswer {
        id: message.id(),
        status,
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "0123456789abcdef0123456789abcdef";

    fn request(id: &str, text: &str, valid_seconds: u64) -> Message {
        Message::Request {
            id: id.to_owned(),
            text: text.to_owned(),
            valid_seconds,
        }
    }

    #[test]
    fn only_complete_and_harmless_messages_are_valid() {
        assert!(request(ID, "Zdjęcia z wakacji?\nDziękuję", 3600).check().is_ok());
        assert!(request(ID, "", MAX_VALIDITY).check().is_ok());
        for message in [
            request("", "", 60),
            request(&ID.to_uppercase(), "", 60),
            request("../../../../../../../../etc/passw", "", 60),
            request(ID, &"a".repeat(MAX_TEXT + 1), 60),
            request(ID, "a\u{202e}b", 60),
            request(ID, "a\u{0}b", 60),
            request(ID, "", 0),
            request(ID, "", MAX_VALIDITY + 1),
        ] {
            assert!(message.check().is_err(), "{message:?}");
        }
        // A path of the other device has no place in a message.
        let path = format!(r#"{{"kind":"request","id":"{ID}","valid_seconds":9,"path":"/etc"}}"#);
        assert!(serde_json::from_str::<Message>(&path).is_err());
    }

    #[test]
    fn messages_keep_their_form_and_size() {
        let mut data = Vec::new();
        let message = request(ID, "Photos", 3600);
        write_json(&mut data, &message).unwrap();
        assert_eq!(read_json::<Message>(&mut &data[..]).unwrap(), message);
        assert!(read_json::<Message>(&mut &data[..data.len() - 1]).is_err());
        let claim = [0xff_u8; 2];
        assert!(read_json::<Message>(&mut &claim[..]).is_err());
        // The longest text fits, also if every character needs four bytes.
        let long = request(ID, &"😀".repeat(MAX_TEXT), 1);
        assert!(long.check().is_ok() && write_json(&mut Vec::new(), &long).is_ok());
    }

    #[test]
    fn every_device_has_its_own_limits() {
        let mut limits = Limits::default();
        let start = Instant::now();
        for _ in 0..MAX_REQUESTS {
            assert!(limits.allow("a", true, start));
        }
        assert!(!limits.allow("a", true, start));
        assert!(limits.allow("b", true, start));
        for _ in MAX_REQUESTS..MAX_MESSAGES {
            assert!(limits.allow("a", false, start));
        }
        assert!(!limits.allow("a", false, start));
        assert!(limits.allow("a", true, start + WINDOW));
        assert_eq!(limits.0.len(), 1);
    }
}
