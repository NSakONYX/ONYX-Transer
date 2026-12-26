//! Frames of the pairing protocol: lines of JSON over TCP, authenticated once both devices
//! have derived a key from the code. `docs/pairing.md` describes them.
use std::io::{self, ErrorKind, Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

use onyx_engine::pairing::SessionKey;
use ring::hmac;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::canonical;
use crate::identity::{Identity, PublicIdentity, hex, is_device_name, validate_peer, verify};

pub const VERSION: u64 = 1;
const DOMAIN: &[u8] = b"ONYX-LAN-Pairing/1";
const MAX_FRAME: usize = 8192;
/// How long a read waits before it looks for a decision or the end of the session.
const POLL: Duration = Duration::from_millis(50);
/// What a device can send instead of the expected frame.
const FAILURES: [&str; 7] = [
    "busy",
    "rejected",
    "expired",
    "cancelled",
    "verification_failed",
    "storage_failed",
    "connection_failed",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Initiator,
    Receiver,
}

impl Role {
    pub fn name(self) -> &'static str {
        match self {
            Self::Initiator => "initiator",
            Self::Receiver => "receiver",
        }
    }

    fn other(self) -> Self {
        match self {
            Self::Initiator => Self::Receiver,
            Self::Receiver => Self::Initiator,
        }
    }
}

/// Why a pairing ended. The status is one of the names above or `incorrect_code`.
#[derive(Debug, PartialEq, Eq)]
pub struct Failure {
    pub status: String,
    /// The other device has reported it and does not have to be told.
    pub remote: bool,
}

impl Failure {
    pub fn new(status: &str) -> Self {
        Self {
            status: status.to_owned(),
            remote: false,
        }
    }

    pub fn verification() -> Self {
        Self::new("verification_failed")
    }
}

impl From<io::Error> for Failure {
    fn from(_: io::Error) -> Self {
        Self::new("connection_failed")
    }
}

pub type Frame = Map<String, Value>;

pub struct Channel {
    stream: TcpStream,
    received: Vec<u8>,
    role: Role,
    /// The key and the context of the successful attempt.
    key: Option<(SessionKey, [u8; 32])>,
}

impl Channel {
    pub fn new(stream: TcpStream, role: Role) -> io::Result<Self> {
        stream.set_nonblocking(false)?;
        stream.set_read_timeout(Some(POLL))?;
        stream.set_write_timeout(Some(Duration::from_secs(5)))?;
        let _ = stream.set_nodelay(true);
        Ok(Self {
            stream,
            received: Vec::new(),
            role,
            key: None,
        })
    }

    pub fn authenticate(&mut self, key: SessionKey, context: [u8; 32]) {
        self.key = Some((key, context));
    }

    fn tag(&self, role: Role, frame: &Frame) -> Option<hmac::Tag> {
        let (key, context) = self.key.as_ref()?;
        let mut message = hmac::Context::with_key(&hmac::Key::new(hmac::HMAC_SHA256, key));
        message.update(DOMAIN);
        message.update(b"\0control\0");
        message.update(context);
        message.update(&canonical::encode(&json!([role.name(), frame])));
        Some(message.sign())
    }

    /// The fields must be an object.
    pub fn send(&mut self, kind: &str, fields: Value) -> io::Result<()> {
        let mut frame = match fields {
            Value::Object(fields) => fields,
            _ => Map::new(),
        };
        frame.insert("type".to_owned(), kind.into());
        if let Some(tag) = self.tag(self.role, &frame) {
            frame.insert("mac".to_owned(), hex(tag.as_ref()).into());
        }
        let mut line = canonical::encode(&Value::Object(frame));
        line.push(b'\n');
        self.stream.write_all(&line)
    }

    /// Wait a moment for a frame. Returns nothing if none has arrived.
    pub fn poll(&mut self) -> Result<Option<Frame>, Failure> {
        if let Some(end) = self.received.iter().position(|byte| *byte == b'\n') {
            let line: Vec<u8> = self.received.drain(..=end).collect();
            return self.decode(&line).map(Some);
        }
        if self.received.len() >= MAX_FRAME {
            return Err(Failure::verification());
        }
        let mut buffer = [0; 1024];
        match self.stream.read(&mut buffer) {
            Ok(0) => Err(io::Error::from(ErrorKind::UnexpectedEof).into()),
            Ok(bytes) => {
                self.received.extend_from_slice(&buffer[..bytes]);
                Ok(None)
            }
            Err(error)
                if matches!(
                    error.kind(),
                    ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
                ) =>
            {
                Ok(None)
            }
            Err(error) => Err(error.into()),
        }
    }

