<p align="center">
  <img src="frontend/src-tauri/icons/icon.png" alt="" width="96" height="96">
</p>

<h1 align="center">ONYX Transfer</h1>

<p align="center">
  Send files and folders directly between your own devices.<br>
  In your local network, encrypted, without an account or a cloud.
</p>

<p align="center">
  <a href="https://github.com/NSakONYX/ONYX-Transfer/releases/latest"><b>Download</b></a> ·
  <a href="docs/installation.md">Installation</a> ·
  <a href="docs/usage.md">Usage guide</a> ·
  <a href="docs/mobile.md">Android</a> ·
  <a href="docs/architecture.md">Architecture</a>
</p>

[![Transfer screen of the desktop app with a folder, a group of recipients and Smart Folder Update](docs/screenshots/transfer-onyx.png)](docs/screenshots/transfer-onyx.png)

ONYX Transfer connects **Windows, Linux, macOS and Android** in the same network. You pair two devices once, with a QR code or from a list, and confirm it with a one-time code. After that, they can send each other files of any size over TLS 1.3. The receiving person decides about every transfer, and every file is verified with SHA-256.

## What it does

**Transfer**

- Send files and whole folders to one or [several devices](docs/usage.md#send-to-several-devices), or to a group of them. Every device gets a transfer of its own and answers for itself.
- Send only what has changed with [Smart Folder Update](docs/usage.md#smart-folder-update). Files are compared by content, and the earlier version of the folder is never touched.
- Pause and resume. Interrupted transfers continue from the last verified data, also after a restart.
- [Queue](docs/usage.md#queue-transfers) transfers with priorities, limit the bandwidth and save [presets](docs/usage.md#transfer-presets) for what you send often.
- [Leave out files](docs/usage.md#leave-out-files) such as `node_modules`, accept [only some files](docs/usage.md#receive-files) of a set, or [ask another device for files](docs/usage.md#ask-for-files).

**Stay in control**

- Nothing is saved without your approval. [Auto-Accept](docs/usage.md#accept-transfers-automatically) is off by default and applies to one paired device and up to a size that you choose.
- Choose a folder for each device, sort received files into [subfolders](docs/usage.md#sort-received-files-into-subfolders), and check later whether they are [still unchanged](docs/usage.md#transfer-history). Existing files are never replaced.
- Search the history, see [statistics](docs/usage.md#statistics), and open every transfer in the inspector with its stages and speeds. All of this stays on your device.

**Understand the connection**

- [ONYX Link](docs/usage.md#check-a-connection-with-onyx-link) measures the response time and the real speed between two paired devices, tests your storage, and points out what looks unusual. It exports a report that contains no names or addresses unless you want them.

## Screenshots

| ONYX Link | Pair with a QR code |
| --- | --- |
| [![ONYX Link with the measured speed in both directions](docs/screenshots/link-onyx.png)](docs/screenshots/link-onyx.png) | [![Dialog with a QR code for pairing](docs/screenshots/pairing-onyx.png)](docs/screenshots/pairing-onyx.png) |

| History | Dark theme | Light theme |
| --- | --- | --- |
| [![History with search and filters](docs/screenshots/history-onyx.png)](docs/screenshots/history-onyx.png) | [![Devices in the Dark theme](docs/screenshots/devices-dark.png)](docs/screenshots/devices-dark.png) | [![Settings in the Light theme](docs/screenshots/settings-light.png)](docs/screenshots/settings-light.png) |

**Android**

| Send to a group | Update a folder | ONYX Link | Devices |
| --- | --- | --- | --- |
| [![Selected folder with a group of two devices as recipients](docs/screenshots/android-send.png)](docs/screenshots/android-send.png) | [![Question about a folder update with the choice of an earlier version](docs/screenshots/android-update.png)](docs/screenshots/android-update.png) | [![Connection test on the phone](docs/screenshots/android-link.png)](docs/screenshots/android-link.png) | [![Paired devices, a group and QR pairing](docs/screenshots/android-devices.png)](docs/screenshots/android-devices.png) |

The pictures show the desktop app on Linux and the Android app in an emulator, with demo devices and demo files. Speeds in them come from a virtual network.

## Download

Get version 1.0.0 from [**GitHub Releases**](https://github.com/NSakONYX/ONYX-Transfer/releases/latest) and compare it with `SHA256SUMS.txt`, as the [installation guide](docs/installation.md#verify-a-download) explains.

| System | Package | Signature |
| --- | --- | --- |
| Windows 10 and 11, x64 | EXE installer | Unsigned. SmartScreen can show a warning. |
| Ubuntu 22.04 or later, Debian 12 or later, x86_64 | DEB | Unsigned |
| Fedora, x86_64 | RPM | Unsigned |
| Other Linux systems with glibc 2.35 or later, x86_64 | AppImage | Unsigned |
| macOS 15 or later, Apple Silicon or Intel | DMG | Ad-hoc signature only. **Not notarized**, so Gatekeeper asks. |
| Android 10 or later, 64-bit ARM | APK | Signed with the release key of the project |

If you have used a **test version of the Android app**, remove it before you install 1.0.0. Its signature was a different one. This deletes its history and pairings, but no received files. [Details](docs/installation.md#install-on-android).

## Get started

1. Install ONYX Transfer on two devices and connect them to the same network.
2. On a computer, open **Devices → Pair with QR code** and scan the code with the phone. For two computers, select **Pair device** beside the other one.
3. Accept the request, enter the eight-digit code and confirm on both sides.
4. Drop files on the window or choose them on the phone, select a device and send.

If the devices do not find each other, use [Connect by IP](docs/usage.md#connect-by-ip) and check the [firewall ports](docs/installation.md#allow-lan-traffic).

## Security

- **Identity.** Every device has its own certificate. Pairing checks both certificates and a one-time code with the OPAQUE protocol, and both users confirm. A QR code contains only public data and never replaces this step. [Pairing protocol](docs/pairing.md).
- **Encryption.** Transfers use TLS 1.3, and both sides prove their identity. Devices that are not paired are refused during the handshake.
- **Consent.** Being paired gives no access to files. Requests for files show nothing about the other device, and speed tests need the permission of the person there.
- **Integrity.** SHA-256 verifies every file before it appears. A folder appears only when all of it has been verified. Resumed transfers check the data that they already have.
- **Private keys** stay on the device. On Android, a key of the Android Keystore encrypts them. On a computer they are in your profile, protected by the permissions of your user account.
- **No telemetry.** The apps contact no server. They talk to devices in private networks only.

ONYX Transfer has not been audited by independent experts. It uses established libraries, rustls and opaque-ke, instead of its own cryptography. The `opaque-ke` version is a [prerelease](docs/pairing.md#dependencies-and-assumptions).

## Architecture

```mermaid
flowchart LR
    subgraph desktop["Desktop: Windows, Linux, macOS"]
        ui["React interface"] <-->|"IPC"| shell["Tauri 2 host"]
        shell <-->|"Loopback API with a token"| backend["Python backend"]
        backend <--> db[("SQLite")]
        backend <-->|"stdin and stdout"| engine["Rust engine"]
    end
    subgraph android["Android"]
        mui["React interface"] <-->|"IPC"| core["Rust core with the same engine"]
        core <--> kotlin["Kotlin: documents, Keystore, service"]
    end
    engine <-->|"TLS 1.3 in the local network"| core
```

All apps contain the same Rust engine for discovery, TLS, transfers, resuming and connection tests. The desktop adds a Python backend for the queue, the history and the settings. The Android app has these parts in Rust and needs neither Python nor a local server. The [architecture notes](docs/architecture.md) describe the protocols, limits and lifecycles.

| Path | Contents |
| --- | --- |
| [`engine/`](engine/) | Transfer engine in Rust |
| [`backend/`](backend/) | Desktop backend in Python with FastAPI and SQLite |
| [`frontend/`](frontend/) | Desktop interface in React and TypeScript, and the Tauri host in [`src-tauri/`](frontend/src-tauri/) |
| [`mobile/`](mobile/) | Android app: Rust core, Tauri host, Kotlin and React |
| [`scripts/`](scripts/) | Builds of the installers with locked dependencies |
| [`docs/`](docs/) | Documentation |

## Build from source

You need Python 3.11 or newer, Node.js 22.12 or newer, a current stable Rust toolchain and the [native prerequisites](docs/building.md) of your system.

```sh
python3 -m venv .venv
.venv/bin/python -m pip install -r backend/requirements.txt
cargo build --locked --manifest-path engine/Cargo.toml
cd frontend
npm ci
npm run tauri -- dev
```

On Windows, use `python`, `.\.venv\Scripts\python.exe` and `npm.cmd` instead. A separate absolute `ONYX_DATA_DIR` keeps development away from your real profile. The [building guide](docs/building.md) explains how to create the installers, and the [Android page](docs/mobile.md#build) how to build and sign the APK.

## Known limitations

- It works in private IPv4 networks. There is no transfer over the internet. Guest networks and access points with client isolation block the connection.
- The desktop packages have no publisher signature, and the macOS packages are not notarized.
- The automated tests use virtual networks, an Android emulator and macOS computers of GitHub Actions. They do not replace tests with your own devices and network.
- Android can end a receiver in the background to save energy, and some makers of phones do so early. Interrupted transfers can be resumed. [What Android allows](docs/mobile.md#receiving-in-the-background).
- A folder update needs the space of a complete copy. Renamed and moved files count as new.
- Folders keep the modification times of files, but no permissions, links or other attributes.
- There is no app for iOS.

## Future development

Development ends with version 1.0.0 for now. Ideas for later are signed Windows and macOS packages, an app for iOS and a recognition of renamed files in folder updates.

## License

No license has been chosen yet. Until then, all rights stay with the author, and the public source code alone is no permission to copy, change or distribute it. Components of others keep their own licenses.
