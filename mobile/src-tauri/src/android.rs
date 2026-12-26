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
use onyx_mobile_core::platform::{
    Activity, Conditions, Export, FolderExport, Node, Notice, Place, Platform, SaveTarget, Saved,
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tauri::ipc::{Channel, InvokeResponseBody};
use tauri::plugin::mobile::{ErrorResponse, PluginInvokeError};
use tauri::plugin::{Builder, PluginHandle, TauriPlugin};
use tauri::{Manager, Wry};
use zeroize::Zeroizing;

use crate::{Background, NetworkInfo, SystemEvent, bridge};

pub const PORTS: Ports = Ports {
    transfer: TRANSFER_PORT,
    responder: RESPONDER_PORT,
    pairing: PAIRING_PORT,
};

const REFUSED: &str = "Android refused this action.";
/// The code of the Kotlin side for something that does not exist any more.
const MISSING: &str = "missing";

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
    /// Android with its version.
    pub system: String,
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
    Shared { documents: Vec<Document>, denied: usize },
    Open { target: String },
    Action { id: String },
}

#[derive(Serialize)]
struct Watch {
    channel: Channel,
}

/// The text that the Kotlin code has written for the user.
fn message(error: PluginInvokeError) -> String {
    match error {
        PluginInvokeError::InvokeRejected(response) => {
            response.message.unwrap_or_else(|| REFUSED.to_owned())
        }
        error => error.to_string(),
    }
}

impl System {
    /// For the core. This works without a window, but not on the main thread.
    fn call<T: DeserializeOwned>(&self, command: &str, payload: impl Serialize) -> io::Result<T> {
        let answer = bridge::call(command, &serde_json::to_string(&payload)?)
            .map_err(io::Error::other)?;
        match answer {
            Ok(result) => Ok(serde_json::from_str(&result)?),
            Err(rejection) => {
                let rejection = serde_json::from_str::<ErrorResponse>(&rejection).ok();
                let missing = rejection
                    .as_ref()
                    .is_some_and(|rejection| rejection.code.as_deref() == Some(MISSING));
                let kind = if missing { io::ErrorKind::NotFound } else { io::ErrorKind::Other };
                let message = rejection.and_then(|rejection| rejection.message);
                Err(io::Error::new(kind, message.unwrap_or_else(|| REFUSED.to_owned())))
            }
        }
    }

    /// For the page. Android shows the answer above its window.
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
                Report::Shared { documents, denied } => SystemEvent::Shared { documents, denied },
                Report::Open { target } => SystemEvent::Open(target),
                Report::Action { id } => SystemEvent::Action(id),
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

    /// Let the user choose a folder. Returns its address and its name.
    async fn choose_folder(&self, send: bool) -> Result<Option<(String, String)>, String> {
        #[derive(Deserialize)]
        struct Folder {
            uri: Option<String>,
            label: Option<String>,
        }
        let folder: Folder = self.ask("pickFolder", json!({ "send": send })).await?;
        let label = folder.label.unwrap_or_else(|| "Selected folder".to_owned());
        Ok(folder.uri.map(|uri| (uri, label)))
    }

    /// Choose where received files are saved.
    pub async fn pick_folder(&self) -> Result<Option<SaveTarget>, String> {
        let folder = self.choose_folder(false).await?;
        Ok(folder.map(|(uri, label)| SaveTarget::Folder { uri, label }))
    }

    /// Choose a folder that is sent.
    pub async fn pick_source_folder(&self) -> Result<Option<(String, String)>, String> {
        self.choose_folder(true).await
    }

    pub async fn open_file(&self, uri: String) -> Result<(), String> {
        self.ask::<Value>("openFile", json!({ "uri": uri })).await.map(drop)
    }

    pub async fn share_files(&self, uris: Vec<String>) -> Result<(), String> {
        self.ask::<Value>("shareFiles", json!({ "uris": uris })).await.map(drop)
    }

    pub async fn show_folder(&self, uri: String) -> Result<(), String> {
        self.ask::<Value>("showFolder", json!({ "uri": uri })).await.map(drop)
    }

    pub async fn background(&self) -> Result<Background, String> {
        self.ask("background", ()).await
    }

    pub async fn network(&self) -> Result<NetworkInfo, String> {
        self.ask("network", ()).await
    }

    pub async fn open_system_settings(&self, page: &str) -> Result<(), String> {
        self.ask::<Value>("openSystemSettings", json!({ "page": page })).await.map(drop)
    }

