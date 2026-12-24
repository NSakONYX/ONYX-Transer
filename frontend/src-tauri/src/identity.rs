use std::{
    fs::OpenOptions,
    io::{ErrorKind, Read, Write},
    path::Path,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicU64, Ordering},
    },
};

use serde::{Deserialize, Serialize};
use tauri::{State, WebviewWindow};
use tauri_plugin_dialog::DialogExt;

use crate::{
    backend::{
        Backend,
        api::{ApiError, valid_fingerprint},
        model::{Peer, PublicIdentity},
    },
    files::open_regular,
};

const FORMAT: &str = "onyx-identity";
const VERSION: u32 = 1;
const EXTENSION: &str = "onyxidentity";
const MAX_BYTES: usize = 128 * 1024;
const INVALID_FILE: ApiError = ApiError::new("identity_file", "Invalid ONYX identity document.");
const EXPIRED_DRAFT: ApiError = ApiError::new("identity_draft", "Import the identity file again.");

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct IdentityFile {
    format: String,
    version: u32,
    name: String,
    fingerprint: String,
    certificate_pem: String,
    ca_pem: String,
}

impl From<PublicIdentity> for IdentityFile {
    fn from(identity: PublicIdentity) -> Self {
        Self {
            format: FORMAT.into(),
            version: VERSION,
            name: identity.name,
            fingerprint: identity.fingerprint,
            certificate_pem: identity.certificate_pem,
            ca_pem: identity.ca_pem,
        }
    }
}

fn certificate_pem(value: &str) -> bool {
    if value.len() > 32768 {
        return false;
    }
    let Some(body) = value
        .trim()
        .strip_prefix("-----BEGIN CERTIFICATE-----")
        .and_then(|value| value.strip_suffix("-----END CERTIFICATE-----"))
    else {
        return false;
    };
    !body.trim().is_empty()
        && body.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/' | b'=' | b'\r' | b'\n')
        })
}

impl IdentityFile {
    fn parse(bytes: &[u8]) -> Result<PublicIdentity, ApiError> {
        if bytes.len() > MAX_BYTES {
            return Err(ApiError::new(
                "identity_size",
                "The identity file exceeds 128 KiB.",
            ));
        }
        let document: Self = serde_json::from_slice(bytes).map_err(|_| INVALID_FILE)?;
        if document.format != FORMAT {
            return Err(INVALID_FILE);
        }
        if document.version != VERSION {
            return Err(ApiError::new(
                "identity_version",
                "This identity file version is not supported.",
            ));
        }
        let fingerprint = document.fingerprint.to_ascii_lowercase();
        if !valid_fingerprint(&fingerprint)
            || document.name.trim().is_empty()
            || document.name.chars().count() > 64
            || document.name.chars().any(char::is_control)
            || !certificate_pem(&document.certificate_pem)
            || !certificate_pem(&document.ca_pem)
        {
            return Err(INVALID_FILE);
        }
        Ok(PublicIdentity {
            name: document.name,
            fingerprint,
            certificate_pem: document.certificate_pem,
            ca_pem: document.ca_pem,
        })
    }
}

#[derive(Default)]
pub struct PairingDraft {
    next_id: AtomicU64,
    current: Mutex<Option<(u64, PublicIdentity)>>,
}

#[derive(Serialize)]
pub struct ImportPreview {
    id: u64,
    name: String,
    fingerprint: String,
}

impl PairingDraft {
    fn current(&self) -> MutexGuard<'_, Option<(u64, PublicIdentity)>> {
        self.current
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn set(&self, identity: PublicIdentity) -> ImportPreview {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed) + 1;
        let preview = ImportPreview {
            id,
            name: identity.name.clone(),
            fingerprint: identity.fingerprint.clone(),
        };
        *self.current() = Some((id, identity));
        preview
    }
}

fn check_path(path: &Path) -> Result<(), ApiError> {
    if !path.is_absolute()
        || !path
            .extension()
            .and_then(|value| value.to_str())
            .is_some_and(|value| value.eq_ignore_ascii_case(EXTENSION))
    {
        return Err(ApiError::new(
            "identity_path",
            "Choose an .onyxidentity file.",
        ));
    }
    Ok(())
}

#[tauri::command]
pub async fn get_identity(backend: State<'_, Arc<Backend>>) -> Result<Peer, ApiError> {
    let identity = backend.api()?.identity().await?;
    Ok(Peer {
        name: identity.name,
        fingerprint: identity.fingerprint,
        pairing_unconfirmed: None,
    })
}

#[tauri::command]
pub async fn export_identity(
    backend: State<'_, Arc<Backend>>,
    window: WebviewWindow,
) -> Result<bool, ApiError> {
    let identity = backend.api()?.identity().await?;
    let payload = serde_json::to_vec_pretty(&IdentityFile::from(identity))
        .map_err(|_| ApiError::INVALID_RESPONSE)?;
    IdentityFile::parse(&payload).map_err(|_| ApiError::INVALID_RESPONSE)?;

    tauri::async_runtime::spawn_blocking(move || {
        let Some(file) = window
            .dialog()
            .file()
            .set_parent(&window)
            .set_title("Export public identity")
            .set_file_name("onyx-device.onyxidentity")
            .add_filter("ONYX public identity", &[EXTENSION])
            .blocking_save_file()
        else {
            return Ok(false);
        };
        let path = file.into_path().map_err(|_| INVALID_FILE)?;
        check_path(&path)?;
        let mut output = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .map_err(|error| {
                if error.kind() == ErrorKind::AlreadyExists {
                    ApiError::new(
                        "identity_exists",
                        "Choose a new filename for the identity export.",
                    )
                } else {
                    ApiError::new("identity_write", "Could not create the identity file.")
                }
            })?;
        output
            .write_all(&payload)
            .map_err(|_| ApiError::new("identity_write", "Could not save the identity file."))?;
        Ok(true)
    })
    .await
    .map_err(|_| ApiError::new("identity_write", "Could not export the public identity."))?
}

