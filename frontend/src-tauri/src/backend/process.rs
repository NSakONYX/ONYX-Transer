use std::{
    env,
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::Duration,
};

use reqwest::Client;
use serde::Deserialize;
use tauri::{AppHandle, Manager};
use tokio::{
    io::{self, AsyncBufReadExt, BufReader},
    process::{Child, Command},
    sync::oneshot,
    time,
};

use super::{
    api::{ApiError, BackendApi},
    stream::{self, Update},
};

const STARTUP_TIMEOUT: Duration = Duration::from_secs(25);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(12);

enum RunEnd {
    Stopped,
    Failed(ApiError),
}

struct Launch {
    executable: OsString,
    args: Vec<OsString>,
    directory: PathBuf,
    packaged: bool,
}

impl Launch {
    fn resolve(app: &AppHandle) -> Result<Self, ApiError> {
        if tauri::is_dev() {
            Self::development()
        } else {
            let resources = app.path().resource_dir().map_err(|_| PACKAGED_MISSING)?;
            Self::packaged(&resources)
        }
    }

    fn packaged(resources: &Path) -> Result<Self, ApiError> {
        #[cfg(target_os = "macos")]
        let directory = resources
            .parent()
            .ok_or(PACKAGED_MISSING)?
            .join("Helpers/onyx-backend.app/Contents/MacOS");
        #[cfg(not(target_os = "macos"))]
        let directory = resources.join("runtime/onyx-backend");
        let executable = directory.join(format!("onyx-backend{}", env::consts::EXE_SUFFIX));
        let engine = directory.join(format!("engine{}", env::consts::EXE_SUFFIX));
        if !directory.is_absolute() || !executable.is_file() || !engine.is_file() {
            return Err(PACKAGED_MISSING);
        }
        Ok(Self {
            executable: executable.into_os_string(),
            args: Vec::new(),
            directory,
            packaged: true,
        })
    }

    fn development() -> Result<Self, ApiError> {
        if let Some(executable) = env::var_os("ONYX_BACKEND_EXECUTABLE") {
            let path = PathBuf::from(executable);
            if let Some(parent) = path
                .parent()
                .filter(|_| path.is_absolute() && path.is_file())
            {
                return Ok(Self {
                    executable: path.clone().into_os_string(),
                    args: Vec::new(),
                    directory: parent.to_owned(),
                    packaged: false,
                });
            }
            return Err(ApiError::new(
                "launch_failed",
                "ONYX_BACKEND_EXECUTABLE must name an absolute executable path.",
            ));
        }

        let source_root = env::var_os("ONYX_PROJECT_DIR").map_or_else(
            || Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."),
            PathBuf::from,
        );
        if !source_root.is_absolute() {
            return Err(ApiError::new(
                "launch_failed",
                "ONYX_PROJECT_DIR must be an absolute path.",
            ));
        }
        let directory = source_root
            .canonicalize()
            .ok()
            .filter(|root| root.join("backend/desktop.py").is_file())
            .ok_or(ApiError::new(
                "launch_failed",
                "The backend source was not found. Check ONYX_PROJECT_DIR.",
            ))?;
        let executable = if let Some(executable) = env::var_os("ONYX_PYTHON") {
            let path = Path::new(&executable);
            if !path.is_absolute() || !path.is_file() {
                return Err(ApiError::new(
                    "launch_failed",
                    "ONYX_PYTHON must name an absolute interpreter path.",
                ));
            }
            executable
        } else {
            development_python(&directory)
        };

        Ok(Self {
            executable,
            args: ["-B", "-u", "-m", "backend.desktop"]
                .into_iter()
                .map(OsString::from)
                .collect(),
            directory,
            packaged: false,
        })
    }

    fn command(&self, token: &str) -> Command {
        let mut command = Command::new(&self.executable);
        command
            .args(&self.args)
            .current_dir(&self.directory)
            .env("ONYX_API_TOKEN", token)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        if self.packaged {
            command
                .env_remove("ONYX_ENGINE_PATH")
                .env_remove("PYTHONHOME")
                .env_remove("PYTHONPATH")
                .env_remove("PYTHONINSPECT")
                .env("PYINSTALLER_RESET_ENVIRONMENT", "1");
        }
        #[cfg(windows)]
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        command
    }
}

const PACKAGED_MISSING: ApiError = ApiError::new(
    "launch_failed",
    "The installed backend or transfer engine is missing. Reinstall ONYX Transfer.",
);

