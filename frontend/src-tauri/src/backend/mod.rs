pub mod api;
pub mod model;
mod process;
mod stream;

use std::sync::{
    Arc, Mutex, MutexGuard,
    atomic::{AtomicBool, Ordering},
};

use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
use tokio::{
    sync::{Mutex as AsyncMutex, oneshot},
    task::JoinHandle,
};

use self::{
    api::{ApiError, BackendApi},
    model::{Snapshot, Status, View},
    stream::Update,
};

use crate::notifications::Notifications;
use crate::tray::{self, Tray};

pub const STATE_EVENT: &str = "backend-state";

struct ChildTask {
    stop: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

#[derive(Default)]
struct Current {
    view: View,
    endpoint: Option<BackendApi>,
}

pub struct Backend {
    http: reqwest::Client,
    current: Mutex<Current>,
    child: AsyncMutex<Option<ChildTask>>,
    closing: AtomicBool,
    exit_allowed: AtomicBool,
}

impl Backend {
    pub fn new() -> Result<Arc<Self>, reqwest::Error> {
        Ok(Arc::new(Self {
            http: api::http_client()?,
            current: Mutex::new(Current::default()),
            child: AsyncMutex::new(None),
            closing: AtomicBool::new(false),
            exit_allowed: AtomicBool::new(false),
        }))
    }

    fn current(&self) -> MutexGuard<'_, Current> {
        self.current
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub fn view(&self) -> View {
        self.current().view.clone()
    }

    pub fn api(&self) -> Result<BackendApi, ApiError> {
        let current = self.current();
        if current.view.status != Status::Connected {
            return Err(ApiError::OFFLINE);
        }
        current.endpoint.clone().ok_or(ApiError::OFFLINE)
    }

    fn publish(
        &self,
        app: &AppHandle,
        status: Status,
        message: Option<&'static str>,
        snapshot: Option<Snapshot>,
    ) {
        let view = {
            let mut current = self.current();
            if matches!(status, Status::Error | Status::Disconnected) {
                current.endpoint = None;
            }
            let view = &mut current.view;
            if view.status == status && view.message == message && view.snapshot == snapshot {
                return;
            }
            if status == Status::Connected && view.status != Status::Connected {
                view.connection += 1;
            }
            view.revision += 1;
            view.status = status;
            view.message = message;
            view.snapshot = snapshot;
            view.clone()
        };
        let _ = app.emit_to("main", STATE_EVENT, &view);
        app.state::<Notifications>().update(app, &view);
        app.state::<Tray>().update(&view);
    }

    pub async fn start(self: &Arc<Self>, app: AppHandle) -> Result<(), ApiError> {
        let mut child = self.child.lock().await;
        if self.closing.load(Ordering::Acquire) {
            return Err(ApiError::new("closing", "The application is closing."));
        }
        if child
            .as_ref()
            .is_some_and(|process| !process.task.is_finished())
            && self.current().view.status != Status::Error
        {
            return Err(ApiError::new(
                "already_running",
                "A backend is already running or starting.",
            ));
        }
        if let Some(process) = child.take() {
            let _ = process.task.await;
        }
        self.publish(&app, Status::Starting, None, None);
        let (stop, stop_signal) = oneshot::channel();
        let backend = Arc::clone(self);
        let task = tokio::spawn(async move {
            let result = process::supervise(
                &app,
                backend.http.clone(),
                stop_signal,
                |api| backend.current().endpoint = Some(api),
                |update| match update {
                    Update::Snapshot(snapshot) => {
                        backend.publish(&app, Status::Connected, None, Some(*snapshot))
                    }
                    Update::Reconnecting => backend.publish(&app, Status::Reconnecting, None, None),
                },
            )
            .await;
            match result {
                Ok(()) => backend.publish(&app, Status::Disconnected, None, None),
                Err(error) => backend.publish(&app, Status::Error, Some(error.message), None),
            }
        });
        *child = Some(ChildTask { stop, task });
        Ok(())
    }

    async fn shut_down(&self, force: bool) -> Result<(), ApiError> {
        let mut child = self.child.lock().await;
        let endpoint = self.current().endpoint.clone();
        if let Some(api) = endpoint {
            let result = api.shutdown(force).await;
            if !force
                && child
                    .as_ref()
                    .is_some_and(|process| !process.task.is_finished())
            {
                result?;
            }
        }
        if let Some(ChildTask { stop, task }) = child.take() {
            let _ = stop.send(());
            let _ = task.await;
        }
        Ok(())
    }

    pub fn can_exit(&self) -> bool {
        self.exit_allowed.load(Ordering::Acquire)
    }

    pub fn request_exit(self: &Arc<Self>, app: AppHandle) {
        if self.closing.swap(true, Ordering::AcqRel) {
            return;
        }

        let backend = Arc::clone(self);
        tauri::async_runtime::spawn(async move {
            if let Err(error) = backend.shut_down(false).await {
                let message = if error.code == "conflict" {
                    "A transfer or receiver connection is active. Closing ONYX Transfer will interrupt it."
                } else {
                    "The local backend could not confirm that it is safe to close. Closing ONYX Transfer may interrupt a transfer."
                };
                if !confirm_exit(&app, message).await {
                    backend.closing.store(false, Ordering::Release);
                    return;
                }
                let _ = backend.shut_down(true).await;
            }
            backend.exit_allowed.store(true, Ordering::Release);
            app.exit(0);
        });
    }
}

async fn confirm_exit(app: &AppHandle, message: &'static str) -> bool {
    let (answer, response) = oneshot::channel();
    let mut dialog = app
        .dialog()
        .message(message)
        .title("Close ONYX Transfer")
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::OkCancelCustom(
            "Stop and close".into(),
            "Keep open".into(),
        ));
    if let Some(window) = app.get_webview_window("main") {
        // The question must not stay behind a hidden window.
        tray::show_window(app);
        dialog = dialog.parent(&window);
    }
    dialog.show(move |confirmed| {
        let _ = answer.send(confirmed);
    });
    response.await.unwrap_or(false)
}
