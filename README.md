# ONYX Transfer

ONYX Transfer is a desktop application for transferring files over a local network. The desktop interface lives in `frontend/`, the FastAPI backend in `backend/`, and the Rust transfer engine in `engine/`.

## Install on Windows

Run the `ONYX Transfer_<version>_x64-setup.exe` installer on Windows 10 or Windows 11 x64. It installs for the current Windows user and adds **ONYX Transfer** to the Start menu. Remove it through **Settings → Apps → Installed apps**.

The application includes its Python runtime, backend and transfer engine. It requires Microsoft Edge WebView2 Runtime. If WebView2 is missing, the installer runs the embedded Microsoft bootstrapper, which needs internet access to download the runtime. Local builds are unsigned, so Windows may display a SmartScreen prompt.

The installed app uses the same profile as development, `%USERPROFILE%\.onyx-transfer` by default, and generates the device identity there on first launch. `ONYX_DATA_DIR` can select an existing profile or an isolated profile by absolute path. Close any other ONYX backend using that profile before launch. The profile and receive directory live outside the installation folder and survive application updates and standard uninstall.

## Build the Windows installer

On Windows x64, install Node.js 22.12 or newer, a current stable Rust MSVC toolchain and Microsoft C++ Build Tools with a Windows SDK. Run the following in 64-bit PowerShell from the checkout:

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\scripts\build-windows.ps1
```

The script downloads and verifies a project-local CPython 3.14.11 build, installs the hash-pinned Python build dependencies, builds the engine in release mode, freezes the backend with PyInstaller onedir and runs Tauri's NSIS build. It uses the npm lockfile and Rust lockfiles. The first build requires internet access for the build dependencies and Windows installer tools.

The script prints the finished installer path and size. The output is under `frontend/src-tauri/target/x86_64-pc-windows-msvc/release/bundle/nsis/`. The staging area and build toolchain are ignored by Git.

## Install on Linux x86_64

The portable AppImage includes WebKitGTK and the ONYX runtime. The DEB and RPM use the distribution's GTK 3 and WebKitGTK 4.1 packages. All three include the Python backend, its interpreter and the Rust engine. They run as a regular desktop user and require glibc 2.35 or later.

Run the AppImage from a directory of your choice.

```sh
chmod +x 'ONYX Transfer_0.1.0_amd64.AppImage'
./'ONYX Transfer_0.1.0_amd64.AppImage'
```

The AppImage uses the host graphics stack. On a minimal Fedora installation with Mesa, install `mesa-libEGL` and `libglvnd-gles` if `libEGL.so.1` or `libGLESv2.so.2` is missing.

If FUSE is unavailable, extract the image in an empty directory and launch its entry point. FUSE 2 packages for systems that use the shared FUSE 2 library include `libfuse2` on Ubuntu 22.04 and Debian 12, `libfuse2t64` on Ubuntu 24.04, and `fuse-libs` on Fedora. See the [AppImage FUSE guide](https://docs.appimage.org/user-guide/troubleshooting/fuse.html).

```sh
image="$(realpath 'ONYX Transfer_0.1.0_amd64.AppImage')"
cd "$(mktemp -d)"
"$image" --appimage-extract
./squashfs-root/AppRun
```

On Ubuntu or Debian with WebKitGTK 4.1 available, install the DEB with APT so it can resolve dependencies. On Ubuntu 22.04 the WebKitGTK packages are in Universe.

```sh
sudo apt install './ONYX Transfer_0.1.0_amd64.deb'
onyx-transfer-desktop
```

On Fedora, install the RPM with DNF.

```sh
sudo dnf install './ONYX Transfer-0.1.0-1.x86_64.rpm'
onyx-transfer-desktop
```

The installed packages also add **ONYX Transfer** to the desktop application menu. Identity, settings, history and partial transfers use the existing `~/.onyx-transfer` profile by default. The default receive directory is `~/ONYX-Received`. Set `ONYX_DATA_DIR` to an absolute path outside the installation or extracted AppImage to use a different backend profile. For an isolated desktop test, also set `HOME` and the XDG data, config and cache directories to temporary paths to isolate the WebView and the default receive directory.

## Build Linux packages

Build release packages on an up-to-date **Ubuntu 22.04 x86_64** base. Its glibc 2.35 is older than Debian 12's glibc 2.36. The locked Tauri dependencies use GTK 3.24 and WebKitGTK 4.1 at version 2.40 or later, available through Jammy updates. A newer build host can raise the minimum glibc or use newer WebKitGTK symbols. Build in the Linux filesystem under WSL2, for example in a checkout under `~/projects/`. [Tauri AppImage compatibility guidance](https://v2.tauri.app/distribute/appimage/), [Ubuntu Jammy WebKitGTK development package](https://packages.ubuntu.com/jammy-updates/libwebkit2gtk-4.1-dev).

Install Node.js 22.12 or newer, npm and a current stable Rust GNU toolchain with the `x86_64-unknown-linux-gnu` target. On Ubuntu 22.04, enable Universe and install the native build dependencies.

```sh
sudo apt update
sudo apt install build-essential pkg-config curl ca-certificates file \
  libgtk-3-dev libwebkit2gtk-4.1-dev libssl-dev libdbus-1-dev patchelf
