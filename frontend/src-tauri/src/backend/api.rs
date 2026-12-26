use std::{sync::Arc, time::Duration};

use reqwest::{Client, Method, RequestBuilder, Response, StatusCode};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};

use super::model::{
    CancelReceipt, DeviceGroup, DeviceProfile, ExportFormat, FolderVersion, GroupRequest, History,
    HistoryDevice, HistoryFilter, HistoryPage, HistorySource, PairingInvitation, Peer, Priority, ProfileChanges,
    PublicIdentity, QueueDirection, ReceivedLocation, SendReceipt, SendRequest, Settings,
    ReportFormat, RequestDirection, RequestedFiles, SettingsResult, Snapshot, Statistics,
    StatisticsQuery, PresetRequest, Preset,
};

pub const MAX_RESPONSE: usize = 4 * 1024 * 1024;
/// Writing a long history to a slow disk takes longer than other requests.
const EXPORT_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ApiError {
    pub code: &'static str,
    pub message: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

impl ApiError {
    pub const fn new(code: &'static str, message: &'static str) -> Self {
        Self {
            code,
            message,
            detail: None,
        }
    }

    pub const OFFLINE: Self = Self::new("offline", "The local backend is disconnected.");
    pub const INVALID_RESPONSE: Self = Self::new(
        "invalid_response",
        "The local backend returned an invalid response.",
    );

    fn http(status: StatusCode) -> Self {
        match status {
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Self::new(
                "unauthorized",
                "The local backend rejected the credentials.",
            ),
            StatusCode::CONFLICT => Self::new(
                "conflict",
                "This action conflicts with a running operation.",
            ),
            StatusCode::NOT_FOUND => {
                Self::new("not_found", "The requested item is no longer available.")
            }
            StatusCode::BAD_REQUEST | StatusCode::UNPROCESSABLE_ENTITY => {
                Self::new("invalid_request", "The backend rejected the request.")
            }
            _ => Self::new(
                "unavailable",
                "The local backend could not complete the request.",
            ),
        }
    }

    fn network(error: reqwest::Error) -> Self {
        if error.is_timeout() {
            Self::new("timeout", "The local backend took too long to respond.")
        } else {
            Self::OFFLINE
        }
    }
}

pub fn http_client() -> Result<Client, reqwest::Error> {
    Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(2))
        .timeout(Duration::from_secs(8))
        .build()
}

#[derive(Clone)]
pub struct BackendApi {
    client: Client,
    pub(super) port: u16,
    pub(super) token: Arc<str>,
}

#[derive(Deserialize)]
struct Acknowledgement {
    status: String,
}

#[derive(Deserialize)]
struct ErrorDetail {
    detail: String,
}

impl BackendApi {
    pub fn new(client: Client, port: u16, token: Arc<str>) -> Self {
        Self {
            client,
            port,
            token,
        }
    }

    async fn request<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<T, ApiError> {
        let mut request = self.route(method, path);
        if let Some(body) = body {
            request = request.json(&body);
        }

        self.send_request(request).await
    }

    fn route(&self, method: Method, path: &str) -> RequestBuilder {
        let url = format!("http://127.0.0.1:{}{}", self.port, path);
        self.client.request(method, url).bearer_auth(&self.token)
    }

    async fn send_request<T: DeserializeOwned>(
        &self,
        request: RequestBuilder,
    ) -> Result<T, ApiError> {
        let response = request.send().await.map_err(ApiError::network)?;
        let status = response.status();
        if !status.is_success() {
            let mut error = ApiError::http(status);
            if matches!(
                status,
                StatusCode::BAD_REQUEST
                    | StatusCode::NOT_FOUND
                    | StatusCode::CONFLICT
                    | StatusCode::SERVICE_UNAVAILABLE
            ) {
                error.detail = Self::decode::<ErrorDetail>(response)
                    .await
                    .ok()
                    .map(|body| body.detail);
            }
            return Err(error);
        }
        Self::decode(response).await
    }

