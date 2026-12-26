//! The certificates that identify devices.
//!
//! Every device has a certificate that its own authority has signed once. Pairing exchanges
//! both certificates, and the SHA-256 fingerprint of the first one identifies the device.
//! The profile of these certificates is the one of the desktop (`backend/security.py`).
use std::fmt;
use std::fs;
use std::io;
use std::path::Path;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
pub use onyx_engine::resume_store::hex;
use rcgen::{
    BasicConstraints, CertificateParams, DistinguishedName, DnType, ExtendedKeyUsagePurpose, IsCa,
    Issuer, KeyPair, KeyUsagePurpose, SerialNumber, PKCS_ECDSA_P256_SHA256,
};
use ring::rand::{SecureRandom, SystemRandom};
use ring::signature::{
    ECDSA_P256_SHA256_ASN1, ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair, UnparsedPublicKey,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use ::time::{Duration, OffsetDateTime};
use x509_parser::prelude::*;
use zeroize::Zeroizing;

use crate::platform::Platform;
use crate::storage;

const TLS_NAME: &str = "onyx.invalid";
const BEGIN: &str = "-----BEGIN CERTIFICATE-----";
const END: &str = "-----END CERTIFICATE-----";
const KEY_FILE: &str = "device.key.sealed";
const CERTIFICATE_FILE: &str = "device.pem";
const CA_FILE: &str = "ca.pem";

/// What a device shows others while pairing. The PEM texts have one fixed form, because
/// they are part of what both devices sign.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublicIdentity {
    pub name: String,
    pub fingerprint: String,
    pub certificate_pem: String,
    pub ca_pem: String,
}

/// Why the certificates of a device were refused.
#[derive(Debug, PartialEq, Eq)]
pub struct InvalidIdentity(pub &'static str);

impl fmt::Display for InvalidIdentity {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.0)
    }
}

/// The identity of this device.
pub struct Identity {
    pub fingerprint: String,
    pub certificate_pem: String,
    pub ca_pem: String,
    pub private_key_pem: Zeroizing<String>,
}

impl Identity {
    /// Read the identity, or create it when the application starts for the first time.
    pub fn open(directory: &Path, platform: &dyn Platform) -> io::Result<Self> {
        fs::create_dir_all(directory)?;
        let paths = [KEY_FILE, CERTIFICATE_FILE, CA_FILE].map(|name| directory.join(name));
        if paths.iter().all(|path| path.is_file()) {
            let [key, certificate, ca] = paths;
            let private_key = platform.unseal(&fs::read(key)?)?;
            let private_key = std::str::from_utf8(&private_key)
                .map(|text| Zeroizing::new(text.to_owned()))
                .map_err(|_| damaged())?;
            return Self::new(
                private_key,
                &fs::read_to_string(certificate)?,
                &fs::read_to_string(ca)?,
            );
        }
        // The key is written last, so a crash before that leaves nothing of value.
        if paths[0].exists() {
            return Err(damaged());
        }
        let (private_key, certificate, ca) = generate()?;
        let identity = Self::new(private_key, &certificate, &ca)?;
        storage::write(&paths[1], identity.certificate_pem.as_bytes())?;
        storage::write(&paths[2], identity.ca_pem.as_bytes())?;
        storage::write(&paths[0], &platform.seal(identity.private_key_pem.as_bytes())?)?;
        Ok(identity)
    }

    fn new(private_key_pem: Zeroizing<String>, certificate: &str, ca: &str) -> io::Result<Self> {
        let certificate = read_certificate(certificate).map_err(|_| damaged())?;
        let ca = read_certificate(ca).map_err(|_| damaged())?;
        let identity = Self {
            fingerprint: fingerprint(&certificate),
            certificate_pem: write_certificate(&certificate),
            ca_pem: write_certificate(&ca),
            private_key_pem,
        };
        // A key that belongs to another certificate would fail in every handshake.
        let proof = identity.sign(b"")?;
        if !verify(&identity.certificate_pem, b"", &proof) {
            return Err(damaged());
        }
        Ok(identity)
    }

