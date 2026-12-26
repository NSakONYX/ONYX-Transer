# LAN pairing protocol

Interactive pairing uses TCP 7881 on private, link-local and loopback IPv4 networks. A discovered address is a routing hint and its advertised fingerprint is an expected pin. A UDP advertisement cannot create trust. The same applies to a [QR code](#starting-with-a-qr-code) and to an address that the user enters with [Connect by IP](architecture.md#connect-by-ip). It replaces the announcement as the hint, and the fingerprint that answers there becomes the expected pin. The token-protected desktop API stays on loopback. TCP 7878 continues to carry the mutual TLS file-transfer protocol. On a firewall that filters incoming LAN connections, allow TCP 7881 for the backend on trusted local networks when using incoming pairing.

## Starting with a QR code

A QR code saves the search for a device and the typing of an address. It is not a part of the authentication, and the protocol below does not know about it. It contains one line of ASCII text:

```text
ONYX-PAIR|1|<fingerprint>|<name>|<address>[,<address>…]
```

| Field | Content |
| --- | --- |
| `1` | Version of this format. A device refuses a newer one and asks for an update. |
| Fingerprint | SHA-256 of the device certificate, 64 lowercase hexadecimal digits |
| Name | 1 to 64 letters, digits, dots, hyphens and underscores |
| Addresses | 1 to 4 private or link-local IPv4 addresses without a port |

The whole text has at most 256 characters. The device that scans it refuses everything else before it opens a connection.

- **Only public data.** Discovery announces the same fingerprint, name and address in the network. The code contains no private key, one-time code or token, so it does not have to expire. A photo of it allows nothing that a member of the same network could not try anyway.
- **Protection against another identity.** The fingerprint is the expected pin of the session. The initiator ends the session if a device with another certificate answers at the address, before anyone is asked for a code.
- **No automatic trust.** The receiver still asks its user, shows a new one-time code for this session and checks it with OPAQUE. Both users confirm at the end. The limits for requests and attempts are the same as without a QR code.
- **Several addresses.** The initiator starts with the one that is closest to its own network and tries the next one if a device does not answer. Every attempt uses a new nonce.

On the desktop, the engine creates the code with the command `invitation`, and `GET /api/pairing/invitation` returns it. This fails if pairing requests are turned off or the computer has no private address. Phones show and scan codes. The camera is used only while the scanner is open, the picture is evaluated on the phone, and neither is stored or sent.

## Identity and key exchange

1. The initiator and receiver exchange version 1 hellos with independent 128-bit random nonces, names, expected peer fingerprints and public leaf and CA certificates. The initiator checks the receiver's leaf fingerprint against the selected device. The receiver checks the offer targets its own fingerprint. Each side validates the existing ONYX certificate profile and date bounds. Both devices sign the hash of the normalized, ordered hellos with their P-256 device keys, using role-specific proof inputs. The other side verifies each signature before asking for user approval.
2. The receiver asks the local user to accept. On acceptance it generates a uniformly random eight-digit code, including possible leading zeroes, using the system RNG. The initiator enters the code locally. The receiver performs OPAQUE registration entirely in its private helper process, including both sides of the registration exchange. Each attempt creates a fresh server setup and registration record.
3. The devices exchange OPAQUE KE1, KE2 and KE3 messages over bounded, newline-delimited JSON frames. The ciphersuite uses Ristretto255, SHA-512 and TripleDH. The OPAQUE context is a domain-separated SHA-256 digest of the signed hello binding and attempt number. The library verifies the server confirmation in KE2 and the client confirmation in KE3. The receiver acknowledges successful KE3 using an HMAC-SHA-256 control frame. Afterward each control MAC covers the role, attempt context and message under the OPAQUE session key. Each side accepts only the control expected at its current step.
4. After verification, the initiator confirms trust and then the receiver confirms. Approval and durable preparation precede activation on either side. Each side stages the validated peer in a synced file that the trust store ignores. The receiver activates its record with an atomic rename and sends an authenticated commit receipt. The initiator activates its own record, returns its commit receipt and waits for the receiver's authenticated final receipt before reporting success.

Each frame is at most 8,192 bytes, including its terminating newline. A `hello` carries `version`, `nonce`, `target` and an `identity` object with the device name, leaf fingerprint, leaf PEM and CA PEM. The transcript uses the normalized hellos without the outer `type` field, in initiator and receiver order. Canonical JSON uses sorted keys, ASCII escaping and no optional whitespace. The binding is SHA-256 over `ONYX-LAN-Pairing/1` followed by that canonical array. A `proof` carries a lowercase hex DER ECDSA signature over the domain, a NUL-delimited `certificate proof` label, sender role and binding. The attempt context hashes the domain, a NUL-delimited `pake` label, the binding and one byte for the attempt number.

The `ke1`, `ke2` and `ke3` frames carry the library's serialized messages as lowercase hex. If the initiator cannot verify KE2 with the entered code, it sends `retry` and receives `incorrect` before the next attempt. After KE3, the `mac` field is lowercase hex HMAC over the domain, a NUL-delimited `control` label, the attempt context and the canonical JSON array of sender role and frame without its MAC. The authenticated success sequence is receiver `verified`, initiator `confirmed`, receiver `prepared` after its own confirmation, initiator `prepared`, receiver `committed`, initiator `committed`, and receiver `finished`.

The session clock is monotonic. It expires after 120 seconds, including the approval, confirmation and save steps. Connection setup and certificate proofs have a five-second budget. Each session allows at most three code attempts, with one successful use. The listener admits at most three requests per source IP and 16 globally in a rolling 60-second window, with at most four concurrent inbound sessions and one locally initiated session. Rate limits reset with the backend. Concurrent requests for the same fingerprint are declined or reported as busy.

The code and derived secrets are held in memory. The PAKE adapter uses a private subprocess pipe for the code and session key. The receiver's desktop fetches its displayed code through a dedicated authenticated loopback response with `Cache-Control: no-store`. Codes, keys and registration records stay out of the LAN protocol, state snapshots, logs and on-disk application data. The OS may retain process memory in swap or crash dumps.

## Failure and trust storage

Staging files contain only public peer data and are ignored by TLS. Failed sessions clear their staged records, and startup sweeps records left by a process crash. The trust changes and receiver lifecycle operations share the backend lock. New TLS handshakes read the current peer records and check the exact peer fingerprint. Existing connections keep their established TLS state.

Each device has its own durable store. If the initiator reports an authenticated storage failure before its commit, the receiver rolls back its record. The trust record retains an unconfirmed marker until the receipt exchange finishes locally. After a disconnect or process crash, the device can display that marker alongside the locally approved pin. Both users had already confirmed and both peers had authenticated before either pin could be activated. Review the saved peer on each device and remove a leftover trust entry before retrying. Power-loss durability also depends on the local filesystem. Revocation is local and can be repeated on the other device.

## Dependencies and assumptions

The engine pins `opaque-ke = 5.0.0-pre.0`. The library implements RFC 9807 and its earlier release received a 2021 NCC Group audit. The pinned upstream prerelease uses the patched RustCrypto dependency stack for RUSTSEC-2026-0387 and requires Rust 1.88 or later. This ONYX integration and the selected prerelease have no independent audit. The configuration uses OPAQUE's identity key-stretching function because verifier records are generated for one attempt and stay in the receiver process. The adapter uses `rand` for operating system entropy, `sha2` for the library's SHA-512 type and `zeroize` for its code and key buffers. Python's existing `cryptography` package handles X.509 validation and ECDSA signatures. The standard library provides randomness, hashing and MAC operations. [OPAQUE RFC](https://www.rfc-editor.org/rfc/rfc9807.html), [opaque-ke release](https://github.com/meta/opaque-ke/releases/tag/v5.0.0-pre.0), [audit history](https://docs.rs/crate/opaque-ke/4.0.1), [RustSec advisory](https://rustsec.org/advisories/RUSTSEC-2026-0387.html).

Security assumes the users read the code from the intended receiving device or share it through a private channel, and that both devices and their private-key stores are trusted. A LAN participant can observe discovery and pairing metadata and can block or delay connections. An active participant can make online code guesses within the admission and attempt limits. Multiple profiles on one host share the same default pairing port, so one profile can receive while another initiates. Both devices need a version with LAN pairing for the interactive workflow.
