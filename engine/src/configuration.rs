//! Settings that can change while the engine is running.
use std::env;
use std::path::PathBuf;
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};

use serde::Deserialize;

use crate::bandwidth;

static CURRENT: LazyLock<Mutex<Configuration>> = LazyLock::new(|| {
    Mutex::new(Configuration {
        device_name: env::var("ONYX_DEVICE_NAME")
            .or_else(|_| env::var("COMPUTERNAME"))
            .or_else(|_| env::var("HOSTNAME"))
            .unwrap_or_default(),
        receive_directory: env::var_os("ONYX_RECEIVE_DIRECTORY")
            .map_or_else(|| PathBuf::from("received"), PathBuf::from),
        // The first use of the limit reads it from the environment.
        bandwidth_limit: None,
        opposite_limit: None,
    })
});

#[derive(Clone, Deserialize)]
pub struct Configuration {
    pub device_name: String,
    pub receive_directory: PathBuf,
    /// Bytes per second in the direction of this process.
    #[serde(default)]
    pub bandwidth_limit: Option<u64>,
    /// For a process that can also do the opposite, like a speed test. Zero stands for no
    /// limit, and a missing value for the limit above.
    #[serde(default)]
    pub opposite_limit: Option<u64>,
}

fn lock() -> MutexGuard<'static, Configuration> {
    CURRENT.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn current() -> Configuration {
    lock().clone()
}

pub fn replace(configuration: Configuration) {
    // Only the receiver of the desktop gets settings while it runs and does both.
    match configuration.opposite_limit {
        Some(send) => bandwidth::set_limits(Some(send), configuration.bandwidth_limit),
        None => bandwidth::set_limit(configuration.bandwidth_limit),
    }
    *lock() = configuration;
}

/// For a program that sends and receives in one process. The limit in the configuration
/// is the one for receiving.
pub fn replace_with_send_limit(configuration: Configuration, send_limit: Option<u64>) {
    bandwidth::set_limits(send_limit, configuration.bandwidth_limit);
    *lock() = configuration;
}
