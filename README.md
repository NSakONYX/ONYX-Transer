<img src="frontend/src-tauri/icons/icon.png" alt="" width="56" height="56">

# ONYX Transfer

ONYX Transfer is a desktop app for sending files and folders between paired devices on a local network. It uses encrypted connections, lets you approve incoming transfers, and keeps partial transfers and history in a local profile.

## Screenshots

[![Transfer screen in the ONYX theme with a listening receiver and three completed transfers](docs/screenshots/transfer-onyx.png)](docs/screenshots/transfer-onyx.png)

| Devices | History |
| --- | --- |
| [![Devices screen with a paired device and its discovery announcement](docs/screenshots/devices-onyx.png)](docs/screenshots/devices-onyx.png) | [![History screen with search, filters, and three completed transfers](docs/screenshots/history-onyx.png)](docs/screenshots/history-onyx.png) |

| Settings · ONYX | Settings · Dark | Settings · Light |
| --- | --- | --- |
| [![Settings screen with the ONYX theme selected](docs/screenshots/settings-onyx.png)](docs/screenshots/settings-onyx.png) | [![Settings screen with the Dark theme selected](docs/screenshots/settings-dark.png)](docs/screenshots/settings-dark.png) | [![Settings screen with the Light theme selected](docs/screenshots/settings-light.png)](docs/screenshots/settings-light.png) |

Screenshots show the Linux desktop app running in WSL2 with temporary demo profiles and files transferred over loopback. The displayed fingerprints belong to those demo profiles.

## Download

