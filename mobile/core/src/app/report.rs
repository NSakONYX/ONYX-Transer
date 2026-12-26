//! What is known about the connection to a device, as a text or as JSON for whoever helps the
//! user.
//!
//! A report never contains keys, certificates or pairing codes, because none of its sources
//! has them. Names, addresses, identities and paths are left out unless the user wants them.
use std::fmt::Write as _;
use std::io::Write as _;
use std::net::{IpAddr, SocketAddr};

use onyx_engine::folder_staging::available_bytes;
use serde::Serialize;
use serde_json::{Map, Value, json};

use super::{Core, State};
use crate::network::now;
use crate::platform::{Place, Saved};
use crate::transfer::Status;

const MAX_ERRORS: usize = 10;

/// A report that other applications can open.
#[derive(Debug, Serialize)]
pub struct SavedReport {
    pub uri: String,
    pub name: String,
}

/// Values in the order in which a person reads them.
type Fields = Vec<(&'static str, Field)>;

enum Field {
    Value(Value),
    Group(Fields),
}

impl<T: Into<Value>> From<T> for Field {
    fn from(value: T) -> Self {
        Self::Value(value.into())
    }
}

impl Core {
    /// Save a report about the connection to a device where received files are saved.
    pub fn save_link_report(
        &self,
        fingerprint: &str,
        as_json: bool,
        anonymous: bool,
    ) -> Result<SavedReport, String> {
        let (fields, target) = {
            let free = available_bytes(&self.0.inbox);
            let state = self.0.state();
            if !state.is_paired(fingerprint) {
                return Err("This device is not paired any more.".to_owned());
            }
            let config = &self.0.config;
            let own = [("app", config.app_version.as_str()), ("system", config.system.as_str())];
            (collect(&state, fingerprint, own, free, anonymous), state.settings.save_target.clone())
        };
        let text = if as_json {
            serde_json::to_string_pretty(&to_json(fields)).map_err(|error| error.to_string())?
        } else {
            to_text(&fields)
        };
        let day = now().chars().take(10).collect::<String>();
        let extension = if as_json { "json" } else { "txt" };
        let name = format!("onyx-link-report-{day}.{extension}");
        let place = Place { target, folder: String::new() };
        let platform = &self.0.platform;
        let saved = (|| {
            let mut export = platform.begin_export(&place, &name)?;
            export
                .file
                .write_all(text.as_bytes())
                .and_then(|()| export.file.sync_all())
                .and_then(|()| {
                    drop(export.file);
                    platform.finish_export(&place, &export.uri, &name)
                })
                .inspect_err(|_| platform.discard_export(&export.uri))
        })();
        let Saved { uri, name } =
            saved.map_err(|error: std::io::Error| format!("The report could not be saved: {error}"))?;
        Ok(SavedReport { uri, name })
    }
}

fn collect(
    state: &State,
    fingerprint: &str,
    own: [(&'static str, &str); 2],
    free: Option<u64>,
    anonymous: bool,
) -> Fields {
    let device = state.device_views().into_iter().find(|device| device.fingerprint == fingerprint);
    let names: Vec<_> = device
        .iter()
        .flat_map(|device| [device.name.clone(), device.device_name.clone()])
        .chain([state.settings.device_name.clone()])
        .collect();
    let text = |value: &str| if anonymous { cleaned(value, &names) } else { value.to_owned() };
    let empty = Value::Null;
    let result = state.link.results.iter().find(|result| result.peer_id == fingerprint);
    let report = result.map_or(&empty, |result| &result.report);
    let remote = &report["remote"];
    let speed = result.and_then(|result| result.speed.as_ref()).unwrap_or(&empty);
    let local = state.link.local.as_ref().and_then(|local| local.report.as_ref()).unwrap_or(&empty);
    // A missing limit only means that there is none if the device has told its limits.
    let limit = |value: &Value| match value {
        Value::Null if !remote.is_null() => "unlimited".into(),
        value => value.clone(),
    };
    let own_limit = |value: Option<u64>| value.map_or_else(|| "unlimited".into(), Value::from);
    let measurement = |value: &Value| {
        let mut value = value.clone();
        if let Some(value) = value.as_object_mut() {
            value.remove("samples");
        }
        value
    };

    let mut this_device: Fields = own.map(|(key, value)| (key, value.into())).into();
    this_device.extend([
        ("receiver_running", state.receiver.running.into()),
        ("receiver_error", state.receiver.error.as_deref().map(text).into()),
        ("receives_files", state.settings.incoming_transfers.into()),
        ("keeps_receiver_available", state.settings.keep_receiver.into()),
        ("has_local_network", (!state.own_addresses.is_empty()).into()),
        ("send_limit_bps", own_limit(state.settings.send_limit).into()),
        ("receive_limit_bps", own_limit(state.settings.receive_limit).into()),
        ("discovery", state.settings.automatic_discovery.into()),
        ("free_bytes", free.into()),
    ]);
    let mut other_device: Fields = vec![
        ("app", remote["app"].clone().into()),
        ("platform", remote["platform"].clone().into()),
        ("protocols", remote["protocols"].clone().into()),
        ("send_limit_bps", limit(&remote["send_limit"]).into()),
        ("receive_limit_bps", limit(&remote["receive_limit"]).into()),
        ("discovered", device.as_ref().is_some_and(|device| device.online).into()),
        ("receiver_available", device.as_ref().is_some_and(|device| device.receiver_available).into()),
        ("last_contact", device.as_ref().and_then(|device| device.last_contact.clone()).into()),
    ];
    if !anonymous {
        this_device.push(("name", state.settings.device_name.clone().into()));
        this_device.push(("address", report["local_address"].clone().into()));
        if let Some(device) = &device {
            other_device.push(("name", device.name.clone().into()));
            other_device.push(("address", device.address.clone().into()));
            other_device.push(("identity", device.fingerprint.clone().into()));
        }
    }
    let problem = match report["problem"]["message"].as_str() {
        Some(message) => json!({ "code": report["problem"]["code"], "message": text(message) }),
        None => Value::Null,
    };
    let errors = state
        .transfers
        .iter()
        .chain(&state.history)
        .filter(|transfer| transfer.peer_id == fingerprint)
        .filter(|transfer| {
            matches!(transfer.status, Status::Failed | Status::Interrupted | Status::Unsaved)
        })
        .filter_map(|transfer| {
            Some(json!({
                "at": transfer.finished_at.as_ref().unwrap_or(&transfer.created_at),
                "message": text(transfer.message.as_deref()?),
            }))
        })
        .take(MAX_ERRORS)
        .collect::<Vec<_>>();
    let speed_test = if speed.is_null() {
        Value::Null.into()
    } else {
        Field::Group(vec![
            ("scope", "Encrypted ONYX Transfer connection without storage".into()),
            ("tested_at", speed["tested_at"].clone().into()),
            ("latency", speed["latency"].clone().into()),
            ("upload", measurement(&speed["upload"]).into()),
            ("download", measurement(&speed["download"]).into()),
        ])
    };
    let mut local = local.clone();
    if let Some(local) = local.as_object_mut() {
        local.remove("stage");
    }
    vec![
        ("format", "onyx-link-report".into()),
        ("version", 1.into()),
        ("created_at", now().into()),
        ("anonymous", anonymous.into()),
        ("this_device", Field::Group(this_device)),
        ("other_device", Field::Group(other_device)),
        (
            "connection",
            Field::Group(vec![
                ("checked_at", result.map(|result| result.checked_at.clone()).into()),
                ("negotiated_protocol", report["negotiated"].clone().into()),
                ("connect_ms", report["connect_ms"].clone().into()),
                ("latency", report["latency"].clone().into()),
                ("problem", problem.into()),
            ]),
        ),
        ("speed_test", speed_test),
        ("local_test", local.into()),
        ("recent_errors", errors.into()),
    ]
}

fn to_json(fields: Fields) -> Value {
    let fields = fields.into_iter().map(|(key, field)| {
        let value = match field {
            Field::Value(value) => value,
            Field::Group(fields) => to_json(fields),
        };
        (key.to_owned(), value)
    });
    Value::Object(fields.collect::<Map<_, _>>())
}

fn to_text(fields: &Fields) -> String {
    let mut text = "ONYX Transfer connection report\n\n".to_owned();
    write_fields(&mut text, fields, 0);
    text
}

fn write_fields(text: &mut String, fields: &Fields, depth: usize) {
    for (key, field) in fields {
        match field {
            Field::Value(value) => write_value(text, key, value, depth),
            Field::Group(fields) => {
                let _ = writeln!(text, "\n{}", label(key));
                write_fields(text, fields, depth + 1);
            }
        }
    }
}

fn label(key: &str) -> String {
    let words = key.trim_end_matches("_bps").replace('_', " ");
    let mut characters = words.chars();
    characters.next().map_or(String::new(), |first| {
        first.to_uppercase().chain(characters).collect()
    })
}

fn write_value(text: &mut String, key: &str, value: &Value, depth: usize) {
    let indent = "  ".repeat(depth);
    if depth == 0 && matches!(key, "speed_test" | "local_test" | "recent_errors") {
        text.push('\n');
    }
    let label = label(key);
    let speed = |bytes: f64| format!("{:.1} Mbit/s ({:.1} MB/s)", bytes * 8.0 / 1e6, bytes / 1e6);
    let shown = match value {
        Value::Null => match key {
            "problem" | "receiver_error" => "none",
            "speed_test" | "local_test" | "upload" | "download" => "not measured",
            _ => "not known",
        }
        .to_owned(),
        Value::Bool(value) => if *value { "yes" } else { "no" }.to_owned(),
        Value::Number(number) => match number.as_f64() {
            Some(value) if key.ends_with("_bps") => speed(value),
            Some(value) if key == "stability" => format!("{value:.0}%"),
            Some(value) if number.is_f64() => format!("{value:.2}"),
            _ => number.to_string(),
        },
        Value::String(value) => value.clone(),
        Value::Array(values) if values.iter().any(Value::is_object) => {
            let _ = writeln!(text, "{indent}{label}");
            for value in values {
                let entry: Vec<_> = value
                    .as_object()
                    .into_iter()
                    .flat_map(Map::values)
                    .filter_map(Value::as_str)
                    .collect();
                let _ = writeln!(text, "{indent}  {}", entry.join("  "));
            }
            return;
        }
        Value::Array(values) if values.is_empty() => "none".to_owned(),
        Value::Array(values) => {
            values.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", ")
        }
        Value::Object(fields) => {
            let _ = writeln!(text, "{indent}{label}");
            for (key, value) in fields {
                write_value(text, key, value, depth + 1);
            }
            return;
        }
    };
    let _ = writeln!(text, "{indent}{label}: {shown}");
}

/// Remove from a message what identifies a device, a person or a file.
fn cleaned(text: &str, names: &[String]) -> String {
    let mut result = String::new();
    let mut rest = text;
    // Messages put the names of files in these quotation marks.
    while let Some((before, quoted)) = rest.split_once('“') {
        result.push_str(before);
        result.push_str("“…”");
        rest = quoted.split_once('”').map_or("", |(_, after)| after);
    }
    result.push_str(rest);
    let words = result.split(' ').map(|word| {
        let core = word.trim_matches(|character: char| {
            !character.is_alphanumeric() && !matches!(character, '/' | '\\' | '[')
        });
        let is_address = core.parse::<IpAddr>().is_ok() || core.parse::<SocketAddr>().is_ok();
        let is_identity = core.len() >= 32 && core.bytes().all(|byte| byte.is_ascii_hexdigit());
        let is_path = core.contains(['/', '\\']);
        let replacement = if is_address {
            "[address]"
        } else if is_identity {
            "[identity]"
        } else if is_path {
            "[path]"
        } else if names.iter().any(|name| !name.is_empty() && name.eq_ignore_ascii_case(core)) {
            "[name]"
        } else {
            return word.to_owned();
        };
        word.replacen(core, replacement, 1)
    });
    let mut result = words.collect::<Vec<_>>().join(" ");
    // The user can give a device a name with spaces.
    for name in names.iter().filter(|name| name.contains(' ')) {
        result = result.replace(name.as_str(), "[name]");
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_lose_what_identifies_somebody() {
        let names = ["Work PC".to_owned(), "Phone".to_owned()];
        for (text, expected) in [
            ("No route to 192.168.1.20:7878.", "No route to [address]."),
            ("“secret plan.pdf” from Work PC failed", "“…” from [name] failed"),
            ("Cannot open /data/user/0/x (Phone)", "Cannot open [path] ([name])"),
            ("Cannot open C:\\Users\\someone\\x", "Cannot open [path]"),
            (&format!("Device {} left", "ab".repeat(32)), "Device [identity] left"),
            ("The connection timed out after 10 s", "The connection timed out after 10 s"),
        ] {
            assert_eq!(cleaned(text, &names), expected);
        }
    }

    #[test]
    fn a_report_is_readable_and_complete() {
        let fields = || -> Fields {
            vec![
                ("anonymous", true.into()),
                (
                    "speed_test",
                    Field::Group(vec![
                        ("upload", json!({ "average_bps": 12_500_000.0, "stability": 91.4 }).into()),
                        ("download", Value::Null.into()),
                    ]),
                ),
                ("recent_errors", json!([{ "at": "today", "message": "It failed" }]).into()),
            ]
        };
        let text = to_text(&fields());
        for expected in [
            "Anonymous: yes",
            "Speed test\n  Upload\n    Average: 100.0 Mbit/s (12.5 MB/s)\n    Stability: 91%",
            "Download: not measured\n\nRecent errors",
            "today  It failed",
        ] {
            assert!(text.contains(expected), "{expected}: {text}");
        }
        assert_eq!(to_json(fields())["speed_test"]["upload"]["stability"], 91.4);
    }
}