fn development_python(root: &Path) -> OsString {
    let relative = if cfg!(windows) {
        ".venv/Scripts/python.exe"
    } else {
        ".venv/bin/python"
    };
    [root.join(relative), root.join("backend").join(relative)]
        .into_iter()
        .find(|path| path.is_file())
        .map_or_else(
            || {
                OsStr::new(if cfg!(windows) {
                    "python.exe"
                } else {
                    "python3"
                })
                .to_owned()
            },
            PathBuf::into_os_string,
        )
}

fn token() -> Result<Arc<str>, ApiError> {
    use std::fmt::Write as _;

    let mut random = [0_u8; 32];
    getrandom::fill(&mut random)
        .map_err(|_| ApiError::new("launch_failed", "Could not create local credentials."))?;
    let mut token = String::with_capacity(random.len() * 2);
    for byte in random {
        let _ = write!(&mut token, "{byte:02x}");
    }
    Ok(token.into())
}

#[derive(Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
enum Announcement {
    DesktopReady { port: u16 },
    DesktopError { code: String },
}

impl Announcement {
    fn endpoint(self) -> Result<u16, ApiError> {
        match self {
            Self::DesktopReady { port } if port != 0 => Ok(port),
            Self::DesktopError { code } if code == "profile_in_use" => Err(ApiError::new(
                "profile_in_use",
                "The data profile is already open in another backend. Close that instance and retry.",
            )),
            Self::DesktopError { code } if code == "bind_failed" => Err(ApiError::new(
                "bind_failed",
                "The backend could not bind a local port.",
            )),
            Self::DesktopError { code } if code == "invalid_data_directory" => Err(ApiError::new(
                "invalid_data_directory",
                "The profile and receive directory must be outside the installation folder.",
            )),
            _ => Err(STARTUP_FAILED),
        }
    }
}

const STARTUP_FAILED: ApiError = ApiError::new(
    "startup_failed",
    "The backend could not initialize. Check the data profile and restart the backend.",
);

async fn read_stdout(reader: impl io::AsyncRead + Unpin, ready: oneshot::Sender<Announcement>) {
    // Limit a candidate protocol line; continue draining arbitrary child output.
    const MAX_LINE: usize = 512;
    let mut reader = BufReader::new(reader);
    let mut line = Vec::with_capacity(MAX_LINE);
    let mut discarding = false;
    let mut ready = Some(ready);
    while let Ok(bytes) = reader.fill_buf().await {
        if bytes.is_empty() {
            break;
        }
        let count = bytes.len();
        for &byte in bytes {
            if ready.is_none() {
                break;
            }
            if byte == b'\n' {
                if !discarding
                    && let Ok(message) = serde_json::from_slice::<Announcement>(&line)
                    && let Some(sender) = ready.take()
                {
                    let _ = sender.send(message);
                }
                line.clear();
                discarding = false;
            } else if line.len() == MAX_LINE {
                discarding = true;
            } else {
                line.push(byte);
            }
        }
        reader.consume(count);
    }
}

async fn connect(
    client: Client,
    token: Arc<str>,
    ready: oneshot::Receiver<Announcement>,
) -> Result<BackendApi, ApiError> {
    let endpoint = ready.await.map_err(|_| STARTUP_FAILED)?.endpoint()?;
    let api = BackendApi::new(client, endpoint, token);
    // The stdout message identifies our child. An authenticated GET verifies it
    // can serve requests. Its result never competes with the WebSocket snapshots.
    api.state().await?;
    Ok(api)
}

async fn run_session(
    child: &mut Child,
    client: Client,
    token: Arc<str>,
    ready: oneshot::Receiver<Announcement>,
    stop: &mut oneshot::Receiver<()>,
    mut on_ready: impl FnMut(BackendApi),
    on_update: impl FnMut(Update),
) -> RunEnd {
    let api = tokio::select! {
        _ = &mut *stop => return RunEnd::Stopped,
        result = time::timeout(STARTUP_TIMEOUT, connect(client, token, ready)) => match result {
            Ok(Ok(api)) => api,
            Ok(Err(error)) => return RunEnd::Failed(error),
            Err(_) => return RunEnd::Failed(ApiError::new("startup_timeout", "The local backend did not become ready in time.")),
        },
    };
    on_ready(api.clone());

    tokio::select! {
        biased;
        _ = stop => RunEnd::Stopped,
        _ = child.wait() => RunEnd::Failed(ApiError::new("process_exited", "The local backend exited. You can restart it.")),
        _ = stream::watch(&api, on_update) => RunEnd::Failed(ApiError::OFFLINE),
    }
}

