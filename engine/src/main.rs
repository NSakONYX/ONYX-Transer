mod admission;
mod bandwidth;
mod configuration;
mod server;
mod client;
mod protocol;
mod transfer;
mod diagnostics;
mod tcp_info;
mod progress;
mod discovery;
mod events;
mod tls;
mod approval;
mod file_batch;
mod file_limits;
mod folder;
mod folder_staging;
mod folder_transfer;
mod folder_update;
mod session;
mod resume_store;
mod resume_transfer;
mod pairing;

use std::env;
use std::io;
use std::process::ExitCode;
use std::sync::mpsc;

use crate::events::{Event, emit};
use crate::transfer::describe;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,

        Err(error) => {
            emit(Event::Error {
                context: "engine",
                message: &describe(&error),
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
    if command == "pair-pake"
        && args.len() == 3
        && matches!(args[2].as_str(), "client" | "server")
    {
        return pairing::run(&args[2]);
    }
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

        "client-folder" if args.len() == 4 => client::send_folder(&args[2], &args[3], false),

        "client-folder-update" if args.len() == 4 => {
            client::send_folder(&args[2], &args[3], true)
        }

        "resume" if args.len() == 4 => client::resume(&args[2], &args[3]),

        "resume-list" => {
            for metadata in &resume_store::Store::open()?.list() {
                let location = &metadata.location;
                let exists = if metadata.folder.is_some() {
                    location.is_dir()
                } else {
                    location.is_file()
                };
                emit(Event::ResumeEntry {
                    metadata,
                    source_available: metadata.address.is_some() && exists,
                });
            }
            Ok(())
        }

        "resume-discard" if args.len() >= 3 => {
            let store = resume_store::Store::open()?;
            for key in &args[2..] {
                let entry = store.wait_for_entry(key)?;
                let metadata = entry.load()?;
                entry.discard(&metadata)?;
            }
            Ok(())
        }

        "resume-clean" => {
            resume_store::Store::open()?.clean();
            Ok(())
        }

        "advertise" if args.len() == 3 && matches!(args[2].as_str(), "0" | "1") => {
            discovery::advertise(server::TCP_PORT, args[2] == "1")
        }

        "discover" => {
            let devices = discovery::discover_devices()?;

            for device in &devices {
                device.emit();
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