    fn decode(&self, line: &[u8]) -> Result<Frame, Failure> {
        if line.len() > MAX_FRAME || !line.is_ascii() {
            return Err(Failure::verification());
        }
        let Ok(Value::Object(mut frame)) = serde_json::from_slice(line) else {
            return Err(Failure::verification());
        };
        if self.key.is_some() {
            let mac = frame.remove("mac");
            let mac = from_hex::<32>(mac.as_ref()).ok_or_else(Failure::verification)?;
            self.verify(&frame, &mac)?;
        }
        match frame.get("type").and_then(Value::as_str) {
            Some(kind) if FAILURES.contains(&kind) => Err(Failure {
                status: kind.to_owned(),
                remote: true,
            }),
            Some(_) => Ok(frame),
            None => Err(Failure::verification()),
        }
    }

    fn verify(&self, frame: &Frame, mac: &[u8]) -> Result<(), Failure> {
        let tag = self
            .tag(self.role.other(), frame)
            .ok_or_else(Failure::verification)?;
        // Hashing both values first makes the time of the comparison meaningless.
        if Sha256::digest(tag.as_ref()) != Sha256::digest(mac) {
            return Err(Failure::verification());
        }
        Ok(())
    }

    /// Wait for one of the expected frames. `check` ends the wait with an error.
    pub fn receive(
        &mut self,
        expected: &[&str],
        check: &dyn Fn() -> Result<(), Failure>,
    ) -> Result<Frame, Failure> {
        loop {
            check()?;
            if let Some(frame) = self.poll()? {
                if !expected.contains(&kind(&frame)) {
                    return Err(Failure::verification());
                }
                return Ok(frame);
            }
        }
    }
}

pub fn kind(frame: &Frame) -> &str {
    frame.get("type").and_then(Value::as_str).unwrap_or_default()
}

/// Read a lowercase hexadecimal text of a fixed length.
pub fn from_hex<const SIZE: usize>(value: Option<&Value>) -> Option<[u8; SIZE]> {
    let bytes = decode_hex(value?.as_str()?)?;
    bytes.try_into().ok()
}

fn decode_hex(text: &str) -> Option<Vec<u8>> {
    let digit = |byte: u8| match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        _ => None,
    };
    let (pairs, rest) = text.as_bytes().as_chunks::<2>();
    if !rest.is_empty() {
        return None;
    }
    pairs
        .iter()
        .map(|[high, low]| Some(digit(*high)? << 4 | digit(*low)?))
        .collect()
}

/// The first frame of both devices in the form that they sign.
pub fn hello(identity: &PublicIdentity, nonce: &str, target: &str) -> Value {
    json!({"version": VERSION, "identity": identity, "nonce": nonce, "target": target})
}

/// Check the first frame of another device. Returns its identity and the frame in its
/// fixed form.
pub fn read_hello(
    frame: &Frame,
    own: &Identity,
    expected_peer: Option<&str>,
) -> Result<(PublicIdentity, Value), Failure> {
    let nonce = hex(&from_hex::<16>(frame.get("nonce")).ok_or_else(Failure::verification)?);
    if frame.get("version").and_then(Value::as_u64) != Some(VERSION)
        || frame.get("target").and_then(Value::as_str) != Some(&own.fingerprint)
    {
        return Err(Failure::verification());
    }
    let identity = frame.get("identity").ok_or_else(Failure::verification)?;
    let field = |name: &str| {
        identity
            .get(name)
            .and_then(Value::as_str)
            .ok_or_else(Failure::verification)
    };
    let (name, fingerprint) = (field("name")?, field("fingerprint")?);
    if !is_device_name(name) || expected_peer.is_some_and(|expected| expected != fingerprint) {
        return Err(Failure::verification());
    }
    let peer = validate_peer(
        name,
        fingerprint,
        field("certificate_pem")?,
        field("ca_pem")?,
        &own.fingerprint,
    )
    .map_err(|_| Failure::verification())?;
    let hello = hello(&peer, &nonce, &own.fingerprint);
    Ok((peer, hello))
}

/// Binds all later steps to the first frames of both devices.
pub fn transcript(initiator: &Value, receiver: &Value) -> [u8; 32] {
    Sha256::new()
        .chain_update(DOMAIN)
        .chain_update(canonical::encode(&json!([initiator, receiver])))
        .finalize()
        .into()
}

