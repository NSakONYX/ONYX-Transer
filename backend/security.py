import json
import os
import re
import secrets
import tempfile
from datetime import UTC, datetime, timedelta

from cryptography import x509
from cryptography.exceptions import InvalidSignature, UnsupportedAlgorithm
from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.asymmetric import ec
from cryptography.x509.oid import ExtendedKeyUsageOID, NameOID

TLS_NAME = "onyx.invalid"
CERTIFICATE_PEM = re.compile(
    r"-----BEGIN CERTIFICATE-----\r?\n[A-Za-z0-9+/=\r\n]+-----END CERTIFICATE-----"
)


class AlreadyPairedError(ValueError):
    pass


class DeviceSecurity:
    def __init__(self, directory):
        self.directory = directory

        self.key_path = directory / "device.key"
        self.cert_path = directory / "device.pem"
        self.ca_path = directory / "ca.pem"

        self.peers_directory = directory / "peers"

    @staticmethod
    def write_file(path, data):
        temporary_path = None
        try:
            with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as file:
                temporary_path = file.name
                file.write(data)
                file.flush()
                os.fsync(file.fileno())

            os.replace(temporary_path, path)
        finally:
            if temporary_path is not None:
                try:
                    os.unlink(temporary_path)
                except FileNotFoundError:
                    pass

    @staticmethod
    def fingerprint(certificate):
        return certificate.fingerprint(hashes.SHA256()).hex()

    def initialize(self):
        self.directory.mkdir(parents=True, exist_ok=True, mode=0o700)

        self.peers_directory.mkdir(exist_ok=True, mode=0o700)
        for path in self.peers_directory.glob("*.pairing"):
            path.unlink()

        paths = (self.key_path, self.cert_path, self.ca_path)

        if all(path.is_file() for path in paths):
            return

        if any(path.exists() for path in paths):
            raise RuntimeError("Incomplete device identity - recovery required")

        self.generate_identity()

    def generate_identity(self):
        now = datetime.now(UTC)

        ca_key = ec.generate_private_key(ec.SECP256R1())

        device_key = ec.generate_private_key(ec.SECP256R1())

        ca_name = x509.Name(
            [
                x509.NameAttribute(
                    NameOID.COMMON_NAME, f"ONYX-CA-{secrets.token_hex(16)}"
                )
            ]
        )

        device_name = x509.Name([x509.NameAttribute(NameOID.COMMON_NAME, TLS_NAME)])

        ca_certificate = (
            x509.CertificateBuilder()
            .subject_name(ca_name)
            .issuer_name(ca_name)
            .public_key(ca_key.public_key())
            .serial_number(x509.random_serial_number())
            .not_valid_before(now - timedelta(minutes=5))
            .not_valid_after(now + timedelta(days=3650))
            .add_extension(x509.BasicConstraints(ca=True, path_length=0), critical=True)
            .add_extension(
                x509.KeyUsage(
                    digital_signature=False,
                    content_commitment=False,
                    key_encipherment=False,
                    data_encipherment=False,
                    key_agreement=False,
                    key_cert_sign=True,
                    crl_sign=True,
                    encipher_only=False,
                    decipher_only=False,
                ),
                critical=True,
            )
            .sign(ca_key, hashes.SHA256())
        )

        device_certificate = (
            x509.CertificateBuilder()
            .subject_name(device_name)
            .issuer_name(ca_name)
            .public_key(device_key.public_key())
            .serial_number(x509.random_serial_number())
            .not_valid_before(now - timedelta(minutes=5))
            .not_valid_after(now + timedelta(days=730))
            .add_extension(
                x509.BasicConstraints(ca=False, path_length=None), critical=True
            )
            .add_extension(
                x509.SubjectAlternativeName([x509.DNSName(TLS_NAME)]), critical=False
            )
            .add_extension(
                x509.ExtendedKeyUsage(
                    [ExtendedKeyUsageOID.SERVER_AUTH, ExtendedKeyUsageOID.CLIENT_AUTH]
                ),
                critical=False,
            )
            .sign(ca_key, hashes.SHA256())
        )

        private_key = device_key.private_bytes(
            serialization.Encoding.PEM,
            serialization.PrivateFormat.PKCS8,
            serialization.NoEncryption(),
        )

        self.write_file(self.key_path, private_key)

        self.write_file(
            self.cert_path, device_certificate.public_bytes(serialization.Encoding.PEM)
        )

        self.write_file(
            self.ca_path, ca_certificate.public_bytes(serialization.Encoding.PEM)
        )

    def identity(self):
        certificate = self.load_certificate(self.cert_path.read_text(encoding="utf-8"))
        ca = self.load_certificate(self.ca_path.read_text(encoding="utf-8"))
        return {
            "fingerprint": self.fingerprint(certificate),
            "certificate_pem": certificate.public_bytes(
                serialization.Encoding.PEM
            ).decode(),
            "ca_pem": ca.public_bytes(serialization.Encoding.PEM).decode(),
        }

    @staticmethod
    def load_certificate(pem):
        document = pem.strip()
        if CERTIFICATE_PEM.fullmatch(document) is None:
            raise ValueError("Expected one PEM certificate")
        return x509.load_pem_x509_certificate(document.encode("ascii"))

    def list_peers(self):
        peers = []

        for path in self.peers_directory.glob("*.json"):
            peers.append(json.loads(path.read_text(encoding="utf-8")))

        return peers

    def validate_peer(self, name, expected_fingerprint, certificate_pem, ca_pem):
        try:
            certificate = self.load_certificate(certificate_pem)

            ca = self.load_certificate(ca_pem)

            ca.verify_directly_issued_by(ca)

            certificate.verify_directly_issued_by(ca)

            if not ca.extensions.get_extension_for_class(
                x509.BasicConstraints
            ).value.ca:
                raise ValueError("Invalid CA certificate")

            if not ca.extensions.get_extension_for_class(
                x509.KeyUsage
            ).value.key_cert_sign:
                raise ValueError("CA certificate cannot sign certificates")

            try:
                key_usage = certificate.extensions.get_extension_for_class(
                    x509.KeyUsage
                )
            except x509.ExtensionNotFound:
                key_usage = None
            if key_usage is not None and not key_usage.value.digital_signature:
                raise ValueError("Device certificate cannot sign TLS handshakes")

            # Pairing accepts the direct leaf/CA profile used by the engine.
            supported = (x509.BasicConstraints, x509.KeyUsage)
            for item, extensions in (
                (ca, supported),
                (
                    certificate,
                    (*supported, x509.SubjectAlternativeName, x509.ExtendedKeyUsage),
                ),
            ):
                if any(
                    isinstance(extension.value, x509.NameConstraints)
                    or (
                        extension.critical
                        and not isinstance(extension.value, extensions)
                    )
                    for extension in item.extensions
                ):
                    raise ValueError("Unsupported certificate constraints")

            if certificate.extensions.get_extension_for_class(
                x509.BasicConstraints
            ).value.ca:
                raise ValueError("Invalid device certificate")

            names = certificate.extensions.get_extension_for_class(
                x509.SubjectAlternativeName
            ).value.get_values_for_type(x509.DNSName)

            if TLS_NAME not in names:
                raise ValueError("Invalid certificate identity")

            usage = certificate.extensions.get_extension_for_class(
                x509.ExtendedKeyUsage
            ).value

            if (
                ExtendedKeyUsageOID.SERVER_AUTH not in usage
                or ExtendedKeyUsageOID.CLIENT_AUTH not in usage
            ):
                raise ValueError("Invalid certificate usage")

            now = datetime.now(UTC)

            for item in (certificate, ca):
                if not (item.not_valid_before_utc <= now <= item.not_valid_after_utc):
                    raise ValueError("Certificate expired or not yet valid")

        except (
            ValueError,
            TypeError,
            InvalidSignature,
            UnsupportedAlgorithm,
            x509.DuplicateExtension,
            x509.ExtensionNotFound,
        ) as error:
            raise ValueError("Invalid pairing certificates") from error

        fingerprint = self.fingerprint(certificate)

        if not secrets.compare_digest(fingerprint, expected_fingerprint.lower()):
            raise ValueError("Certificate fingerprint mismatch")

        if fingerprint == self.identity()["fingerprint"]:
            raise ValueError("Device is already the local identity")

        return {
            "name": name,
            "fingerprint": fingerprint,
            "certificate_pem": certificate.public_bytes(
                serialization.Encoding.PEM
            ).decode(),
            "ca_pem": ca.public_bytes(serialization.Encoding.PEM).decode(),
        }

    def new_peer_path(self, fingerprint):
        path = self.peers_directory / f"{fingerprint}.json"

        if path.exists():
            raise AlreadyPairedError(
                "Device is already paired. Remove trust before pairing again."
            )

        return path

    def add_peer(self, name, expected_fingerprint, certificate_pem, ca_pem):
        peer = self.validate_peer(name, expected_fingerprint, certificate_pem, ca_pem)
        path = self.new_peer_path(peer["fingerprint"])
        self.write_file(path, json.dumps(peer, indent=2).encode())
        return peer

    def stage_peer(self, peer, session_id):
        self.new_peer_path(peer["fingerprint"])
        path = self.peers_directory / f"{session_id}.pairing"
        record = peer | {"pairing_unconfirmed": True}
        self.write_file(path, json.dumps(record, indent=2).encode())
        return path

    def activate_peer(self, staged_path, fingerprint):
        os.replace(staged_path, self.new_peer_path(fingerprint))

    def confirm_peer(self, fingerprint):
        peer = self.get_peer(fingerprint)
        peer.pop("pairing_unconfirmed", None)
        path = self.peers_directory / f"{fingerprint}.json"
        self.write_file(path, json.dumps(peer, indent=2).encode())

    def get_peer(self, fingerprint):
        if not re.fullmatch(r"[a-f0-9]{64}", fingerprint):
            raise ValueError("Invalid peer fingerprint")

        if fingerprint == self.identity()["fingerprint"]:
            return self.identity()

        path = self.peers_directory / f"{fingerprint}.json"

        if not path.is_file():
            raise ValueError("Device is not paired")

        return json.loads(path.read_text(encoding="utf-8"))

    def remove_peer(self, fingerprint):
        if not re.fullmatch(r"[a-f0-9]{64}", fingerprint):
            raise ValueError("Invalid peer fingerprint")

        path = self.peers_directory / f"{fingerprint}.json"

        if not path.is_file():
            raise ValueError("Paired device not found")

        path.unlink()

    def base_environment(self):
        return {
            "ONYX_TLS_CERT": str(self.cert_path),
            "ONYX_TLS_KEY": str(self.key_path),
            "ONYX_IDENTITY_ID": self.identity()["fingerprint"],
        }

    def server_environment(self):
        return {
            "ONYX_TRUST_DIRECTORY": str(self.peers_directory),
            "ONYX_LOCAL_CA": str(self.ca_path),
        }

    def client_environment(self, fingerprint):
        peer = self.get_peer(fingerprint)

        path = self.peers_directory / f"{fingerprint}.pem"

        certificate_bundle = peer["ca_pem"].encode()
        try:
            existing_bundle = path.read_bytes()
        except FileNotFoundError:
            existing_bundle = None

        if existing_bundle != certificate_bundle:
            self.write_file(path, certificate_bundle)

        return {"ONYX_TLS_CA": str(path), "ONYX_EXPECTED_PEER": fingerprint}
