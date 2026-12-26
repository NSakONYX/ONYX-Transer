//! The key exchange with a one-time code, based on OPAQUE.
//!
//! `run` is a private stdin/stdout adapter for one attempt. The Python pairing service
//! of the desktop owns the network, timeout and user decisions.
use std::io::{self, Read, Write};

use opaque_ke::{
    ClientLogin, ClientLoginFinishParameters, ClientRegistration, CredentialFinalization,
    CredentialRequest, CredentialResponse, Ristretto255, ServerLogin, ServerLoginParameters,
    ServerRegistration, ServerSetup, TripleDh, ciphersuite::CipherSuite,
};
use rand::{rand_core::UnwrapErr, rngs::SysRng};
use zeroize::Zeroizing;

struct PairingSuite;

impl CipherSuite for PairingSuite {
    type OprfCs = Ristretto255;
    type KeyExchange = TripleDh<Ristretto255, opaque_sha2::Sha512>;
    type Ksf = opaque_ke::ksf::Identity;
}

pub fn run(role: &str) -> io::Result<()> {
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    let mut code = Zeroizing::new([0; 8]);
    let mut context = [0; 32];
    input.read_exact(code.as_mut())?;
    input.read_exact(&mut context)?;
    if !code.iter().all(u8::is_ascii_digit) {
        return Err(io::Error::other("Invalid local pairing input"));
    }
    if role == "client" {
        client(&mut input, &mut output, code.as_ref(), &context)
    } else {
        server(&mut input, &mut output, code.as_ref(), &context)
    }
}

/// The key that both sides derive from the right code.
pub type SessionKey = Zeroizing<Vec<u8>>;

/// One attempt of the device on which the user enters the code.
pub struct ClientAttempt {
    state: ClientLogin<PairingSuite>,
    code: Zeroizing<Vec<u8>>,
}

impl ClientAttempt {
    /// Returns the first message as well.
    pub fn start(code: &[u8]) -> io::Result<(Self, Vec<u8>)> {
        let login =
            ClientLogin::<PairingSuite>::start(&mut UnwrapErr(SysRng), code).map_err(pake_error)?;
        let message = login.message.serialize().to_vec();
        let code = Zeroizing::new(code.to_vec());
        Ok((Self { state: login.state, code }, message))
    }

    /// Returns the last message and the key, or nothing if the codes differ.
    pub fn finish(
        self,
        context: &[u8],
        response: &[u8],
    ) -> io::Result<Option<(Vec<u8>, SessionKey)>> {
        let response = CredentialResponse::deserialize(response).map_err(pake_error)?;
        let parameters = ClientLoginFinishParameters {
            context: Some(context),
            ..Default::default()
        };
        let Ok(result) =
            self.state.finish(&mut UnwrapErr(SysRng), &self.code, response, parameters)
        else {
            return Ok(None);
        };
        let key = Zeroizing::new(result.session_key);
        let _export_key = Zeroizing::new(result.export_key);
        Ok(Some((result.message.serialize().to_vec(), Zeroizing::new(key.to_vec()))))
    }
}

/// One attempt of the device that shows the code.
pub struct ServerAttempt {
    state: ServerLogin<PairingSuite>,
    context: Vec<u8>,
}

impl ServerAttempt {
    /// Answers the first message of the client.
    pub fn start(code: &[u8], context: &[u8], request: &[u8]) -> io::Result<(Self, Vec<u8>)> {
        let mut rng = UnwrapErr(SysRng);
        let request = CredentialRequest::deserialize(request).map_err(pake_error)?;
        // Both sides of registration are local to the code-generating device.
        let setup = ServerSetup::<PairingSuite>::new(&mut rng);
        let registration =
            ClientRegistration::<PairingSuite>::start(&mut rng, code).map_err(pake_error)?;
        let response =
            ServerRegistration::start(&setup, registration.message, context).map_err(pake_error)?;
        let result = registration
            .state
            .finish(&mut rng, code, response.message, Default::default())
            .map_err(pake_error)?;
        let _export_key = Zeroizing::new(result.export_key);
        let record = ServerRegistration::finish(result.message);
        let login = ServerLogin::start(
            &mut rng,
            &setup,
            Some(record),
            request,
            context,
            server_parameters(context),
        )
        .map_err(pake_error)?;
        let message = login.message.serialize().to_vec();
        Ok((Self { state: login.state, context: context.to_vec() }, message))
    }

    /// Returns the key, or nothing if the client has not proven that it knows the code.
    pub fn finish(self, finalization: &[u8]) -> io::Result<Option<SessionKey>> {
        let finalization = CredentialFinalization::deserialize(finalization).map_err(pake_error)?;
        Ok(self
            .state
            .finish(finalization, server_parameters(&self.context))
            .ok()
            .map(|result| Zeroizing::new(Zeroizing::new(result.session_key).to_vec())))
    }
}

fn server_parameters(context: &[u8]) -> ServerLoginParameters<'_, '_> {
    ServerLoginParameters {
        context: Some(context),
        ..Default::default()
    }
}

fn client(
    input: &mut impl Read,
    output: &mut impl Write,
    code: &[u8],
    context: &[u8],
) -> io::Result<()> {
    let (attempt, request) = ClientAttempt::start(code)?;
    write_frame(output, &request)?;
    match attempt.finish(context, &read_frame(input)?)? {
        Some((finalization, key)) => {
            write_frame(output, &finalization)?;
            write_frame(output, &key)
        }
        None => write_frame(output, &[]),
    }
}

fn server(
    input: &mut impl Read,
    output: &mut impl Write,
    code: &[u8],
    context: &[u8],
) -> io::Result<()> {
    let (attempt, response) = ServerAttempt::start(code, context, &read_frame(input)?)?;
    write_frame(output, &response)?;
    match attempt.finish(&read_frame(input)?)? {
        Some(key) => write_frame(output, &key),
        None => write_frame(output, &[]),
    }
}

fn pake_error(_: impl std::fmt::Debug) -> io::Error {
    io::Error::other("Pairing key exchange failed")
}

fn read_frame(input: &mut impl Read) -> io::Result<Vec<u8>> {
    let mut size = [0; 2];
    input.read_exact(&mut size)?;
    let size = usize::from(u16::from_be_bytes(size));
    if size > 1024 {
        return Err(io::Error::other("Invalid local pairing frame"));
    }
    let mut bytes = vec![0; size];
    input.read_exact(&mut bytes)?;
    Ok(bytes)
}

fn write_frame(output: &mut impl Write, bytes: &[u8]) -> io::Result<()> {
    let size = u16::try_from(bytes.len()).map_err(io::Error::other)?;
    output.write_all(&size.to_be_bytes())?;
    output.write_all(bytes)?;
    output.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_same_code_and_context_give_a_common_key() {
        for (code, context, matches) in [
            (b"01234567", b"session", true),
            (b"01234568", b"session", false),
            (b"01234567", b"another", false),
        ] {
            let (client, request) = ClientAttempt::start(code).unwrap();
            let (server, response) = ServerAttempt::start(b"01234567", b"session", &request).unwrap();
            let finished = client.finish(context, &response).unwrap();
            assert_eq!(finished.is_some(), matches);
            if let Some((finalization, key)) = finished {
                assert_eq!(server.finish(&finalization).unwrap(), Some(key));
            }
        }
    }
}
