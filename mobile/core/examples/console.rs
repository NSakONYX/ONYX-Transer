//! A phone without a screen, for tests against other devices.
//!
//! It takes one JSON command per line and answers each with one line. Files that it receives
//! appear in the directory `downloads` of its data directory.
use std::io::{self, BufRead, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use onyx_engine::folder::exclusions::Rules;
use onyx_mobile_core::app::{Config, Core, Document};
use onyx_mobile_core::network::Ports;
use onyx_mobile_core::testing::TestPlatform;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
#[serde(tag = "command", rename_all = "snake_case")]
enum Command {
    State,
    History,
    Connect { address: String },
    Pair { fingerprint: String },
    PairWithInvitation { text: String },
    PairingAction { id: String, action: String, code: Option<String> },
    PairingCode { id: String },
    Send {
        fingerprint: String,
        #[serde(default)]
        files: Vec<PathBuf>,
        folder: Option<PathBuf>,
        #[serde(default)]
        update: bool,
        #[serde(default)]
        exclusions: Rules,
        /// Answers this request for files.
        request: Option<String>,
    },
    Pause { id: String },
    Resume { id: String },
    Cancel { id: String },
    Answer { id: u64, accept: bool, files: Option<Vec<u32>>, base: Option<usize> },
    CheckLink { fingerprint: String, #[serde(default)] test: bool },
    CancelLink,
    AnswerLink { id: String, accept: bool },
    LinkReport { fingerprint: String, #[serde(default)] json: bool },
    RequestFiles { fingerprint: String, #[serde(default)] text: String },
    CancelRequest { id: String },
    DeclineRequest { id: String },
    Verify { id: String },
    RemoveDevice { fingerprint: String },
    Settings { settings: Value },
    Profile { fingerprint: String, profile: Value },
    Statistics,
    Foreground { visible: bool },
}

fn run(core: &Core, command: Command) -> Result<Value, String> {
    let done = |result: Result<(), String>| result.map(|()| Value::Null);
    match command {
        Command::State => Ok(json!(core.snapshot())),
        Command::History => Ok(json!(core.history())),
        Command::Connect { address } => done(core.connect(&address)),
        Command::Pair { fingerprint } => done(core.pair(&fingerprint)),
        Command::PairWithInvitation { text } => done(core.pair_with_invitation(&text)),
        Command::PairingAction { id, action, code } => {
            done(core.answer_pairing(&id, &action, code.as_deref()))
        }
        Command::PairingCode { id } => core.pairing_code(&id).map(Value::from),
        Command::Send { fingerprint, files, folder, update, exclusions, request } => {
            let name = |path: &PathBuf| {
                path.file_name().unwrap_or_default().to_string_lossy().into_owned()
            };
            core.set_exclusions(exclusions)?;
            if let Some(folder) = folder {
                core.add_folder(&folder.to_string_lossy(), &name(&folder))?;
                let reading = || {
                    let selection = core.snapshot().selection;
                    selection.iter().any(|item| {
                        item.folder.as_ref().is_some_and(|folder| folder.reading)
                    })
                };
                while reading() {
                    thread::sleep(Duration::from_millis(20));
                }
            }
            core.add_files(
                files
                    .into_iter()
                    .map(|path| Document {
                        name: name(&path),
                        uri: path.to_string_lossy().into_owned(),
                        bytes: None,
                    })
                    .collect(),
            );
            let sent = match request {
                Some(request) => core.answer_file_request(&request, update),
                None => core.send(&[fingerprint], update),
            };
            sent.map(|ids| json!(ids[0]))
        }
        Command::Pause { id } => {
            core.pause(&id);
            Ok(Value::Null)
        }
        Command::Resume { id } => done(core.resume(&id)),
        Command::Cancel { id } => {
            core.cancel(&id);
            Ok(Value::Null)
        }
        Command::Answer { id, accept, files, base } => {
            done(core.answer(id, accept, files, base))
        }
        Command::CheckLink { fingerprint, test } => done(core.check_link(&fingerprint, test)),
        Command::CancelLink => {
            core.cancel_link_check();
            Ok(Value::Null)
        }
        Command::AnswerLink { id, accept } => done(core.answer_link_request(&id, accept)),
        Command::LinkReport { fingerprint, json } => {
            core.save_link_report(&fingerprint, json, true).map(|saved| json!(saved))
        }
        Command::RequestFiles { fingerprint, text } => {
            done(core.request_files(&fingerprint, &text))
        }
        Command::CancelRequest { id } => done(core.cancel_file_request(&id)),
        Command::DeclineRequest { id } => done(core.decline_file_request(&id)),
        Command::Verify { id } => done(core.verify(&id)),
        Command::RemoveDevice { fingerprint } => done(core.remove_device(&fingerprint)),
        Command::Settings { settings } => {
            let settings = serde_json::from_value(settings).map_err(|error| error.to_string())?;
            done(core.update_settings(settings))
        }
        Command::Profile { fingerprint, profile } => {
            let profile = serde_json::from_value(profile).map_err(|error| error.to_string())?;
            done(core.update_profile(&fingerprint, profile))
        }
        Command::Statistics => Ok(json!(core.statistics(&[]))),
        Command::Foreground { visible } => {
            core.set_foreground(visible);
            Ok(Value::Null)
        }
    }
}

fn main() -> io::Result<()> {
    let data = std::env::args_os().nth(1).map(PathBuf::from).ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidInput, "usage: console <data directory>")
    })?;
    let downloads = data.join("downloads");
    std::fs::create_dir_all(&downloads)?;
    let core = Core::open(
        Config {
            data,
            device_name: "Test phone".to_owned(),
            app_version: env!("CARGO_PKG_VERSION").to_owned(),
            system: std::env::consts::OS.to_owned(),
            local: Ports::default(),
            remote: Ports::default(),
        },
        Arc::new(TestPlatform::new(&downloads)),
    )?;
    let mut output = io::stdout().lock();
    for line in io::stdin().lock().lines() {
        let answer = serde_json::from_str(&line?)
            .map_err(|error| error.to_string())
            .and_then(|command| run(&core, command));
        let answer = match answer {
            Ok(result) => json!({ "result": result }),
            Err(error) => json!({ "error": error }),
        };
        writeln!(output, "{answer}")?;
        output.flush()?;
    }
    Ok(())
}