Version 0.10.0-beta is a **public beta** for testing on real computers and networks. Installers, checksums and known limitations are published on [GitHub Releases](https://github.com/NSakONYX/ONYX-Transfer/releases). The packages have no publisher signature, so [check the SHA-256 checksum](docs/installation.md#verify-a-download) before installing. To build an installer from a checkout, see the [packaging guide](docs/building.md).

| Platform | Installer format | Verification |
| --- | --- | --- |
| Windows x64 | EXE | Desktop and backend regression tests run on Windows. Transfers between physical computers are not verified yet. |
| Linux x64 | AppImage, RPM, DEB | Package installation and launch tested in WSL2 on Ubuntu 22.04, Debian 12, and Fedora 44. Native desktop validation is pending. |
| macOS Apple Silicon | DMG | Built by the [macOS workflow](.github/workflows/build-macos.yml) and attached to a release when its checks pass. Not part of 0.10.0-beta. Finder launch and LAN use on a Mac are unverified. |
| macOS Intel | DMG | Same as Apple Silicon. |

## Features

- Discover devices on the LAN or reach them with [Connect by IP](docs/usage.md#connect-by-ip), and pair them with a one-time eight-digit code.
- Send files and whole folders to one or [several devices](docs/usage.md#send-to-several-devices) through the native pickers, drag and drop or **Send with ONYX** in Windows Explorer and Dolphin. The receiver sees every file and its size, and approves a set of files or a folder once.
- Update a folder that was sent before with [Smart Folder Update](docs/usage.md#smart-folder-update). Only new and changed files cross the network, and the earlier version stays untouched.
- Check the connection to a device with [ONYX Link](docs/usage.md#check-a-connection-with-onyx-link): response time, speed in both directions, possible causes of a problem and a report without personal data.
- [Ask a paired device for files](docs/usage.md#ask-for-files). The person there chooses what to send.
- [Accept only some files](docs/usage.md#receive-files) of a set, and [leave out files](docs/usage.md#leave-out-files) such as `node_modules` when you send a folder.
- Run multiple outgoing sessions and queue further transfers with priorities. Pause, resume or cancel them, and resume eligible partial transfers after an interruption.
- Keep favorites, local names and groups of devices. Choose a folder for each device, or let a trusted device send up to a size limit without a question with [Auto-Accept](docs/usage.md#accept-transfers-automatically), which is off by default.
- Choose another folder for a single incoming transfer, and show received files in the file manager.
- Save [presets](docs/usage.md#transfer-presets) of transfers that you repeat, and sort received files into [subfolders](docs/usage.md#sort-received-files-into-subfolders).
- See the stages of a transfer with their times, and compare received files with their original checksums at any time.
- Search, filter, sort and export the local history, send a file again, and see [statistics](docs/usage.md#statistics) that never leave the computer.
- Keep receiving while the window is minimized to the system tray.
- Configure the device name, receive folder, outgoing session limit, optional bandwidth limits, and ONYX, Dark, or Light theme.

ONYX Link, requests for files, the choice of files, left out files, presets, subfolders by device and type, stages and integrity checks are in development and not part of version 0.10.0-beta. Transfers between both versions work as before. Folders and Smart Folder Update need version 0.10.0-beta or later on both devices. Files can still be exchanged with version 0.9.0.

## Installation

The installers bundle the Python backend and Rust transfer engine. Start ONYX Transfer as a regular desktop user after installation.

- **Windows** — run the x64 EXE installer and launch ONYX Transfer from the Start menu. The app uses Microsoft Edge WebView2 Runtime.
- **Linux** — mark the AppImage executable and run it, or install the DEB with APT or the RPM with DNF. Launch installed packages from the application menu or with `onyx-transfer-desktop`.
- **macOS** — choose the DMG for your CPU, open it in Finder, and drag ONYX Transfer into Applications. See the [macOS signing notes](docs/installation.md#install-on-macos) before installing a test build.

The default profile is `~/.onyx-transfer` on Linux and macOS and `%USERPROFILE%\.onyx-transfer` on Windows. See the [installation guide](docs/installation.md) for runtime dependencies, AppImage extraction without FUSE, and profile overrides. If devices cannot find each other, check the [firewall ports](docs/installation.md#allow-lan-traffic). The [usage guide](docs/usage.md) walks through pairing and receiving a file.

## Getting Started

Install Python 3.11 or newer, Node.js 22.12 or newer, npm, and a current stable Rust toolchain. Follow the [native prerequisites and packaging instructions](docs/building.md) for your operating system.

On Linux or macOS, run from the repository root.

```sh
python3 -m venv .venv
.venv/bin/python -m pip install -r backend/requirements.txt
cargo build --locked --manifest-path engine/Cargo.toml
cd frontend
npm ci
npm run tauri -- dev
```

On Windows PowerShell, run from the repository root.

```powershell
python -m venv .venv
.\.venv\Scripts\python.exe -m pip install -r backend/requirements.txt
cargo build --locked --manifest-path engine/Cargo.toml
cd frontend
npm.cmd ci
npm.cmd run tauri -- dev
```

Tauri starts Vite and the local backend. Use a separate absolute `ONYX_DATA_DIR` when you want an isolated development profile.

## Architecture

```mermaid
flowchart TD
    ui["React<br/>Desktop interface"] <-->|"IPC commands and events"| desktop["Tauri<br/>Rust desktop host"]
    desktop <-->|"Authenticated REST and WebSocket on loopback"| backend["FastAPI<br/>Local backend"]
    backend <-->|"Transfer history and settings"| db[("SQLite")]
    backend <-->|"Child process stdin and stdout"| engine["Rust transfer engine"]
    engine <-->|"TLS file transfers"| peer["Paired device"]
    classDef onyx fill:#211a2d,stroke:#8f74c6,color:#f4efff
    class ui,desktop,backend,db,engine onyx
```

Tauri supervises the backend process. FastAPI coordinates transfers and manages local history and settings. The Rust engine handles LAN discovery and sends file data directly to a paired device. See the [architecture notes](docs/architecture.md) for process lifecycle, API behavior, and live state.

## Technology Stack

| Layer | Technologies |
| --- | --- |
| Desktop interface | React, TypeScript, Vite |
| Native desktop host | Tauri 2, Rust |
| Local backend and persistence | Python, FastAPI, Uvicorn, SQLite |
| Transfer engine | Rust, rustls, SHA-256 |
| Distribution | Tauri bundler, PyInstaller onedir, GitHub Actions |

## Project Structure

| Path | Contents |
| --- | --- |
| [`frontend/`](frontend/) | React interface and Vite configuration |
| [`frontend/src-tauri/`](frontend/src-tauri/) | Tauri commands, process supervision, and bundle configuration |
| [`backend/`](backend/) | FastAPI service, profile persistence, and transfer coordination |
| [`engine/`](engine/) | Native discovery, TLS, and resumable transfer code |
| [`mobile/`](mobile/) | [Android app](docs/mobile.md) in development, which uses the same engine |
| [`scripts/`](scripts/) | Installer builds, dependency locks, and packaging checks |
| [`docs/`](docs/) | Installation, development, architecture, and screenshots |
| [`.github/workflows/`](.github/workflows/) | macOS packaging workflow |

## Security

- **Peer identity and TLS.** Interactive pairing verifies a one-time code and both device certificates with OPAQUE. Manual pairing uses exchanged public identities and independently verified SHA-256 fingerprints. The transfer engine uses mutual TLS with the saved certificates. [LAN pairing protocol](docs/pairing.md).
- **Local approval.** Every transfer needs the consent of the receiving user. The only exception is an Auto-Accept rule that this user has set for one paired device. It is bound to the certificate of the device, limited in size and removed together with the trust. [Conditions](docs/architecture.md#automatic-approval).
- **Transfer integrity.** SHA-256 checksums verify received file contents. A folder appears in the receive directory only after all of its files have been verified. Resume also checks the retained data before continuing a partial transfer.
- **Discovery and local API.** UDP discovery announcements report addresses and require separate identity verification. The desktop backend listens on loopback, and Tauri supplies a per-session token for local REST and WebSocket requests.

See the [pairing instructions](docs/usage.md#pair-two-devices) for accepting transfers and revoking trust.

## Roadmap

Proposed priorities ahead of a stable release:

- Verify native installation and cross-platform transfers on physical Windows, Linux and macOS computers.
- Improve in-app guidance when discovery, pairing, or transfer recovery needs user action.
- Sign the installers and notarize the macOS packages.

## License

License selection is pending.
