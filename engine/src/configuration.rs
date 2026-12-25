//! Receiver settings that can change while the receiver is running.
use std::env;
use std::path::PathBuf;
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};

use serde::Deserialize;

static CURRENT: LazyLock<Mutex<Configuration>> = LazyLock::new(|| {
    Mutex::new(Configuration {
        device_name: env::var("ONYX_DEVICE_NAME")
            .or_else(|_| env::var("COMPUTERNAME"))
            .or_else(|_| env::var("HOSTNAME"))
            .unwrap_or_default(),
        receive_directory: env::var_os("ONYX_RECEIVE_DIRECTORY")
            .map_or_else(|| PathBuf::from("received"), PathBuf::from),
    })
});

#[derive(Clone, Deserialize)]
pub struct Configuration {
    pub device_name: String,
    pub receive_directory: PathBuf,
}

fn lock() -> MutexGuard<'static, Configuration> {
    CURRENT.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn current() -> Configuration {
    lock().clone()
}

pub fn replace(configuration: Configuration) {
    *lock() = configuration;
}