#[tauri::command]
pub async fn import_identity(
    draft: State<'_, PairingDraft>,
    window: WebviewWindow,
) -> Result<Option<ImportPreview>, ApiError> {
    let identity = tauri::async_runtime::spawn_blocking(move || {
        let Some(file) = window
            .dialog()
            .file()
            .set_parent(&window)
            .set_title("Import public identity")
            .add_filter("ONYX public identity", &[EXTENSION])
            .blocking_pick_file()
        else {
            return Ok(None);
        };
        let path = file.into_path().map_err(|_| INVALID_FILE)?;
        check_path(&path)?;
        let mut bytes = Vec::new();
        open_regular(&path)
            .and_then(|file| file.take((MAX_BYTES + 1) as u64).read_to_end(&mut bytes))
            .map_err(|_| ApiError::new("identity_read", "Could not read the identity file."))?;
        IdentityFile::parse(&bytes).map(Some)
    })
    .await
    .map_err(|_| ApiError::new("identity_read", "Could not import the identity file."))??;

    Ok(identity.map(|item| draft.set(item)))
}

#[tauri::command]
pub async fn pair_device(
    backend: State<'_, Arc<Backend>>,
    draft: State<'_, PairingDraft>,
    id: u64,
    expected_fingerprint: String,
) -> Result<Peer, ApiError> {
    let identity = draft
        .current()
        .as_ref()
        .filter(|(current_id, _)| *current_id == id)
        .map(|(_, identity)| identity.clone())
        .ok_or(EXPIRED_DRAFT)?;
    let expected = expected_fingerprint.trim().to_ascii_lowercase();
    if !valid_fingerprint(&expected) || expected != identity.fingerprint {
        return Err(ApiError::new(
            "identity_fingerprint",
            "The independently verified fingerprint does not match the file.",
        ));
    }
    let receipt = backend.api()?.pair(identity, &expected).await?;
    let mut current = draft.current();
    if current
        .as_ref()
        .is_some_and(|(current_id, _)| *current_id == id)
    {
        *current = None;
    }
    Ok(receipt)
}

#[tauri::command]
pub async fn remove_peer(
    backend: State<'_, Arc<Backend>>,
    fingerprint: String,
) -> Result<(), ApiError> {
    backend.api()?.remove_peer(&fingerprint).await
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn example_identity() -> PublicIdentity {
        let certificate = "-----BEGIN CERTIFICATE-----\nYWJjZA==\n-----END CERTIFICATE-----\n";
        PublicIdentity {
            name: "Device with spaces".into(),
            fingerprint: "a".repeat(64),
            certificate_pem: certificate.into(),
            ca_pem: certificate.into(),
        }
    }

    #[test]
    fn public_export_round_trips_and_preview_contains_only_public_summary() {
        let bytes = serde_json::to_vec(&IdentityFile::from(example_identity())).unwrap();
        let exported: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(exported.as_object().unwrap().len(), 6);
        assert_eq!(exported["format"], FORMAT);
        assert_eq!(exported["version"], VERSION);
        assert_eq!(
            exported["certificate_pem"],
            example_identity().certificate_pem
        );
        assert_eq!(exported["ca_pem"], example_identity().ca_pem);

        let parsed = IdentityFile::parse(&bytes).unwrap();
        let draft = PairingDraft::default();
        let preview = serde_json::to_value(draft.set(parsed)).unwrap();
        assert_eq!(
            preview,
            json!({"id": 1, "name": "Device with spaces", "fingerprint": "a".repeat(64)})
        );
    }

    #[test]
    fn rejects_wrong_version_oversize_and_non_identity_fields() {
        let document = serde_json::to_value(IdentityFile::from(example_identity())).unwrap();
        let mut changed = document.clone();
        changed["version"] = json!(2);
        let parse = |value| {
            IdentityFile::parse(&serde_json::to_vec(&value).unwrap())
                .err()
                .unwrap()
                .code
        };
        assert_eq!(parse(changed), "identity_version");
        assert_eq!(
            IdentityFile::parse(&vec![0; MAX_BYTES + 1])
                .err()
                .unwrap()
                .code,
            "identity_size"
        );

        let mut changed = document.clone();
        changed["fingerprint"] = json!("invalid");
        assert_eq!(parse(changed), "identity_file");
        let mut changed = document.clone();
        changed["private_key"] = json!("secret");
        assert_eq!(parse(changed), "identity_file");
        let mut changed = document;
        changed["certificate_pem"] = json!(format!(
            "{}-----BEGIN PRIVATE KEY-----",
            example_identity().certificate_pem
        ));
        assert_eq!(parse(changed), "identity_file");
    }
}