    async fn decode<T: DeserializeOwned>(mut response: Response) -> Result<T, ApiError> {
        if response
            .content_length()
            .is_some_and(|size| size > MAX_RESPONSE as u64)
        {
            return Err(ApiError::INVALID_RESPONSE);
        }

        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(ApiError::network)? {
            if chunk.len() > MAX_RESPONSE - bytes.len() {
                return Err(ApiError::INVALID_RESPONSE);
            }
            bytes.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&bytes).map_err(|_| ApiError::INVALID_RESPONSE)
    }

    async fn post(&self, path: &str, body: Option<Value>, expected: &str) -> Result<(), ApiError> {
        let result: Acknowledgement = self.request(Method::POST, path, body).await?;
        if result.status == expected {
            Ok(())
        } else {
            Err(ApiError::INVALID_RESPONSE)
        }
    }

    async fn delete(&self, path: &str) -> Result<(), ApiError> {
        let result: Acknowledgement = self.request(Method::DELETE, path, None).await?;
        if matches!(result.status.as_str(), "removed" | "deleted" | "dismissed") {
            Ok(())
        } else {
            Err(ApiError::INVALID_RESPONSE)
        }
    }

    pub async fn state(&self) -> Result<Snapshot, ApiError> {
        self.request(Method::GET, "/api/state", None).await
    }

    pub async fn identity(&self) -> Result<PublicIdentity, ApiError> {
        self.request(Method::GET, "/api/identity", None).await
    }

    pub async fn pair(&self, identity: PublicIdentity, expected: &str) -> Result<Peer, ApiError> {
        let peer: Peer = self
            .request(
                Method::POST,
                "/api/peers",
                Some(json!({
                    "name": identity.name,
                    "expected_fingerprint": expected,
                    "certificate_pem": identity.certificate_pem,
                    "ca_pem": identity.ca_pem,
                })),
            )
            .await?;
        if peer.fingerprint != expected {
            return Err(ApiError::INVALID_RESPONSE);
        }
        Ok(peer)
    }

    pub async fn remove_peer(&self, fingerprint: &str) -> Result<(), ApiError> {
        if !valid_fingerprint(fingerprint) {
            return Err(ApiError::new(
                "invalid_request",
                "Invalid device fingerprint.",
            ));
        }
        self.delete(&format!("/api/peers/{fingerprint}")).await
    }

    pub async fn change_profile(
        &self,
        fingerprint: &str,
        changes: ProfileChanges,
    ) -> Result<DeviceProfile, ApiError> {
        if !valid_fingerprint(fingerprint) {
            return Err(ApiError::new(
                "invalid_request",
                "Invalid device fingerprint.",
            ));
        }
        self.request(
            Method::PUT,
            &format!("/api/peers/{fingerprint}/profile"),
            Some(Value::Object(changes)),
        )
        .await
    }

    pub async fn save_group(&self, group: GroupRequest) -> Result<DeviceGroup, ApiError> {
        let body = Some(json!({ "name": group.name, "members": group.members }));
        match group.id {
            Some(id) => {
                validate_id(&id)?;
                self.request(Method::PUT, &format!("/api/groups/{id}"), body).await
            }
            None => self.request(Method::POST, "/api/groups", body).await,
        }
    }

    pub async fn delete_group(&self, id: &str) -> Result<(), ApiError> {
        validate_id(id)?;
        self.delete(&format!("/api/groups/{id}")).await
    }

    /// Look for a device at an address. The state reports the result under the returned ID.
    pub async fn connect(
        &self,
        address: &str,
        expected: Option<String>,
    ) -> Result<String, ApiError> {
        #[derive(Deserialize)]
        struct Started {
            id: String,
        }

        self.request::<Started>(
            Method::POST,
            "/api/connection",
            Some(json!({ "address": address, "expected": expected })),
        )
        .await
        .map(|started| started.id)
    }

    pub async fn cancel_connection(&self) -> Result<(), ApiError> {
        self.post("/api/connection/cancel", None, "cancelled").await
    }

