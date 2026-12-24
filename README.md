# ONYX Transfer

ONYX Transfer is a desktop application for transferring files over a local network. The desktop interface lives in `frontend/`, the FastAPI backend in `backend/`, and the Rust transfer engine in `engine/`.

## Run the desktop app in development

Install Node.js 22.12 or newer, npm and a current stable Rust toolchain. On Windows x64, use the MSVC Rust toolchain, Microsoft C++ Build Tools with a Windows SDK, and Microsoft Edge WebView2 Runtime. On Ubuntu and Fedora x64, install the compiler and GTK/WebKitGTK 4.1 development dependencies listed in the [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/#linux).

Install Python 3.11 or newer and prepare the backend environment. From the repository root on Windows PowerShell:

```powershell
python -m venv .venv
.\.venv\Scripts\python.exe -m pip install -r backend/requirements.txt
cargo build --locked --manifest-path engine/Cargo.toml
cd frontend
npm.cmd ci
npm.cmd run tauri -- dev
```

On Linux, use `python3` to create the environment, `.venv/bin/python` to install dependencies, and `npm` instead of `npm.cmd`.

Tauri starts Vite and the Python backend automatically. The receiver starts only when requested in Transfer. For development, Tauri looks for Python in the project or backend `.venv` before using the executable on `PATH`. `ONYX_PYTHON` can select an absolute interpreter path and `ONYX_PROJECT_DIR` can select an absolute checkout path. `ONYX_ENGINE_PATH` overrides the debug engine path. The default profile is `~/.onyx-transfer`, and `ONYX_DATA_DIR` can select a separate profile.

## Desktop communication and lifecycle

React uses named Tauri IPC commands. Rust supervises the Python child, verifies its stdout readiness announcement with an authenticated REST request, then subscribes to the existing WebSocket stream. The managed backend binds an OS-assigned port on `127.0.0.1`. Rust supplies a fresh token through `ONYX_API_TOKEN` and uses it for the Bearer header and the WebSocket subprotocol handshake. The token stays outside the WebView. The REST client bypasses proxies and rejects redirects.

The WebSocket client reconnects with bounded backoff. React applies versioned snapshots and clears live data during disconnection. The backend badge and receiver indicator represent separate states.

During normal exit, the backend asks the engine to stop accepting work. If the receiver has a connection or a transfer is in progress, the desktop prompts before interrupting it. Closing the ownership pipe also stops Python if Tauri disappears. The engine already exits when it loses its Python owner's pipe. Tauri waits for cleanup and terminates its own child if the timeout expires.

If startup fails, check the selected interpreter, its dependencies, and the profile path. End the other backend normally or select a different profile if the lock is held. Use **Restart backend** after a failed startup or an unexpected exit. A receiver failure can also indicate a missing engine executable or a conflict on TCP 7878 or UDP 7879. The standalone backend remains available with `python -m backend.main` on loopback port 8000.

A future packaged executable can use the same readiness and owner-pipe contract through an absolute `ONYX_BACKEND_EXECUTABLE` path. The current build expects a development checkout unless that executable is supplied.

## Build and check

From `frontend/`:

```sh
npm run typecheck
npm run build
cargo check --locked --manifest-path src-tauri/Cargo.toml
npm run tauri -- build --no-bundle
```

The last command builds the desktop executable. Packaging the Python runtime, the transfer engine, and the installer is a separate stage.

Run the managed backend tests from the repository root with `python -m unittest discover -s backend/tests` using the prepared virtual environment. The tests use isolated temporary profiles. The receiver test uses the built engine and is skipped if its executable is missing or the receiver port is already busy.