rustup target add x86_64-unknown-linux-gnu
```

For development on Fedora, install the equivalent native dependencies using Fedora's package names. Use the Ubuntu 22.04 base for release builds intended for older glibc systems. [Fedora WebKitGTK development package](https://packages.fedoraproject.org/pkgs/webkitgtk/webkit2gtk4.1-devel/).

```sh
sudo dnf install gcc gcc-c++ make pkgconf-pkg-config curl ca-certificates file \
  gtk3-devel webkit2gtk4.1-devel openssl-devel dbus-devel patchelf
```

From the repository root, choose the bundle format.

```sh
bash scripts/build-linux.sh            # AppImage
bash scripts/build-linux.sh deb        # DEB
bash scripts/build-linux.sh rpm        # RPM
bash scripts/build-linux.sh all        # AppImage, DEB and RPM
```

The script downloads and verifies project-local CPython 3.14.11, installs the hash-pinned Linux wheels, builds the release engine and freezes the backend with PyInstaller onedir. Tauri builds the locked frontend and desktop binary, then generates the selected packages. The first build needs internet access to obtain dependencies and AppImage tools. The script prints each artifact path and size under `build/linux/tauri-target/x86_64-unknown-linux-gnu/release/bundle/`. The generated packages are unsigned.

## Install on macOS

The packages target **macOS 15 or later**. Use `ONYX Transfer_0.1.0_aarch64.dmg` on Apple Silicon or `ONYX Transfer_0.1.0_x64.dmg` on Intel. Open the DMG in Finder, drag **ONYX Transfer** to **Applications**, eject the image and launch the installed copy. You can also use `~/Applications` for a per-user installation. The app includes the Python runtime, backend and Rust engine.

The GitHub Actions DMGs contain ad-hoc-signed test apps. Gatekeeper can block downloaded copies because they lack a Developer ID signature and notarization. If macOS offers an app-specific **Open Anyway** option in **System Settings → Privacy & Security**, use it only for a test build you trust. If your Mac's policy disallows that option, use a local build or a Developer ID-signed, notarized package. Public distribution requires Developer ID signing and notarization. [Tauri macOS signing guide](https://v2.tauri.app/distribute/sign/macos/).

Allow **ONYX Transfer** to access the local network when macOS prompts on first use of discovery or transfers. You can change the choice under **System Settings → Privacy & Security → Local Network**. The app uses a managed helper for its existing UDP discovery and TCP transfers. macOS associates the prompt with ONYX Transfer. Ad-hoc signing can make macOS remember that choice inconsistently across builds. [Apple local network privacy guidance](https://developer.apple.com/documentation/technotes/tn3179-understanding-local-network-privacy).

The profile defaults to `~/.onyx-transfer` and the receive directory to `~/ONYX-Received`. As on the other platforms, `ONYX_DATA_DIR` can select an existing or temporary profile by absolute path outside the installation. Identity, settings, history and partial transfers remain in the profile when you replace the app.

## Build the macOS DMGs

Install Xcode or its Command Line Tools, Node.js 22.12 or newer with npm, and a current stable Rust toolchain. Build each DMG on a Mac with the matching native CPU and macOS 15 or later. Intel builds also require static OpenSSL libraries to compile the pinned `cryptography` source release because it ships macOS wheels only for Apple Silicon. On Intel, install `openssl@3` through Homebrew or point `OPENSSL_DIR` at a compatible installation containing `lib/libcrypto.a` and `lib/libssl.a`. [Cryptography build prerequisites](https://cryptography.io/en/stable/installation/#building-cryptography-on-macos).

```sh
# Apple Silicon
rustup target add aarch64-apple-darwin
bash scripts/build-macos.sh aarch64-apple-darwin

