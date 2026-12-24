# ONYX Transfer

ONYX Transfer is a desktop application for transferring files over a local network. The desktop interface lives in `frontend/`, the FastAPI backend in `backend/`, and the Rust transfer engine in `engine/`.

## Run the desktop app in development

Install Node.js 22.12 or newer, npm and a current stable Rust toolchain. On Windows x64, use the MSVC Rust toolchain, Microsoft C++ Build Tools with a Windows SDK, and Microsoft Edge WebView2 Runtime. On Ubuntu and Fedora x64, install the compiler and GTK/WebKitGTK 4.1 development dependencies listed in the [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/#linux).

From the repository root:

```sh
cd frontend
npm ci
npm run tauri -- dev
```

Tauri starts Vite on loopback and opens the native application window. Installing dependencies requires registry access or a populated local cache. The application uses local assets and system fonts.

The current desktop milestone includes navigation, appearance settings saved in the WebView, and native multi-file selection. The sidebar reports the disconnected state while FastAPI integration is pending. You can try the interface without starting Python or the transfer engine.

## Build and check

From `frontend/`:

```sh
npm run typecheck
npm run build
cargo check --locked --manifest-path src-tauri/Cargo.toml
npm run tauri -- build --no-bundle
```

The last command builds the desktop executable. Installer configuration, backend startup, and token handoff are planned for the integration stage.