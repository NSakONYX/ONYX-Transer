//! The JSON encoding that both devices hash and authenticate while pairing.
//!
//! It equals `json.dumps(value, sort_keys=True, separators=(",", ":"), ensure_ascii=True)`
//! in the desktop backend. `serde_json` can keep keys in their order of insertion, depending
//! on other crates in the build, so the encoding is defined here.
use std::fmt::Write;

use serde_json::Value;

pub fn encode(value: &Value) -> Vec<u8> {
    let mut text = String::new();
    write_value(&mut text, value);
    text.into_bytes()
}

fn write_value(text: &mut String, value: &Value) {
    match value {
        Value::Object(object) => {
            let mut entries: Vec<_> = object.iter().collect();
            // Python compares code points, which has the same order as UTF-8 bytes.
            entries.sort_by_key(|(key, _)| key.as_str());
            text.push('{');
            for (index, (key, value)) in entries.into_iter().enumerate() {
                if index > 0 {
                    text.push(',');
                }
                write_string(text, key);
                text.push(':');
                write_value(text, value);
            }
            text.push('}');
        }
        Value::Array(items) => {
            text.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    text.push(',');
                }
                write_value(text, item);
            }
            text.push(']');
        }
        Value::String(string) => write_string(text, string),
        // The protocol uses only whole numbers, which look the same everywhere.
        Value::Number(_) | Value::Bool(_) | Value::Null => {
            let _ = write!(text, "{value}");
        }
    }
}

fn write_string(text: &mut String, string: &str) {
    text.push('"');
    for character in string.chars() {
        match character {
            '"' => text.push_str("\\\""),
            '\\' => text.push_str("\\\\"),
            '\n' => text.push_str("\\n"),
            '\r' => text.push_str("\\r"),
            '\t' => text.push_str("\\t"),
            '\u{8}' => text.push_str("\\b"),
            '\u{c}' => text.push_str("\\f"),
            ' '..='~' => text.push(character),
            _ => {
                for unit in character.encode_utf16(&mut [0; 2]) {
                    let _ = write!(text, "\\u{unit:04x}");
                }
            }
        }
    }
    text.push('"');
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_encoding_equals_the_one_of_the_desktop() {
        let value = json!({
            "version": 1,
            "identity": {"name": "Pixel-9", "ca_pem": "-----BEGIN-----\nA+/=\n"},
            "a\"\\": [true, null, "\t\u{1}\u{7f}ż😀"],
        });
        // Generated with json.dumps in Python.
        let expected = r#"{"a\"\\":[true,null,"\t\u0001\u007f\u017c\ud83d\ude00"],"identity":{"ca_pem":"-----BEGIN-----\nA+/=\n","name":"Pixel-9"},"version":1}"#;
        assert_eq!(String::from_utf8(encode(&value)).unwrap(), expected);
    }
}