pub fn attempt_context(binding: &[u8; 32], attempt: u8) -> [u8; 32] {
    Sha256::new()
        .chain_update(DOMAIN)
        .chain_update(b"\0pake\0")
        .chain_update(binding)
        .chain_update([attempt])
        .finalize()
        .into()
}

pub fn identity_binding(nonce: &str, identity: &Value) -> [u8; 32] {
    Sha256::new()
        .chain_update(DOMAIN)
        .chain_update(b"\0identify\0")
        .chain_update(canonical::encode(&json!([nonce, identity])))
        .finalize()
        .into()
}

fn proof_input(purpose: &str, binding: &[u8; 32]) -> Vec<u8> {
    let parts: [&[u8]; 5] = [
        DOMAIN,
        b"\0certificate proof\0",
        purpose.as_bytes(),
        b"\0",
        binding,
    ];
    parts.concat()
}

pub fn sign_proof(own: &Identity, purpose: &str, binding: &[u8; 32]) -> io::Result<String> {
    own.sign(&proof_input(purpose, binding))
        .map(|signature| hex(&signature))
}

pub fn check_proof(
    frame: &Frame,
    certificate_pem: &str,
    purpose: &str,
    binding: &[u8; 32],
) -> Result<(), Failure> {
    let signature = frame
        .get("signature")
        .and_then(Value::as_str)
        .filter(|text| (16..=144).contains(&text.len()))
        .and_then(decode_hex)
        .ok_or_else(Failure::verification)?;
    if !verify(certificate_pem, &proof_input(purpose, binding), &signature) {
        return Err(Failure::verification());
    }
    Ok(())
}

/// Ends a wait at a fixed time.
pub fn until(deadline: Instant, status: &'static str) -> impl Fn() -> Result<(), Failure> {
    move || {
        if Instant::now() >= deadline {
            return Err(Failure::new(status));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use zeroize::Zeroizing;

    fn channels() -> (Channel, Channel) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let initiator = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let receiver = listener.accept().unwrap().0;
        (
            Channel::new(initiator, Role::Initiator).unwrap(),
            Channel::new(receiver, Role::Receiver).unwrap(),
        )
    }

    fn soon() -> impl Fn() -> Result<(), Failure> {
        until(Instant::now() + Duration::from_secs(5), "expired")
    }

    #[test]
    fn frames_are_bounded_and_must_be_expected() {
        let (mut initiator, mut receiver) = channels();
        initiator.send("proof", json!({"signature": "00"})).unwrap();
        let frame = receiver.receive(&["proof", "hello"], &soon()).unwrap();
        assert_eq!(kind(&frame), "proof");

        initiator.send("rejected", json!({})).unwrap();
        let failure = receiver.receive(&["proof"], &soon()).unwrap_err();
        assert_eq!(failure, Failure { status: "rejected".into(), remote: true });

        for line in [
            &b"{\"type\":\"hello\"}\n"[..],
            b"[1]\n",
            "{\"type\":\"proof\",\"x\":\"ż\"}\n".as_bytes(),
            &[b' '; MAX_FRAME + 1],
        ] {
            let (mut initiator, mut receiver) = channels();
            initiator.stream.write_all(line).unwrap();
            let failure = receiver.receive(&["proof"], &soon()).unwrap_err();
            assert_eq!(failure, Failure::verification());
        }
    }

    #[test]
    fn authenticated_frames_need_the_key_the_role_and_the_context() {
        let key = |byte| Zeroizing::new(vec![byte; 64]);
        for (receiver_key, context, valid) in
            [(1, [1; 32], true), (2, [1; 32], false), (1, [2; 32], false)]
        {
            let (mut initiator, mut receiver) = channels();
            initiator.authenticate(key(1), [1; 32]);
            receiver.authenticate(key(receiver_key), context);
            initiator.send("confirmed", json!({})).unwrap();
            assert_eq!(receiver.receive(&["confirmed"], &soon()).is_ok(), valid);
        }
        // A frame cannot be sent back to its author.
        let (mut initiator, mut receiver) = channels();
        initiator.authenticate(key(1), [1; 32]);
        initiator.send("confirmed", json!({})).unwrap();
        let mut line = [0; 512];
        std::thread::sleep(Duration::from_millis(20));
        let length = receiver.stream.read(&mut line).unwrap();
        receiver.stream.write_all(&line[..length]).unwrap();
        assert!(initiator.receive(&["confirmed"], &soon()).is_err());
        assert!(from_hex::<1>(Some(&"0G".into())).is_none());
        assert!(from_hex::<1>(Some(&"AB".into())).is_none());
    }
}
