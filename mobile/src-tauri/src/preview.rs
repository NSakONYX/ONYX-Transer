//! Lets the user interface run in a window of a computer while it is being developed. The
//! files and the identity are temporary, and the ports are not those of the desktop.
use std::path::PathBuf;
use std::sync::Arc;

use onyx_mobile_core::app::Document;
use onyx_mobile_core::network::Ports;
use onyx_mobile_core::platform::{Platform, SaveTarget};
use onyx_mobile_core::testing::TestPlatform;
use tauri::plugin::{Builder, TauriPlugin};
use tauri::{Manager, Wry};

use crate::{Background, NetworkInfo, SystemEvent};

pub const PORTS: Ports = Ports {
    transfer: 17878,
    responder: 17879,
    pairing: 17881,
};
const UNSUPPORTED: &str = "Only the phone can do this.";

#[derive(Clone)]
pub struct System(PathBuf);

pub fn init() -> TauriPlugin<Wry> {
    Builder::new("system")
        .setup(|app, _| {
            app.manage(System(std::env::temp_dir().join("onyx-mobile-preview")));
            Ok(())
        })
        .build()
}

pub struct Info {
    pub data_directory: PathBuf,
    pub device_name: String,
    pub system: String,
}

impl System {
    pub fn platform(&self) -> Arc<dyn Platform> {
        Arc::new(TestPlatform::new(&self.0.join("downloads")))
    }

    pub fn info(&self) -> Result<Info, String> {
        std::fs::create_dir_all(self.0.join("downloads")).map_err(|error| error.to_string())?;
        Ok(Info {
            data_directory: self.0.clone(),
            device_name: "Preview".to_owned(),
            system: std::env::consts::OS.to_owned(),
        })
    }

    pub fn watch(&self, handle: impl Fn(SystemEvent) + Send + Sync + 'static) {
        handle(SystemEvent::Network);
        handle(SystemEvent::Visible(true));
        handle(SystemEvent::Shared { documents: Vec::new(), denied: 0 });
    }

    pub async fn page_ready(&self) {}

    pub fn set_appearance(&self, _light: bool) {}

    pub async fn pick_files(&self, _media: bool) -> Result<Vec<Document>, String> {
        let path = std::env::current_exe().map_err(|error| error.to_string())?;
        Ok(vec![Document {
            uri: path.to_string_lossy().into_owned(),
            name: "example.bin".to_owned(),
            bytes: path.metadata().ok().map(|properties| properties.len()),
        }])
    }

    pub async fn pick_folder(&self) -> Result<Option<SaveTarget>, String> {
        Err(UNSUPPORTED.to_owned())
    }

    pub async fn pick_source_folder(&self) -> Result<Option<(String, String)>, String> {
        let folder = self.0.join("downloads").to_string_lossy().into_owned();
        Ok(Some((folder, "Example folder".to_owned())))
    }

    pub async fn show_folder(&self, _uri: String) -> Result<(), String> {
        Err(UNSUPPORTED.to_owned())
    }

    pub async fn background(&self) -> Result<Background, String> {
        Ok(Background {
            notifications: true,
            unrestricted: false,
        })
    }

    pub async fn network(&self) -> Result<NetworkInfo, String> {
        Ok(NetworkInfo::default())
    }

    pub async fn open_system_settings(&self, _page: &str) -> Result<(), String> {
        Err(UNSUPPORTED.to_owned())
    }

    pub async fn haptic(&self, _kind: &str) {}

    pub async fn open_file(&self, _uri: String) -> Result<(), String> {
        Err(UNSUPPORTED.to_owned())
    }

    pub async fn share_files(&self, _uris: Vec<String>) -> Result<(), String> {
        Err(UNSUPPORTED.to_owned())
    }

    pub async fn show_saved(&self, _target: SaveTarget) -> Result<(), String> {
        Err(UNSUPPORTED.to_owned())
    }

    pub async fn request_notifications(&self) -> Result<bool, String> {
        Ok(true)
    }
}