    pub async fn dismiss_connection(&self) -> Result<(), ApiError> {
        self.delete("/api/connection").await
    }

    pub async fn peers(&self) -> Result<Vec<Peer>, ApiError> {
        self.request(Method::GET, "/api/peers", None).await
    }

    pub async fn start_lan_pairing(&self, fingerprint: String, address: String) -> Result<(), ApiError> {
        self.post(
            "/api/pairing",
            Some(json!({ "fingerprint": fingerprint, "address": address })),
            "accepted",
        )
        .await
    }

    pub async fn pairing_action(&self, id: &str, action: String, code: Option<String>) -> Result<(), ApiError> {
        validate_pairing_id(id)?;
        self.post(
            &format!("/api/pairing/{id}/action"),
            Some(json!({ "action": action, "code": code })),
            "submitted",
        )
        .await
    }

    pub async fn pairing_invitation(&self) -> Result<PairingInvitation, ApiError> {
        self.request(Method::GET, "/api/pairing/invitation", None).await
    }

    pub async fn pairing_code(&self, id: &str) -> Result<String, ApiError> {
        #[derive(Deserialize)]
        struct PairingCode {
            code: String,
        }

        validate_pairing_id(id)?;
        let response: PairingCode = self
            .request(Method::GET, &format!("/api/pairing/{id}/code"), None)
            .await?;
        if response.code.len() != 8 || !response.code.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(ApiError::INVALID_RESPONSE);
        }
        Ok(response.code)
    }

    pub async fn history(
        &self,
        filter: HistoryFilter,
        page: HistoryPage,
    ) -> Result<History, ApiError> {
        self.send_request(
            self.route(Method::GET, "/api/history")
                .query(&filter)
                .query(&page),
        )
        .await
    }

    pub async fn history_devices(&self) -> Result<Vec<HistoryDevice>, ApiError> {
        self.request(Method::GET, "/api/history/devices", None).await
    }

    /// Write the entries that match the filter to a new or chosen file.
    pub async fn export_history(
        &self,
        filter: HistoryFilter,
        path: &str,
        format: ExportFormat,
    ) -> Result<u64, ApiError> {
        #[derive(Deserialize)]
        struct Exported {
            exported: u64,
        }

        let request = self
            .route(Method::POST, "/api/history/export")
            .query(&filter)
            .json(&json!({ "path": path, "format": format }))
            .timeout(EXPORT_TIMEOUT);
        self.send_request::<Exported>(request)
            .await
            .map(|result| result.exported)
    }

    pub async fn history_source(&self, id: &str) -> Result<HistorySource, ApiError> {
        validate_transfer_id(id)?;
        self.request(Method::GET, &format!("/api/history/{id}/source"), None)
            .await
    }

    pub async fn delete_history_entry(&self, id: &str) -> Result<(), ApiError> {
        validate_transfer_id(id)?;
        self.delete(&format!("/api/history/{id}")).await
    }

    pub async fn statistics(&self, query: StatisticsQuery) -> Result<Statistics, ApiError> {
        self.send_request(self.route(Method::GET, "/api/statistics").query(&query))
            .await
    }

    pub async fn update_settings(&self, settings: Settings) -> Result<SettingsResult, ApiError> {
        self.request(Method::PUT, "/api/settings", Some(json!(settings)))
            .await
    }

    pub async fn restart_receiver(&self) -> Result<(), ApiError> {
        self.post("/api/server/restart", None, "accepted").await
    }

    pub async fn send(&self, data: SendRequest) -> Result<SendReceipt, ApiError> {
        async fn submit(api: &BackendApi, data: SendRequest) -> Result<SendReceipt, ApiError> {
            let receipt: SendReceipt = api
                .request(Method::POST, "/api/transfers/send", Some(json!(data)))
                .await?;
            validate_send_receipt(receipt)
        }

        submit(self, data).await.map_err(|error| {
            if matches!(error.code, "timeout" | "offline" | "invalid_response")
                || (error.code == "unavailable" && error.detail.is_none())
            {
                return ApiError::new(
                    "send_unconfirmed",
                    "Could not confirm submission. Check Transfers before sending again.",
                );
            }
            error
        })
    }

    pub async fn discover(&self) -> Result<(), ApiError> {
        self.post("/api/devices/discover", None, "accepted").await
    }

    /// The base is the local folder that a Smart Folder Update compares with. The files are
    /// the numbers of the chosen ones, if the user does not want all of them.
    pub async fn decide(
        &self,
        id: &str,
        accept: bool,
        base: Option<String>,
        files: Option<Vec<u32>>,
    ) -> Result<(), ApiError> {
        if !valid_scoped_id(id) {
            return Err(ApiError::new(
                "invalid_request",
                "Invalid incoming request ID.",
            ));
        }
        self.post(
            &format!("/api/requests/{id}/decision"),
            Some(json!({ "accept": accept, "base": base, "files": files })),
            "submitted",
        )
        .await
    }

    pub async fn folder_versions(&self, id: &str) -> Result<Vec<FolderVersion>, ApiError> {
        if !valid_scoped_id(id) {
            return Err(ApiError::new(
                "invalid_request",
                "Invalid incoming request ID.",
            ));
        }
        self.request(Method::GET, &format!("/api/requests/{id}/versions"), None)
            .await
    }

    pub async fn change_location(&self, id: &str, directory: &str) -> Result<(), ApiError> {
        if !valid_scoped_id(id) {
            return Err(ApiError::new(
                "invalid_request",
                "Invalid incoming request ID.",
            ));
        }
        self.post(
            &format!("/api/requests/{id}/location"),
            Some(json!({ "receive_directory": directory })),
            "submitted",
        )
        .await
    }

    pub async fn received_location(&self, id: &str) -> Result<ReceivedLocation, ApiError> {
        validate_transfer_id(id)?;
        self.request(Method::GET, &format!("/api/transfers/{id}/location"), None)
            .await
    }

    pub async fn cancel_session(&self, id: &str) -> Result<CancelReceipt, ApiError> {
        if !valid_scoped_id(id) {
            return Err(ApiError::new("invalid_request", "Invalid transfer session ID."));
        }
        self.request(Method::POST, &format!("/api/sessions/{id}/cancel"), None)
            .await
    }

    pub async fn pause_session(&self, id: &str) -> Result<(), ApiError> {
        if !valid_scoped_id(id) {
            return Err(ApiError::new("invalid_request", "Invalid transfer session ID."));
        }
        self.post(&format!("/api/sessions/{id}/pause"), None, "submitted").await
    }

    pub async fn resume_queued(&self, id: &str) -> Result<(), ApiError> {
        validate_id(id)?;
        self.post(&format!("/api/queue/{id}/resume"), None, "accepted").await
    }

    pub async fn remove_queued(&self, id: &str) -> Result<(), ApiError> {
        validate_id(id)?;
        self.delete(&format!("/api/queue/{id}")).await
    }

    /// Remove every transfer that has not started. Returns how many there were.
    pub async fn clear_queue(&self) -> Result<u64, ApiError> {
        #[derive(Deserialize)]
        struct Cleared {
            removed: u64,
        }

        self.request::<Cleared>(Method::DELETE, "/api/queue", None)
            .await
            .map(|result| result.removed)
    }

    pub async fn prioritize_queued(&self, id: &str, priority: Priority) -> Result<(), ApiError> {
        validate_id(id)?;
        let result: Acknowledgement = self
            .request(
                Method::PUT,
                &format!("/api/queue/{id}/priority"),
                Some(json!({ "priority": priority })),
            )
            .await?;
        if result.status == "changed" {
            Ok(())
        } else {
            Err(ApiError::INVALID_RESPONSE)
        }
    }

    pub async fn move_queued(&self, id: &str, direction: QueueDirection) -> Result<(), ApiError> {
        validate_id(id)?;
        self.post(
            &format!("/api/queue/{id}/move"),
            Some(json!({ "direction": direction })),
            "moved",
        )
        .await
    }

    pub async fn cancel_operation(&self, id: &str) -> Result<(), ApiError> {
        validate_id(id)?;
        self.post(&format!("/api/operations/{id}/cancel"), None, "submitted").await
    }

    pub async fn retry_operation(&self, id: &str, peer_id: &str) -> Result<(), ApiError> {
        validate_id(id)?;
        self.post(
            &format!("/api/operations/{id}/retry"),
            Some(json!({ "peer_id": peer_id })),
            "accepted",
        )
        .await
    }

    pub async fn remove_operation(&self, id: &str) -> Result<(), ApiError> {
        validate_id(id)?;
        self.delete(&format!("/api/operations/{id}")).await
    }

    pub async fn resume_transfer(&self, id: &str) -> Result<SendReceipt, ApiError> {
        validate_partial_id(id)?;
        let receipt = self.request(Method::POST, &format!("/api/partials/{id}/resume"), None).await?;
        validate_send_receipt(receipt)
    }

    pub async fn discard_transfer(&self, id: &str) -> Result<(), ApiError> {
        validate_partial_id(id)?;
        self.post(&format!("/api/partials/{id}/discard"), None, "discarded").await
    }

    /// Check the connection to a paired device. The state reports the result.
    pub async fn check_link(&self, fingerprint: &str, test: bool) -> Result<(), ApiError> {
        validate_fingerprint(fingerprint)?;
        self.post(
            &format!("/api/peers/{fingerprint}/link"),
            Some(json!({ "test": test })),
            "accepted",
        )
        .await
    }

    pub async fn cancel_link(&self, fingerprint: &str) -> Result<(), ApiError> {
        validate_fingerprint(fingerprint)?;
        self.post(&format!("/api/peers/{fingerprint}/link/cancel"), None, "cancelled").await
    }

    pub async fn export_link_report(
        &self,
        fingerprint: &str,
        path: &str,
        format: ReportFormat,
        anonymous: bool,
    ) -> Result<(), ApiError> {
        validate_fingerprint(fingerprint)?;
        self.post(
            &format!("/api/peers/{fingerprint}/link/report"),
            Some(json!({ "path": path, "format": format, "anonymous": anonymous })),
            "exported",
        )
        .await
    }

    pub async fn decide_link_request(&self, id: &str, accept: bool) -> Result<(), ApiError> {
        if !valid_scoped_id(id) {
            return Err(ApiError::new("invalid_request", "Invalid test request ID."));
        }
        self.post(
            &format!("/api/link-requests/{id}/decision"),
            Some(json!({ "accept": accept })),
            "submitted",
        )
        .await
    }

    pub async fn stop_link_serving(&self) -> Result<(), ApiError> {
        self.post("/api/link-serving/cancel", None, "cancelled").await
    }

    pub async fn start_local_test(&self) -> Result<(), ApiError> {
        self.post("/api/local-test", None, "accepted").await
    }

    pub async fn cancel_local_test(&self) -> Result<(), ApiError> {
        self.post("/api/local-test/cancel", None, "cancelled").await
    }

    pub async fn create_file_request(&self, peer_id: &str, text: &str) -> Result<(), ApiError> {
        self.post(
            "/api/file-requests",
            Some(json!({ "peer_id": peer_id, "text": text })),
            "accepted",
        )
        .await
    }

    pub async fn cancel_file_request(&self, id: &str) -> Result<(), ApiError> {
        validate_id(id)?;
        self.post(&format!("/api/file-requests/{id}/cancel"), None, "cancelled").await
    }

    pub async fn decline_file_request(&self, id: &str) -> Result<(), ApiError> {
        validate_id(id)?;
        self.post(&format!("/api/file-requests/{id}/decline"), None, "declined").await
    }

    pub async fn send_for_request(&self, id: &str, files: RequestedFiles) -> Result<(), ApiError> {
        validate_id(id)?;
        self.post(&format!("/api/file-requests/{id}/send"), Some(json!(files)), "accepted").await
    }

    pub async fn dismiss_file_request(
        &self,
        direction: RequestDirection,
        id: &str,
    ) -> Result<(), ApiError> {
        validate_id(id)?;
        let direction = match direction {
            RequestDirection::Incoming => "incoming",
            RequestDirection::Outgoing => "outgoing",
        };
        self.delete(&format!("/api/file-requests/{direction}/{id}")).await
    }

    /// Compare a received transfer with its digests. The state reports the result.
    pub async fn verify_transfer(&self, id: &str) -> Result<(), ApiError> {
        validate_transfer_id(id)?;
        self.post(&format!("/api/history/{id}/verify"), None, "accepted").await
    }

    pub async fn cancel_verification(&self) -> Result<(), ApiError> {
        self.post("/api/integrity/cancel", None, "cancelled").await
    }

    pub async fn dismiss_verification(&self) -> Result<(), ApiError> {
        self.delete("/api/integrity").await
    }

    pub async fn save_preset(&self, preset: PresetRequest) -> Result<Preset, ApiError> {
        let mut body = json!({ "kind": preset.kind, "name": preset.name });
        let kind = body["kind"].as_str().unwrap_or_default().to_owned();
        body[kind] = preset.content;
        match preset.id {
            Some(id) => {
                validate_id(&id)?;
                self.request(Method::PUT, &format!("/api/presets/{id}"), Some(body)).await
            }
            None => self.request(Method::POST, "/api/presets", Some(body)).await,
        }
    }

    pub async fn delete_preset(&self, id: &str) -> Result<(), ApiError> {
        validate_id(id)?;
        self.delete(&format!("/api/presets/{id}")).await
    }

    pub async fn shutdown(&self, force: bool) -> Result<(), ApiError> {
        self.post(
            "/api/desktop/shutdown",
            Some(json!({ "force": force })),
            "stopping",
        )
        .await
    }
}

