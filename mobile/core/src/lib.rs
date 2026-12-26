//! The part of the mobile application that does not depend on the operating system.
//!
//! It connects the transfer engine with the pairing, the trust store, the selected files and
//! the state that the user interface shows. `platform::Platform` describes what the system
//! has to provide.
pub mod app;
pub mod canonical;
pub mod identity;
pub mod network;
pub mod organize;
pub mod pairing;
pub mod platform;
pub mod profile;
pub mod settings;
pub mod statistics;
pub mod storage;
pub mod testing;
pub mod transfer;
pub mod trust;