    pub fn public(&self, name: &str) -> PublicIdentity {
        PublicIdentity {
            name: name.to_owned(),
            fingerprint: self.fingerprint.clone(),
            certificate_pem: self.certificate_pem.clone(),
            ca_pem: self.ca_pem.clone(),
        }
    }

    pub fn sign(&self, message: &[u8]) -> io::Result<Vec<u8>> {
        let key = KeyPair::from_pem(&self.private_key_pem).map_err(io::Error::other)?;
        let document = Zeroizing::new(key.serialize_der());
        let random = SystemRandom::new();
        EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &document, &random)
            .map_err(|_| damaged())?
            .sign(&random, message)
            .map(|signature| signature.as_ref().to_vec())
            .map_err(|_| io::Error::other("Could not sign with the device key"))
    }
}

fn damaged() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "The identity of this device is damaged. Clear the data of the app to create a new one, \
         then pair your devices again.",
    )
}

pub fn random_bytes<const SIZE: usize>() -> io::Result<[u8; SIZE]> {
    let mut bytes = [0; SIZE];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| io::Error::other("The system has no random numbers"))?;
    Ok(bytes)
}

/// Create a key and both certificates. The key of the authority is not kept.
fn generate() -> io::Result<(Zeroizing<String>, String, String)> {
    let now = OffsetDateTime::now_utc();
    let template = |name: &str, days: i64| -> io::Result<CertificateParams> {
        let mut params = CertificateParams::default();
        let mut subject = DistinguishedName::new();
        subject.push(DnType::CommonName, name);
        params.distinguished_name = subject;
        let mut serial = random_bytes::<20>()?;
        serial[0] &= 0x7f;
        params.serial_number = Some(SerialNumber::from_slice(&serial));
        params.not_before = now - Duration::minutes(5);
        params.not_after = now + Duration::days(days);
        Ok(params)
    };

    let authority = format!("ONYX-CA-{}", hex(&random_bytes::<16>()?));
    let mut ca_params = template(&authority, 3650)?;
    ca_params.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
    ca_params.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
    let ca_key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).map_err(io::Error::other)?;
    let ca = ca_params.self_signed(&ca_key).map_err(io::Error::other)?;

    let mut params = template(TLS_NAME, 730)?;
    params.is_ca = IsCa::ExplicitNoCa;
    params.subject_alt_names = vec![rcgen::SanType::DnsName(
        TLS_NAME.try_into().map_err(io::Error::other)?,
    )];
    params.extended_key_usages = vec![
        ExtendedKeyUsagePurpose::ServerAuth,
        ExtendedKeyUsagePurpose::ClientAuth,
    ];
    let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).map_err(io::Error::other)?;
    let certificate = params
        .signed_by(&key, &Issuer::new(ca_params, ca_key))
        .map_err(io::Error::other)?;
    Ok((
        Zeroizing::new(key.serialize_pem()),
        write_certificate(certificate.der()),
        write_certificate(ca.der()),
    ))
}

/// Read a text that holds exactly one certificate.
pub fn read_certificate(pem: &str) -> Result<Vec<u8>, InvalidIdentity> {
    let invalid = InvalidIdentity("Expected one PEM certificate");
    let body = pem
        .trim()
        .strip_prefix(BEGIN)
        .and_then(|rest| rest.strip_suffix(END));
    let Some(body) = body.filter(|body| body.starts_with(['\r', '\n'])) else {
        return Err(invalid);
    };
    let body: String = body.chars().filter(|c| !matches!(c, '\r' | '\n')).collect();
    STANDARD.decode(body).map_err(|_| invalid)
}

pub fn write_certificate(der: &[u8]) -> String {
    let body = STANDARD.encode(der);
    let mut pem = format!("{BEGIN}\n");
    for line in body.as_bytes().chunks(64) {
        // Base64 is ASCII.
        pem.extend(line.iter().map(|byte| char::from(*byte)));
        pem.push('\n');
    }
    pem.push_str(END);
    pem.push('\n');
    pem
}

pub fn fingerprint(der: &[u8]) -> String {
    hex(&Sha256::digest(der))
}