pub async fn supervise(
    app: &AppHandle,
    client: Client,
    mut stop: oneshot::Receiver<()>,
    on_ready: impl FnMut(BackendApi),
    on_update: impl FnMut(Update),
) -> Result<(), ApiError> {
    let launch = Launch::resolve(app)?;
    let token = token()?;
    let mut child = launch.command(&token).spawn().map_err(|_| {
        ApiError::new(
            "launch_failed",
            if launch.packaged {
                "Could not start the installed backend. Reinstall ONYX Transfer."
            } else {
                "Could not start Python. Check the virtual environment or ONYX_PYTHON."
            },
        )
    })?;
    let stdin = child.stdin.take();
    let (ready_sender, ready_receiver) = oneshot::channel();
    let stdout_task = child
        .stdout
        .take()
        .map(|stdout| tokio::spawn(read_stdout(stdout, ready_sender)));
    let stderr_task = child.stderr.take().map(|mut stderr| {
        // Drain diagnostics continuously. Raw output is never sent to the WebView.
        tokio::spawn(async move {
            let _ = io::copy(&mut stderr, &mut io::sink()).await;
        })
    });

    let end = run_session(
        &mut child,
        client,
        token,
        ready_receiver,
        &mut stop,
        on_ready,
        on_update,
    )
    .await;

    // Closing the write end also signals a child that has yet to finish startup.
    drop(stdin);
    if !matches!(
        time::timeout(SHUTDOWN_TIMEOUT, child.wait()).await,
        Ok(Ok(_))
    ) {
        let _ = child.kill().await;
    }
    for task in [stdout_task, stderr_task].into_iter().flatten() {
        task.abort();
    }

    match end {
        RunEnd::Stopped => Ok(()),
        RunEnd::Failed(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncWriteExt;

    #[cfg(target_os = "macos")]
    #[test]
    fn packaged_launch_uses_the_bundled_helper() {
        let root = env::temp_dir().join(format!("onyx-helper-{}", token().unwrap()));
        let contents = root.join("ONYX Transfer.app/Contents");
        let resources = contents.join("Resources");
        let bundle: serde_json::Value =
            serde_json::from_str(include_str!("../../tauri.macos-bundle.conf.json")).unwrap();
        let helper = bundle["bundle"]["macOS"]["files"]
            .as_object()
            .unwrap()
            .keys()
            .next()
            .unwrap();
        let directory = contents.join(helper).join("Contents/MacOS");
        std::fs::create_dir_all(&resources).unwrap();
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::write(directory.join("onyx-backend"), b"").unwrap();
        let missing_engine = Launch::packaged(&resources).is_err();
        std::fs::write(directory.join("engine"), b"").unwrap();
        let launch = Launch::packaged(&resources);
        std::fs::remove_dir_all(&root).unwrap();

        assert!(missing_engine);
        let launch = launch.unwrap();
        assert_eq!(
            launch.executable,
            directory.join("onyx-backend").into_os_string()
        );
        assert_eq!(launch.directory, directory);
    }

    #[test]
    fn credentials_are_random_and_valid_for_websocket_protocols() {
        let a = token().unwrap();
        let b = token().unwrap();
        assert_ne!(a, b);
        assert_eq!(a.len(), 64);
        assert!(a.bytes().all(|byte| byte.is_ascii_hexdigit()));
        let launch = Launch {
            executable: "python".into(),
            args: vec!["-m".into(), "backend.desktop".into()],
            directory: ".".into(),
            packaged: false,
        };
        let command = launch.command(&a);
        assert!(
            command
                .as_std()
                .get_envs()
                .any(|(key, value)| key == "ONYX_API_TOKEN" && value == Some(OsStr::new(&*a)))
        );
        assert!(
            command
                .as_std()
                .get_args()
                .all(|arg| arg != OsStr::new(&*a))
        );
    }

    #[tokio::test]
    async fn announcements_ignore_noise_and_oversized_lines() {
        let (reader, mut writer) = io::duplex(128);
        let (sender, receiver) = oneshot::channel();
        let task = tokio::spawn(read_stdout(reader, sender));
        writer.write_all(&[b'x'; 700]).await.unwrap();
        writer
            .write_all(b"\nlog line\n{\"event\":\"desktop_ready\",\"port\":49153}\n")
            .await
            .unwrap();
        assert_eq!(receiver.await.unwrap().endpoint().unwrap(), 49153);
        drop(writer);
        task.await.unwrap();
    }

    #[test]
    fn startup_errors_use_only_known_codes() {
        let occupied = Announcement::DesktopError {
            code: "profile_in_use".into(),
        };
        assert_eq!(occupied.endpoint().unwrap_err().code, "profile_in_use");
        let opaque = Announcement::DesktopError {
            code: "data from child".into(),
        };
        assert_eq!(opaque.endpoint(), Err(STARTUP_FAILED));
    }
}
