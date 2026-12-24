mod server;
mod client;
mod protocol;
mod transfer;
mod progress;
mod discovery;
mod events;
mod tls;
mod approval;
mod file_limits;
mod session;
mod resume_store;
mod resume_transfer;

use std::env;
use std::io;
use std::process::ExitCode;
use std::sync::mpsc;

use crate::events::{Event, emit};

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,

        Err(error) => {
            emit(Event::Error {
                context: "engine",
                message: &error.to_string(),
            });

            ExitCode::FAILURE
        }
    }
}

fn run() -> io::Result<()> {
    let args: Vec<String> = env::args().collect();

    if args.len() < 2 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Missing engine command",
        ));
    }

    let command = args[1].as_str();
    let managed = env::var("ONYX_MANAGED_ENGINE").is_ok_and(|value| value == "1");
    let (stop_sender, stop_requests) = mpsc::channel();
    if managed || command == "server" {
        approval::start_reader(stop_sender, managed)?;
    }

    match command {
        "server" => {
            server::start_server(stop_requests)
        }

        "client" => {
            if args.len() < 4 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Missing address or file path",
                ));
            }

            client::start_client(
                &args[2],
                &args[3..],
            )
        }

        "resume" if args.len() == 4 => client::resume(&args[2], &args[3]),

        "resume-list" => {
            for metadata in &resume_store::Store::open()?.list() {
                emit(Event::ResumeEntry {
                    metadata,
                    source_available: metadata.address.is_some() && metadata.location.is_file(),
                });
            }
            Ok(())
        }

        "resume-discard" if args.len() >= 3 => {
            let store = resume_store::Store::open()?;
            for key in &args[2..] {
                let entry = store.entry(key)?;
                let metadata = entry.load()?;
                entry.remove(&metadata)?;
            }
            Ok(())
        }

        "discover" => {
            let devices = discovery::discover_devices()?;

            for device in &devices {
                emit(Event::DeviceFound {
                    name: &device.name,
                    address: &device.address.to_string(),
                    peer_id: &device.peer_id,
                });
            }

            emit(Event::DiscoveryCompleted {
                device_count: devices.len(),
            });

            Ok(())
        }

        _ => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Invalid engine command",
        )),
    }
}