/// Whether the device with this certificate has signed the message.
pub fn verify(certificate_pem: &str, message: &[u8], signature: &[u8]) -> bool {
    let Ok(der) = read_certificate(certificate_pem) else {
        return false;
    };
    let Ok((_, certificate)) = X509Certificate::from_der(&der) else {
        return false;
    };
    let key = certificate.public_key();
    let is_p256 = key.algorithm.algorithm == oid_registry::OID_KEY_TYPE_EC_PUBLIC_KEY
        && key.algorithm.parameters.as_ref().and_then(|curve| curve.as_oid().ok())
            == Some(oid_registry::OID_EC_P256);
    is_p256
        && UnparsedPublicKey::new(&ECDSA_P256_SHA256_ASN1, &key.subject_public_key.data)
            .verify(message, signature)
            .is_ok()
}

/// Check the certificates of another device, and return them in their fixed form. This
/// accepts exactly the certificates that the engine can use later.
pub fn validate_peer(
    name: &str,
    expected_fingerprint: &str,
    certificate_pem: &str,
    ca_pem: &str,
    own_fingerprint: &str,
) -> Result<PublicIdentity, InvalidIdentity> {
    let certificate_der = read_certificate(certificate_pem)?;
    let ca_der = read_certificate(ca_pem)?;
    let certificate = parse(&certificate_der)?;
    let ca = parse(&ca_der)?;

    for signed in [&ca, &certificate] {
        if signed.issuer().as_raw() != ca.subject().as_raw()
            || signed.verify_signature(Some(ca.public_key())).is_err()
        {
            return Err(InvalidIdentity("The certificate was not issued by its authority"));
        }
        if !signed.validity().is_valid() {
            return Err(InvalidIdentity("Certificate expired or not yet valid"));
        }
    }

    let unsupported = InvalidIdentity("Unsupported certificate constraints");
    // Fails if an extension occurs twice.
    let ca_extensions = ca.extensions_map().map_err(|_| InvalidIdentity("Duplicate extension"))?;
    let extensions = certificate
        .extensions_map()
        .map_err(|_| InvalidIdentity("Duplicate extension"))?;
    for (map, is_ca) in [(&ca_extensions, true), (&extensions, false)] {
        for extension in map.values() {
            let known = match extension.parsed_extension() {
                ParsedExtension::NameConstraints(_) => return Err(unsupported),
                ParsedExtension::BasicConstraints(_) | ParsedExtension::KeyUsage(_) => true,
                ParsedExtension::SubjectAlternativeName(_)
                | ParsedExtension::ExtendedKeyUsage(_) => !is_ca,
                _ => false,
            };
            if extension.critical && !known {
                return Err(unsupported);
            }
        }
    }

    let mut signs_certificates = false;
    let mut is_authority = false;
    for extension in ca_extensions.values() {
        match extension.parsed_extension() {
            ParsedExtension::BasicConstraints(constraints) => is_authority = constraints.ca,
            ParsedExtension::KeyUsage(usage) => signs_certificates = usage.key_cert_sign(),
            _ => {}
        }
    }
    if !is_authority || !signs_certificates {
        return Err(InvalidIdentity("Invalid CA certificate"));
    }

    let mut is_leaf = false;
    let mut has_name = false;
    let mut has_usage = false;
    for extension in extensions.values() {
        match extension.parsed_extension() {
            ParsedExtension::BasicConstraints(constraints) => is_leaf = !constraints.ca,
            ParsedExtension::KeyUsage(usage) if !usage.digital_signature() => {
                return Err(InvalidIdentity("Device certificate cannot sign TLS handshakes"));
            }
            ParsedExtension::SubjectAlternativeName(names) => {
                has_name = names
                    .general_names
                    .iter()
                    .any(|name| matches!(name, GeneralName::DNSName(TLS_NAME)));
            }
            ParsedExtension::ExtendedKeyUsage(usage) => {
                has_usage = usage.server_auth && usage.client_auth;
            }
            _ => {}
        }
    }
    if !is_leaf || !has_name || !has_usage {
        return Err(InvalidIdentity("Invalid device certificate"));
    }

    let fingerprint = fingerprint(&certificate_der);
    if fingerprint != expected_fingerprint {
        return Err(InvalidIdentity("Certificate fingerprint mismatch"));
    }
    if fingerprint == own_fingerprint {
        return Err(InvalidIdentity("Device is already the local identity"));
    }
    Ok(PublicIdentity {
        name: name.to_owned(),
        fingerprint,
        certificate_pem: write_certificate(&certificate_der),
        ca_pem: write_certificate(&ca_der),
    })
}