    pub async fn haptic(&self, kind: &str) {
        let _: Result<Value, _> = self.ask("haptic", json!({ "kind": kind })).await;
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
struct Finished {
    uri: String,
    name: String,
}

impl From<Finished> for Saved {
    fn from(finished: Finished) -> Self {
        Self {
            uri: finished.uri,
            name: finished.name,
        }
    }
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

/// What the Kotlin side needs to find a folder in which something is saved.
fn saving(place: &Place, name: &str) -> Value {
    json!({ "target": place.target, "folder": place.folder, "name": name })
}

fn finishing(place: &Place, uri: &str, name: &str) -> Value {
    json!({ "target": place.target, "folder": place.folder, "name": name, "uri": uri })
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

    fn begin_export(&self, place: &Place, name: &str) -> io::Result<Export> {
        let opened: Opened = self.call("beginExport", saving(place, name))?;
        let file = opened.file();
        Ok(Export {
            uri: opened.uri,
            file,
        })
    }

    fn finish_export(&self, place: &Place, uri: &str, name: &str) -> io::Result<Saved> {
        self.call::<Finished>("finishExport", finishing(place, uri, name)).map(Saved::from)
    }

    fn discard_export(&self, uri: &str) {
        let _: io::Result<Value> = self.call("discardExport", json!({ "uri": uri }));
    }

    fn list_folder(&self, tree: &str, directory: Option<&str>) -> io::Result<Vec<Node>> {
        #[derive(Deserialize)]
        struct Nodes {
            nodes: Vec<Node>,
        }
        self.call::<Nodes>("listFolder", json!({ "tree": tree, "id": directory }))
            .map(|listed| listed.nodes)
    }

    fn open_node(&self, tree: &str, id: &str) -> io::Result<File> {
        self.call::<Opened>("openNode", json!({ "tree": tree, "id": id }))
            .map(|opened| opened.file())
    }

    fn begin_folder(&self, place: &Place, name: &str) -> io::Result<FolderExport> {
        #[derive(Deserialize)]
        struct Begun {
            uri: String,
            path: Option<PathBuf>,
            atomic: bool,
        }
        let begun: Begun = self.call("beginFolder", saving(place, name))?;
        Ok(FolderExport {
            uri: begun.uri,
            path: begun.path,
            atomic: begun.atomic,
        })
    }

    fn add_directory(&self, folder: &str, path: &str) -> io::Result<()> {
        self.call::<Value>("addDirectory", json!({ "folder": folder, "path": path })).map(drop)
    }

    fn add_file(&self, folder: &str, path: &str) -> io::Result<File> {
        self.call::<Opened>("addFile", json!({ "folder": folder, "path": path }))
            .map(|opened| opened.file())
    }

    fn finish_folder(&self, place: &Place, uri: &str, name: &str) -> io::Result<Saved> {
        self.call::<Finished>("finishFolder", finishing(place, uri, name)).map(Saved::from)
    }

    fn discard_folder(&self, uri: &str) {
        let _: io::Result<Value> = self.call("discardFolder", json!({ "uri": uri }));
    }

    fn saved_path(&self, uri: &str) -> Option<PathBuf> {
        tauri::Url::parse(uri).ok().filter(|uri| uri.scheme() == "file")?.to_file_path().ok()
    }

    fn taken_names(&self, place: &Place, names: &[&str]) -> io::Result<Vec<String>> {
        #[derive(Deserialize)]
        struct Taken {
            names: Vec<String>,
        }
        let names = json!({ "target": place.target, "folder": place.folder, "names": names });
        self.call::<Taken>("takenNames", names).map(|taken| taken.names)
    }

    fn conditions(&self) -> Conditions {
        self.call("conditions", ()).unwrap_or_default()
    }

    fn set_activity(&self, activity: Option<&Activity>) {
        if let Err(error) = self.call::<Value>("setActivity", json!({ "content": activity })) {
            eprintln!("The transfer can end when the app is hidden: {error}");
        }
    }

    fn notify(&self, notice: &Notice) {
        let _: io::Result<Value> = self.call(
            "notify",
            json!({
                "key": notice.key,
                "kind": notice.kind,
                "open": notice.open,
                "content": {
                    "title": notice.title,
                    "text": notice.text,
                    "actions": notice.actions,
                },
            }),
        );
    }

    fn withdraw(&self, key: &str) {
        let _: io::Result<Value> = self.call("withdraw", json!({ "key": key }));
    }
}
