//! What the user can change.
use serde::{Deserialize, Serialize};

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
    /// Paired devices can ask to send files. Every request still needs an answer.
    pub incoming_transfers: bool,
    /// Other devices can ask for a pairing.
    pub incoming_pairing: bool,
    /// Announce this device and listen for others.
    pub automatic_discovery: bool,
    pub notifications: bool,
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
        }
    }
}