fn parse(der: &[u8]) -> Result<X509Certificate<'_>, InvalidIdentity> {
    match X509Certificate::from_der(der) {
        Ok(([], certificate)) => Ok(certificate),
        _ => Err(InvalidIdentity("Invalid certificate")),
    }
}

/// Names travel in announcements, which allow only these characters.
pub fn is_device_name(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::testing::TestPlatform;

    pub fn identity() -> Identity {
        let (key, certificate, ca) = generate().unwrap();
        Identity::new(key, &certificate, &ca).unwrap()
    }

    #[test]
    fn an_identity_is_created_once_and_its_key_is_never_stored_in_the_clear() {
        let directory = tempfile::tempdir().unwrap();
        let platform = TestPlatform::new(directory.path());
        let path = directory.path().join("identity");
        let first = Identity::open(&path, &platform).unwrap();
        for entry in fs::read_dir(&path).unwrap() {
            let content = fs::read(entry.unwrap().path()).unwrap();
            assert!(!String::from_utf8_lossy(&content).contains("PRIVATE KEY"));
        }
        let second = Identity::open(&path, &platform).unwrap();
        assert_eq!(first.fingerprint, second.fingerprint);
        assert_eq!(first.private_key_pem, second.private_key_pem);

        fs::write(path.join(KEY_FILE), b"damaged").unwrap();
        assert!(Identity::open(&path, &platform).is_err());
    }

    #[test]
    fn only_a_complete_identity_of_another_device_is_valid() {
        let (own, peer, stranger) = (identity(), identity(), identity());
        let check = |fingerprint: &str, certificate: &str, ca: &str| {
            validate_peer("Desktop", fingerprint, certificate, ca, &own.fingerprint)
        };
        let valid = check(&peer.fingerprint, &peer.certificate_pem, &peer.ca_pem).unwrap();
        assert_eq!(valid, peer.public("Desktop"));
        // Another form of the same text gives the same identity.
        let other_form = format!("\n{}", peer.certificate_pem.replace('\n', "\r\n"));
        assert_eq!(check(&peer.fingerprint, &other_form, &peer.ca_pem).unwrap(), valid);

        for (fingerprint, certificate, ca) in [
            (&stranger.fingerprint, &peer.certificate_pem, &peer.ca_pem),
            (&peer.fingerprint, &peer.certificate_pem, &stranger.ca_pem),
            (&peer.fingerprint, &peer.ca_pem, &peer.ca_pem),
            (&peer.fingerprint, &peer.certificate_pem, &peer.certificate_pem),
            (&own.fingerprint, &own.certificate_pem, &own.ca_pem),
        ] {
            assert!(check(fingerprint, certificate, ca).is_err());
        }
        let two = format!("{0}{0}", peer.certificate_pem);
        assert!(check(&peer.fingerprint, &two, &peer.ca_pem).is_err());
    }

    #[test]
    fn a_signature_belongs_to_one_device_and_message() {
        let (device, other) = (identity(), identity());
        let signature = device.sign(b"message").unwrap();
        assert!(verify(&device.certificate_pem, b"message", &signature));
        assert!(!verify(&device.certificate_pem, b"another", &signature));
        assert!(!verify(&other.certificate_pem, b"message", &signature));
    }

    #[test]
    fn device_names_fit_into_announcements() {
        assert!(is_device_name("Pixel-9_Pro.local"));
        for name in ["", "Pixel 9", "Telefon ż", "a|b", &"a".repeat(65)] {
            assert!(!is_device_name(name), "{name}");
        }
    }
}
