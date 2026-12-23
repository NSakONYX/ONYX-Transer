mod server;
mod client;
mod protocol;
mod transfer;
mod progress;

use std::env;

fn main() {
    let args: Vec<String> = env::args().collect();

    if args.len() < 2 {
        println!("Usage:");
        println!("  server");
        println!("  client <address> <filepath>");
        return;
    }

    match args[1].as_str() {
        "server" => {
            if let Err(error) = server::start_server() {
                println!("Server error: {}", error);
            }
        }

        "client" => {
            if args.len() < 4 {
                println!("Please provide address and file path.");
                return;
            }

            if let Err(error) =
                client::start_client(&args[2], &args[3])
            {
                println!("Client error: {}", error);
            }
        }

        _ => println!("Invalid mode."),
    }
}