pub fn valid_fingerprint(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

fn validate_fingerprint(value: &str) -> Result<(), ApiError> {
    if valid_fingerprint(value) {
        Ok(())
    } else {
        Err(ApiError::new("invalid_request", "Invalid device fingerprint."))
    }
}

fn validate_send_receipt(receipt: SendReceipt) -> Result<SendReceipt, ApiError> {
    if receipt.status == "accepted" && valid_hex_id(&receipt.job_id, 32) {
        Ok(receipt)
    } else {
        Err(ApiError::INVALID_RESPONSE)
    }
}

fn valid_hex_id(value: &str, length: usize) -> bool {
    value.len() == length && value.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

fn validate_pairing_id(id: &str) -> Result<(), ApiError> {
    if valid_hex_id(id, 32) {
        Ok(())
    } else {
        Err(ApiError::new("invalid_request", "Invalid pairing session ID."))
    }
}

/// Check the ID of a queued transfer, an operation or a group.
fn validate_id(id: &str) -> Result<(), ApiError> {
    if valid_hex_id(id, 32) {
        Ok(())
    } else {
        Err(ApiError::new("invalid_request", "Invalid ID."))
    }
}

fn validate_transfer_id(id: &str) -> Result<(), ApiError> {
    if valid_scoped_id(id) {
        Ok(())
    } else {
        Err(ApiError::new("invalid_request", "Invalid transfer ID."))
    }
}

fn validate_partial_id(id: &str) -> Result<(), ApiError> {
    let valid = if let Some(id) = id.strip_prefix("s-") {
        valid_hex_id(id, 32)
    } else {
        id.strip_prefix("r-").and_then(|value| value.split_once('-'))
            .is_some_and(|(peer, id)| valid_hex_id(peer, 64) && valid_hex_id(id, 32))
    };
    if valid {
        Ok(())
    } else {
        Err(ApiError::new("invalid_request", "Invalid partial transfer ID."))
    }
}

fn valid_scoped_id(id: &str) -> bool {
    id.split_once(':').is_some_and(|(job, request)| {
        job.len() == 32
            && job
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
            && !request.is_empty()
            && request.bytes().all(|byte| byte.is_ascii_digit())
            && request.parse::<u64>().is_ok_and(|number| number > 0)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    #[test]
    fn path_accepts_only_existing_id_format() {
        let job = "a".repeat(32);
        assert!(valid_scoped_id(&format!("{job}:42")));
        for suffix in ["2/other", "2?test", "1%2F", "", "+2", "0"] {
            assert!(!valid_scoped_id(&format!("{job}:{suffix}")));
        }
    }

    #[test]
    fn partial_ids_are_validated_before_they_enter_a_route() {
        let id = "a".repeat(32);
        let peer = "b".repeat(64);
        assert!(validate_partial_id(&format!("s-{id}")).is_ok());
        assert!(validate_partial_id(&format!("r-{peer}-{id}")).is_ok());
        for invalid in [format!("s-{id}/extra"), format!("r-{id}-{peer}"), format!("../{id}")] {
            assert!(validate_partial_id(&invalid).is_err());
        }
    }

    #[tokio::test]
    async fn bearer_is_sent_and_redirects_are_not_followed() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let other = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let other_port = other.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                request.push(socket.read_u8().await.unwrap());
            }
            assert!(String::from_utf8_lossy(&request).contains("authorization: Bearer test-token"));
            socket.write_all(format!(
                "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:{other_port}/\r\nContent-Length: 0\r\n\r\n"
            ).as_bytes()).await.unwrap();
        });
        let api = BackendApi::new(http_client().unwrap(), port, "test-token".into());
        assert_eq!(api.state().await.err().unwrap().code, "unavailable");
        server.await.unwrap();
        assert!(
            tokio::time::timeout(Duration::from_millis(100), other.accept())
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn send_submits_paths_and_requires_a_valid_receipt() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            for id in ["a".repeat(32), "invalid".into()] {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut header = Vec::new();
                while !header.ends_with(b"\r\n\r\n") {
                    header.push(socket.read_u8().await.unwrap());
                }
                let header = String::from_utf8(header).unwrap();
                assert!(header.starts_with("POST /api/transfers/send HTTP/1.1\r\n"));
                assert!(header.contains("authorization: Bearer test-token\r\n"));
                let length = header
                    .lines()
                    .find_map(|line| line.strip_prefix("content-length: ")?.parse::<usize>().ok())
                    .unwrap();
                let mut body = vec![0; length];
                socket.read_exact(&mut body).await.unwrap();
                assert_eq!(
                    serde_json::from_slice::<Value>(&body).unwrap(),
                    json!({
                        "recipients": ["b".repeat(64)],
                        "files": ["C:\\files\\Zażółć.txt"],
                        "folders": ["C:\\files\\Folder"],
                        "update": true,
                    })
                );
                let response = json!({ "status": "accepted", "job_id": id }).to_string();
                socket.write_all(format!(
                    "HTTP/1.1 202 Accepted\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    response.len(), response,
                ).as_bytes()).await.unwrap();
            }
        });
        let api = BackendApi::new(http_client().unwrap(), port, "test-token".into());
        let data = || SendRequest {
            recipients: vec!["b".repeat(64)],
            files: vec!["C:\\files\\Zażółć.txt".into()],
            folders: vec!["C:\\files\\Folder".into()],
            priority: None,
            update: true,
            exclusions: None,
        };
        assert_eq!(api.send(data()).await.unwrap().job_id, "a".repeat(32));
        assert_eq!(
            api.send(data()).await.err().unwrap().code,
            "send_unconfirmed"
        );
        server.await.unwrap();
    }

    #[test]
    fn status_errors_are_stable() {
        assert_eq!(
            ApiError::http(StatusCode::UNAUTHORIZED).code,
            "unauthorized"
        );
        assert_eq!(ApiError::http(StatusCode::CONFLICT).code, "conflict");
        assert_eq!(
            ApiError::http(StatusCode::UNPROCESSABLE_ENTITY).code,
            "invalid_request"
        );
    }
}
