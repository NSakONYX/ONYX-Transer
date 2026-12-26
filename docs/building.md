# Development and packaging

Run commands from the repository root unless a section specifies a different directory. For package installation, see the [installation guide](installation.md).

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

Tauri starts Vite and the Python backend automatically. The receiver starts with the backend. For development, Tauri looks for Python in the project or backend `.venv` before using the executable on `PATH`. `ONYX_PYTHON` can select an absolute interpreter path and `ONYX_PROJECT_DIR` can select an absolute checkout path. `ONYX_ENGINE_PATH` overrides the debug engine path. The default profile is `~/.onyx-transfer`, and `ONYX_DATA_DIR` can select a separate profile.

## Build the Windows installer

On Windows x64, install Node.js 22.12 or newer, a current stable Rust MSVC toolchain and Microsoft C++ Build Tools with a Windows SDK. Run the following in 64-bit PowerShell from the checkout:

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\scripts\build-windows.ps1
```

The script downloads and verifies a project-local CPython 3.14.11 build, installs the hash-pinned Python build dependencies, builds the engine in release mode, freezes the backend with PyInstaller onedir and runs Tauri's NSIS build. It uses the npm lockfile and Rust lockfiles. The first build requires internet access for the build dependencies and Windows installer tools.

The script prints the finished installer path and size. The output is under `frontend/src-tauri/target/x86_64-pc-windows-msvc/release/bundle/nsis/`. The staging area and build toolchain are ignored by Git.

## Build Linux packages

Build release packages on an up-to-date **Ubuntu 22.04 x86_64** base. Its glibc 2.35 is older than Debian 12's glibc 2.36. The locked Tauri dependencies use GTK 3.24 and WebKitGTK 4.1 at version 2.40 or later, available through Jammy updates. A newer build host can raise the minimum glibc or use newer WebKitGTK symbols. Build in the Linux filesystem under WSL2, for example in a checkout under `~/projects/`. [Tauri AppImage compatibility guidance](https://v2.tauri.app/distribute/appimage/), [Ubuntu Jammy WebKitGTK development package](https://packages.ubuntu.com/jammy-updates/libwebkit2gtk-4.1-dev).

Install Node.js 22.12 or newer, npm and a current stable Rust GNU toolchain with the `x86_64-unknown-linux-gnu` target. On Ubuntu 22.04, enable Universe and install the native build dependencies.

```sh
sudo apt update
sudo apt install build-essential pkg-config curl ca-certificates file \
  libgtk-3-dev libwebkit2gtk-4.1-dev libayatana-appindicator3-dev libssl-dev \
  libdbus-1-dev patchelf
rustup target add x86_64-unknown-linux-gnu
```

For development on Fedora, install the equivalent native dependencies using Fedora's package names. Use the Ubuntu 22.04 base for release builds intended for older glibc systems. [Fedora WebKitGTK development package](https://packages.fedoraproject.org/pkgs/webkitgtk/webkit2gtk4.1-devel/).

```sh
sudo dnf install gcc gcc-c++ make pkgconf-pkg-config curl ca-certificates file \
  gtk3-devel webkit2gtk4.1-devel libayatana-appindicator-gtk3-devel openssl-devel \
  dbus-devel patchelf
```

From the repository root, choose the bundle format.

```sh
bash scripts/build-linux.sh            # AppImage
bash scripts/build-linux.sh deb        # DEB
bash scripts/build-linux.sh rpm        # RPM
bash scripts/build-linux.sh all        # AppImage, DEB and RPM
```

The script downloads and verifies project-local CPython 3.14.11, installs the hash-pinned Linux wheels, builds the release engine and freezes the backend with PyInstaller onedir. Tauri builds the locked frontend and desktop binary, then generates the selected packages. The first build needs internet access to obtain dependencies and AppImage tools. The script prints each artifact path and size under `build/linux/tauri-target/x86_64-unknown-linux-gnu/release/bundle/`. The generated packages are unsigned.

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

The script defaults to ad-hoc signing. For a build with release credentials, set `APPLE_SIGNING_IDENTITY` to the Developer ID Application identity installed in the local keychain and configure the Tauri notarization credentials. Verify the release's notarization before distribution. The DMGs of version 1.0.0 are built without them, and their [installation](installation.md#install-on-macos) says so. [Tauri macOS signing and notarization variables](https://v2.tauri.app/distribute/sign/macos/).

To build without a local Mac, run **Actions → Build macOS DMGs → Run workflow**. The `macos-15` and `macos-15-intel` jobs each run a loopback smoke test and upload a DMG on success. Verify the Finder launch and local-network prompt on a Mac for LAN use. [macOS build workflow](../.github/workflows/build-macos.yml).

## Build the Android app

The Android app has its own project in `mobile/`. See [its build and signing instructions](mobile.md#build).

## Build and check

From `frontend/`:

```sh
npm run typecheck
npm run build
cargo check --locked --manifest-path src-tauri/Cargo.toml
```

Run the managed backend tests from the repository root with `python -m unittest discover -s backend/tests` using the prepared virtual environment. The tests use isolated temporary profiles. The receiver test uses the built engine and is skipped if its executable is missing or the receiver port is already busy.
