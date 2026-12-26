//! The ONYX transfer engine.
//!
//! The desktop runs it as the program `engine` and talks to it through its standard
//! streams. The mobile application links this library and describes itself with
//! `host::embed`. Both use the same protocol, security and storage code.
pub mod admission;
pub mod approval;
pub mod bandwidth;
pub mod categories;
pub mod client;
pub mod configuration;
pub mod diagnostics;
pub mod discovery;
pub mod events;
pub mod file_batch;
pub mod file_limits;
pub mod file_requests;
pub mod folder;
pub mod folder_staging;
pub mod folder_transfer;
pub mod folder_update;
pub mod host;
pub mod integrity;
pub mod invitation;
pub mod link;
pub mod local_test;
pub mod pairing;
pub mod progress;
pub mod protocol;
pub mod readiness;
pub mod resume_store;
pub mod resume_transfer;
pub mod server;
pub mod session;
pub mod tcp_info;
pub mod tls;
pub mod transfer;
