mod server;

fn main() {
    if let Err(error) = server::start_server() {
        println!("Server error: {}", error);
    }
}