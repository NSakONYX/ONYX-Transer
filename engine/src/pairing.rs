//! Private stdin/stdout adapter for OPAQUE. The Python pairing service owns
//! the network, timeout and user decisions. This command handles one attempt.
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

fn client(
    input: &mut impl Read,
    output: &mut impl Write,
    code: &[u8],
    context: &[u8],
) -> io::Result<()> {
    let mut rng = UnwrapErr(SysRng);
    let login = ClientLogin::<PairingSuite>::start(&mut rng, code).map_err(pake_error)?;
    write_frame(output, &login.message.serialize())?;
    let response = CredentialResponse::deserialize(&read_frame(input)?).map_err(pake_error)?;
    let parameters = ClientLoginFinishParameters {
        context: Some(context),
        ..Default::default()
    };
    match login.state.finish(&mut rng, code, response, parameters) {
        Ok(result) => {
            let key = Zeroizing::new(result.session_key);
            let _export_key = Zeroizing::new(result.export_key);
            write_frame(output, &result.message.serialize())?;
            write_frame(output, key.as_ref())
        }
        Err(_) => write_frame(output, &[]),
    }
}

fn server(
    input: &mut impl Read,
    output: &mut impl Write,
    code: &[u8],
    context: &[u8],
) -> io::Result<()> {
    let mut rng = UnwrapErr(SysRng);
    let request = CredentialRequest::deserialize(&read_frame(input)?).map_err(pake_error)?;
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

    let parameters = ServerLoginParameters {
        context: Some(context),
        ..Default::default()
    };
    let login = ServerLogin::start(
        &mut rng,
        &setup,
        Some(record),
        request,
        context,
        parameters.clone(),
    )
    .map_err(pake_error)?;
    write_frame(output, &login.message.serialize())?;
    let finalization =
        CredentialFinalization::deserialize(&read_frame(input)?).map_err(pake_error)?;
    match login.state.finish(finalization, parameters) {
        Ok(result) => write_frame(output, Zeroizing::new(result.session_key).as_ref()),
        Err(_) => write_frame(output, &[]),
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
