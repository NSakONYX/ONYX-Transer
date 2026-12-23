mod server;
mod client;
mod protocol;
mod transfer;
mod progress;
mod discovery;
mod events;
mod tls;
mod approval;

use std::env;
use std::io;
use std::process::ExitCode;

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

    match args[1].as_str() {
        "server" => {
            server::start_server()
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