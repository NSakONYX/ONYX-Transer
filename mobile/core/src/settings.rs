//! What the user can change.
use serde::{Deserialize, Serialize};

use crate::organize::Organize;
use crate::platform::SaveTarget;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Theme {
    #[default]
    Onyx,
    Dark,
    Light,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub device_name: String,
    pub theme: Theme,
    pub save_target: SaveTarget,
    /// Paired devices can ask to send files.
    pub incoming_transfers: bool,
    /// Other devices can ask for a pairing.
    pub incoming_pairing: bool,
    /// Announce this device and listen for others.
    pub automatic_discovery: bool,
    pub notifications: bool,
    /// Receive files while the application is hidden. The user starts and stops this.
    pub keep_receiver: bool,
    /// Bytes per second. Nothing means that there is no limit.
    pub send_limit: Option<u64>,
    pub receive_limit: Option<u64>,
    /// Subfolders for received files.
    pub organize: Organize,
}

impl Settings {
    /// A slower transfer would run into the timeouts of the protocol.
    pub const MIN_LIMIT: u64 = 64 * 1024;

    pub fn check(&self) -> Result<(), &'static str> {
        let limits = [self.send_limit, self.receive_limit];
        if limits.into_iter().flatten().any(|limit| limit < Self::MIN_LIMIT) {
            return Err("A speed limit must be at least 64 KiB per second.");
        }
        if self.organize == Organize::Off {
            return Err("This choice is only for single devices.");
        }
        Ok(())
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            device_name: String::new(),
            theme: Theme::default(),
            save_target: SaveTarget::default(),
            incoming_transfers: true,
            incoming_pairing: true,
            automatic_discovery: true,
            notifications: true,
            keep_receiver: false,
            send_limit: None,
            receive_limit: None,
            organize: Organize::None,
        }
    }
}
