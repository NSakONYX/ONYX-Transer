//! The functions of Android, which `SystemPlugin.kt` implements.
use std::fs::File;
use std::io;
use std::os::fd::{FromRawFd, RawFd};
use std::path::PathBuf;
use std::sync::Arc;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use onyx_mobile_core::app::Document;
use onyx_mobile_core::network::{PAIRING_PORT, Ports, RESPONDER_PORT, TRANSFER_PORT};
use onyx_mobile_core::platform::{Activity, Export, Platform, SaveTarget, Saved};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tauri::ipc::{Channel, InvokeResponseBody};
use tauri::plugin::mobile::PluginInvokeError;
use tauri::plugin::{Builder, PluginHandle, TauriPlugin};
use tauri::{Manager, Wry};
use zeroize::Zeroizing;

use crate::SystemEvent;

pub const PORTS: Ports = Ports {
    transfer: TRANSFER_PORT,
    responder: RESPONDER_PORT,
    pairing: PAIRING_PORT,
};

#[derive(Clone)]
pub struct System(PluginHandle<Wry>);

pub fn init() -> TauriPlugin<Wry> {
    Builder::new("system")
        .setup(|app, api| {
            let handle = api.register_android_plugin("app.onyxtransfer.mobile", "SystemPlugin")?;
            app.manage(System(handle));
            Ok(())
        })
        .build()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Info {
    pub data_directory: PathBuf,
    pub device_name: String,
}

#[derive(Deserialize)]
struct Documents {
    documents: Vec<Document>,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Report {
    Network,
    Visible { visible: bool },
    Shared { documents: Vec<Document> },
}

#[derive(Serialize)]
struct Watch {
    channel: Channel,
}

/// The text that the Kotlin code has written for the user.
fn message(error: PluginInvokeError) -> String {
    match error {
        PluginInvokeError::InvokeRejected(response) => {
            response.message.unwrap_or_else(|| "Android refused this action.".to_owned())
        }
        error => error.to_string(),
    }
}

impl System {
    fn call<T: DeserializeOwned>(&self, command: &str, payload: impl Serialize) -> io::Result<T> {
        self.0
            .run_mobile_plugin(command, payload)
            .map_err(|error| io::Error::other(message(error)))
    }

    async fn ask<T: DeserializeOwned>(
        &self,
        command: &str,
        payload: impl Serialize,
    ) -> Result<T, String> {
        self.0.run_mobile_plugin_async(command, payload).await.map_err(message)
    }

    pub fn platform(&self) -> Arc<dyn Platform> {
        Arc::new(self.clone())
    }

    pub fn info(&self) -> Result<Info, String> {
        self.call("info", ()).map_err(|error| error.to_string())
    }

    /// Report what happens in the system from now on, and what has just happened.
    pub fn watch(&self, handle: impl Fn(SystemEvent) + Send + Sync + 'static) {
        let channel = Channel::new(move |body| {
            let InvokeResponseBody::Json(report) = body else {
                return Ok(());
            };
            handle(match serde_json::from_str(&report)? {
                Report::Network => SystemEvent::Network,
                Report::Visible { visible } => SystemEvent::Visible(visible),
                Report::Shared { documents } => SystemEvent::Shared(documents),
            });
            Ok(())
        });
        if let Err(error) = self.call::<Value>("watch", Watch { channel }) {
            eprintln!("Android does not report changes: {error}");
        }
    }

    pub async fn page_ready(&self) {
        let _: Result<Value, _> = self.ask("pageReady", ()).await;
    }

    pub fn set_appearance(&self, light: bool) {
        let _: io::Result<Value> = self.call("setAppearance", json!({ "light": light }));
    }

    pub async fn pick_files(&self, media: bool) -> Result<Vec<Document>, String> {
        let picked: Documents = self.ask("pickFiles", json!({ "media": media })).await?;
        Ok(picked.documents)
    }

    pub async fn pick_folder(&self) -> Result<Option<SaveTarget>, String> {
        #[derive(Deserialize)]
        struct Folder {
            uri: Option<String>,
            label: Option<String>,
        }
        let folder: Folder = self.ask("pickFolder", ()).await?;
        Ok(folder.uri.map(|uri| SaveTarget::Folder {
            uri,
            label: folder.label.unwrap_or_else(|| "Selected folder".to_owned()),
        }))
    }

    pub async fn open_file(&self, uri: String) -> Result<(), String> {
        self.ask::<Value>("openFile", json!({ "uri": uri })).await.map(drop)
    }

    pub async fn share_files(&self, uris: Vec<String>) -> Result<(), String> {
        self.ask::<Value>("shareFiles", json!({ "uris": uris })).await.map(drop)
    }

    pub async fn show_saved(&self, target: SaveTarget) -> Result<(), String> {
        self.ask::<Value>("showSaved", json!({ "target": target })).await.map(drop)
    }

    pub async fn request_notifications(&self) -> Result<bool, String> {
        #[derive(Deserialize)]
        struct Permission {
            granted: bool,
        }
        let permission: Permission = self.ask("requestNotifications", ()).await?;
        Ok(permission.granted)
    }
}

#[derive(Deserialize)]
struct Sealed {
    data: String,
}

#[derive(Deserialize)]
struct Opened {
    #[serde(default)]
    uri: String,
    descriptor: RawFd,
}

impl Opened {
    fn file(&self) -> File {
        // SAFETY: Android has given up this descriptor, and nothing else uses it.
        unsafe { File::from_raw_fd(self.descriptor) }
    }
}

fn decode(data: &str) -> io::Result<Vec<u8>> {
    STANDARD.decode(data).map_err(io::Error::other)
}

impl Platform for System {
    fn seal(&self, secret: &[u8]) -> io::Result<Vec<u8>> {
        let sealed: Sealed = self.call("seal", json!({ "data": STANDARD.encode(secret) }))?;
        decode(&sealed.data)
    }

    fn unseal(&self, sealed: &[u8]) -> io::Result<Zeroizing<Vec<u8>>> {
        let secret: Sealed = self.call("unseal", json!({ "data": STANDARD.encode(sealed) }))?;
        let data = Zeroizing::new(secret.data);
        decode(&data).map(Zeroizing::new)
    }

    fn open_document(&self, uri: &str) -> io::Result<File> {
        self.call::<Opened>("openDocument", json!({ "uri": uri })).map(|opened| opened.file())
    }

    fn release_document(&self, uri: &str) {
        let _: io::Result<Value> = self.call("releaseDocument", json!({ "uri": uri }));
    }

    fn begin_export(&self, target: &SaveTarget, name: &str) -> io::Result<Export> {
        let opened: Opened =
            self.call("beginExport", json!({ "target": target, "name": name }))?;
        let file = opened.file();
        Ok(Export {
            uri: opened.uri,
            file,
        })
    }

    fn finish_export(&self, target: &SaveTarget, uri: &str, name: &str) -> io::Result<Saved> {
        #[derive(Deserialize)]
        struct Finished {
            uri: String,
            name: String,
        }
        let saved: Finished = self
            .call("finishExport", json!({ "target": target, "uri": uri, "name": name }))?;
        Ok(Saved {
            uri: saved.uri,
            name: saved.name,
        })
    }

    fn discard_export(&self, uri: &str) {
        let _: io::Result<Value> = self.call("discardExport", json!({ "uri": uri }));
    }

    fn set_activity(&self, activity: Option<&Activity>) {
        let content = activity.map(|activity| {
            json!({
                "title": activity.title,
                "text": activity.text,
                "percent": activity.percent,
            })
        });
        if let Err(error) = self.call::<Value>("setActivity", json!({ "content": content })) {
            eprintln!("The transfer can end when the app is hidden: {error}");
        }
    }

    fn notify(&self, title: &str, text: &str) {
        let _: io::Result<Value> = self.call("notify", json!({ "title": title, "text": text }));
    }
}