# Intel
brew install openssl@3
rustup target add x86_64-apple-darwin
bash scripts/build-macos.sh x86_64-apple-darwin
```

Omit the target to build for the current Mac. The script verifies the CPython archive and Python dependency hashes, builds the release engine and creates a PyInstaller onedir helper inside the Tauri app. It verifies the Mach-O architectures and signatures in the mounted DMG. Add `--test` after the target to exercise the packaged backend and receiver with a temporary profile and run the frontend, Rust and selected backend tests. Outputs are under `build/macos/<target>/tauri-target/<target>/release/bundle/dmg/`.

The script defaults to ad-hoc signing. For a build with release credentials, set `APPLE_SIGNING_IDENTITY` to the Developer ID Application identity installed in the local keychain and configure the Tauri notarization credentials. Verify the release's notarization before distribution. [Tauri macOS signing and notarization variables](https://v2.tauri.app/distribute/sign/macos/).

To build without a local Mac, run **Actions → Build macOS DMGs → Run workflow** once the workflow is available in the repository. The `macos-15` and `macos-15-intel` jobs upload one tested DMG per architecture. The workflow performs a loopback smoke test. Verify the Finder launch and local-network prompt on a Mac for LAN use.

## Run the desktop app in development

Install Node.js 22.12 or newer, npm and a current stable Rust toolchain. On Windows x64, use the MSVC Rust toolchain, Microsoft C++ Build Tools with a Windows SDK, and Microsoft Edge WebView2 Runtime. On Ubuntu and Fedora x64, install the compiler and GTK/WebKitGTK 4.1 development dependencies listed in the [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/#linux). On macOS, install the Xcode Command Line Tools.

Install Python 3.11 or newer and prepare the backend environment. From the repository root on Windows PowerShell:

```powershell
python -m venv .venv
.\.venv\Scripts\python.exe -m pip install -r backend/requirements.txt
cargo build --locked --manifest-path engine/Cargo.toml
cd frontend
npm.cmd ci
npm.cmd run tauri -- dev
```

On Linux and macOS, use `python3` to create the environment, `.venv/bin/python` to install dependencies, and `npm` instead of `npm.cmd`.

Tauri starts Vite and the Python backend automatically. Start the receiver from **Devices** or **Transfer**. For development, Tauri looks for Python in the project or backend `.venv` before using the executable on `PATH`. `ONYX_PYTHON` can select an absolute interpreter path and `ONYX_PROJECT_DIR` can select an absolute checkout path. `ONYX_ENGINE_PATH` overrides the debug engine path. The default profile is `~/.onyx-transfer`, and `ONYX_DATA_DIR` can select a separate profile.

## Desktop communication and lifecycle

React uses named Tauri IPC commands. Rust supervises the Python child, verifies its stdout readiness announcement with an authenticated REST request, then subscribes to the existing WebSocket stream. The managed backend binds an OS-assigned port on `127.0.0.1`. Rust supplies a fresh token through `ONYX_API_TOKEN` and uses it for the Bearer header and the WebSocket subprotocol handshake. The token stays outside the WebView. The REST client bypasses proxies and rejects redirects.

The WebSocket client reconnects with bounded backoff. React applies versioned snapshots and clears live data during disconnection. The backend badge and receiver indicator represent separate states.

During normal exit, the backend asks the engine to stop accepting work. If the receiver has a connection or a transfer is in progress, the desktop prompts before interrupting it. Closing the ownership pipe also stops Python if Tauri disappears. The engine already exits when it loses its Python owner's pipe. Tauri waits for cleanup and terminates its own child if the timeout expires.

If startup fails in development, check the selected interpreter, its dependencies, and the profile path. End the other backend normally or select a different profile if the lock is held. Use **Restart backend** after a failed startup or an unexpected exit. A receiver failure can also indicate a missing engine executable or a conflict on TCP 7878 or UDP 7879. The standalone backend remains available with `python -m backend.main` on loopback port 8000.

Development builds can use an absolute `ONYX_BACKEND_EXECUTABLE` for testing the managed backend. The installed application resolves its backend from Tauri's resource directory, then the backend resolves the engine beside its own executable.

## Pair two devices

1. On each device, open **Devices → This device** and select **Export public identity**. Choose a new `.onyxidentity` filename in the native save dialog.
2. Exchange the two public files. On each device, select **Devices → Paired devices → Add device** and choose the other device's file.
3. Independently compare the imported fingerprint against the full fingerprint shown in **This device** on the other device, either in person or through a trusted channel. Enter that independently verified fingerprint and select **Pair device**. Complete this on both devices, because each side checks the other's TLS certificate.
4. To receive files, select **Start receiver** on the receiving device. On the sender, select **Discover**, then **Use for transfer** for the paired device. If a device has multiple discovered addresses, choose one in **Details** or **Transfer**. The receiver must accept each incoming request.
5. To revoke trust, open **Details → Remove trust** and confirm. Trust changes require all local engine jobs to be stopped. Let transfers finish, then use **Stop receiver**. A receiver with an active connection refuses to stop. If you also want to remove the reverse trust entry, repeat on the other device.

An `.onyxidentity` file is a versioned JSON document with `format: "onyx-identity"`, `version: 1`, `name`, a 64-digit SHA-256 `fingerprint`, `certificate_pem`, and `ca_pem`. Import accepts at most 128 KiB. The document contains public certificates only and exchanging it does not establish trust. The trust list is stored in the local profile and survives restart.

Discovery reports the last observed local network addresses during the current backend run. These UDP announcements are unverified, including when a claimed fingerprint matches a local trust entry. A missed scan does not establish that a device is offline.

## Transfer history and settings

**History** shows 50 transfers per page from the local SQLite database. Search matches file names, recorded device names and peer addresses regardless of case. Direction, status and chronological order can be combined with search. Select a filename to see the recorded timestamps, duration, error and SHA-256 checksum when available. The device name comes from the authenticated peer's trust entry at transfer time. Older records with only an address continue to show that address. Removing trust leaves the recorded history intact.

An open History page refreshes after a terminal record is committed or the WebSocket reconnects. It keeps the selected filters and page number and returns to the last available page if the result count shrinks. New matching records can move individual rows between pages as the result set changes.

Use **Settings** to edit the device name, receive directory and maximum concurrent outgoing sessions (1–16). **Browse** opens the system directory picker on Windows and Linux. You can also enter an absolute path. On save, the backend creates missing directories and checks that it can create a temporary file there. **Cancel** discards the draft. Changes to the device name or receive directory apply to a running receiver after **Restart receiver**. A receiver with an active connection refuses to stop. The outgoing session limit applies to subsequent sends. The ONYX, Dark and Light themes take effect immediately and persist locally in the desktop interface. About shows the version from the Tauri configuration.

### History API and live state

The authenticated `GET /api/history` endpoint retains the `items`, `total`, `limit` and `offset` response and the 50-record default. It accepts `limit` from 1 to 200, a nonnegative `offset`, `search` up to 128 characters, `direction=send|receive`, `status=active|completed|failed|interrupted` and `order=desc|asc`. SQLite reads the total and the page in one transaction. The index on `(started_at DESC, id DESC)` preserves a deterministic order for equal timestamps in either direction.

`PUT /api/settings` persists the configuration and reports `server_restart_required`. `POST /api/server/restart` applies pending receiver settings through the same idle check as a normal stop. It returns 202 when the replacement process is accepted. The next state updates report when the receiver is listening.

Live state and the current transfer list retain all active transfers, pending requests and running jobs plus 64 committed terminal transfers and 32 finished jobs. The job limit reserves the most recent finished receiver and discovery entries if present. Terminal database writes retry while the backend is running. During a persistent storage failure, the affected watcher waits for SQLite before consuming further events. Successfully committed terminal records increment `history_revision` in the existing WebSocket state message. SQLite retains the full history across restarts.

### Snapshot measurement

The table shows UTF-8 bytes for the serialized `state_updated` message, including the envelope, using the same synthetic single-file sessions with one finished job per transfer. The measurement excludes WebSocket framing and compression.

| Finished transfers | Previous bytes | Current bytes |
| ---: | ---: | ---: |
| 100 | 88,118 | 45,977 |
| 1,000 | 882,818 | 46,202 |
| 6,000 | 5,317,818 | 46,426 |

In a temporary 6,000-record database, the median deep-page query at offset 5,900 went from 15.6 ms to 4.2 ms across 31 reads after replacing the timestamp-only index. SQLite no longer reports a temporary sort for equal timestamps. The combined name and status filter took about 18 ms on the same dataset.

## Build and check

From `frontend/`:

```sh
npm run typecheck
npm run build
cargo check --locked --manifest-path src-tauri/Cargo.toml
```

Run the managed backend tests from the repository root with `python -m unittest discover -s backend/tests` using the prepared virtual environment. The tests use isolated temporary profiles. The receiver test uses the built engine and is skipped if its executable is missing or the receiver port is already busy.
