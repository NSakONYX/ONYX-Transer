use std::{net::Ipv4Addr, time::Duration};

use futures_util::{SinkExt, StreamExt};
use tokio::{net::TcpStream, time};
use tokio_tungstenite::{
    client_async_with_config,
    tungstenite::{
        Message,
        client::IntoClientRequest,
        http::{HeaderValue, header::SEC_WEBSOCKET_PROTOCOL},
        protocol::WebSocketConfig,
    },
};

use super::{
    api::{BackendApi, MAX_RESPONSE},
    model::{Snapshot, StateEvent},
};

const INITIAL_DELAY: Duration = Duration::from_millis(250);
const MAX_DELAY: Duration = Duration::from_secs(5);

pub enum Update {
    Snapshot(Box<Snapshot>),
    Reconnecting,
}

pub async fn watch(api: &BackendApi, mut update: impl FnMut(Update)) {
    let mut delay = INITIAL_DELAY;
    loop {
        let _ = connect(api, |snapshot| {
            delay = INITIAL_DELAY;
            update(Update::Snapshot(Box::new(snapshot)));
        })
        .await;
        update(Update::Reconnecting);
        time::sleep(delay).await;
        delay = next_delay(delay);
    }
}

fn next_delay(delay: Duration) -> Duration {
    (delay * 2).min(MAX_DELAY)
}

async fn connect(api: &BackendApi, mut update: impl FnMut(Snapshot)) -> Option<()> {
    let mut request = format!("ws://127.0.0.1:{}/ws", api.port)
        .into_client_request()
        .ok()?;
    request.headers_mut().insert(
        SEC_WEBSOCKET_PROTOCOL,
        HeaderValue::from_str(&format!("onyx, {}", api.token)).ok()?,
    );
    let config = WebSocketConfig::default()
        .max_message_size(Some(MAX_RESPONSE))
        .max_frame_size(Some(MAX_RESPONSE));
    let (mut socket, response) = time::timeout(Duration::from_secs(5), async {
        let transport = TcpStream::connect((Ipv4Addr::LOCALHOST, api.port))
            .await
            .ok()?;
        client_async_with_config(request, transport, Some(config))
            .await
            .ok()
    })
    .await
    .ok()??;
    if response
        .headers()
        .get(SEC_WEBSOCKET_PROTOCOL)?
        .to_str()
        .ok()?
        != "onyx"
    {
        return None;
    }

    let mut deadline = time::Instant::now() + Duration::from_secs(8);
    loop {
        match time::timeout_at(deadline, socket.next())
            .await
            .ok()?
            .transpose()
            .ok()??
        {
            Message::Text(text) => {
                let StateEvent::StateUpdated { data } = serde_json::from_str(&text).ok()?;
                update(data);
                deadline = time::Instant::now() + Duration::from_secs(40);
            }
            Message::Ping(_) => time::timeout(Duration::from_secs(2), socket.flush())
                .await
                .ok()?
                .ok()?,
            Message::Close(_) => {
                let _ = time::timeout(Duration::from_secs(1), socket.flush()).await;
                return Some(());
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::model::ReceiverStatus;

    #[tokio::test]
    async fn authenticates_and_reconnects_with_a_fresh_snapshot() {
        use tokio::{net::TcpListener, sync::mpsc};
        use tokio_tungstenite::{
            accept_hdr_async,
            tungstenite::handshake::server::{Request, Response},
        };

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            for name in ["first", "second"] {
                let (transport, _) = listener.accept().await.unwrap();
                let mut socket =
                    accept_hdr_async(transport, |request: &Request, mut response: Response| {
                        assert_eq!(request.uri().path(), "/ws");
                        assert_eq!(
                            request.headers()[SEC_WEBSOCKET_PROTOCOL],
                            "onyx, test-token"
                        );
                        response
                            .headers_mut()
                            .insert(SEC_WEBSOCKET_PROTOCOL, HeaderValue::from_static("onyx"));
                        Ok(response)
                    })
                    .await
                    .unwrap();
                let message = serde_json::json!({
                    "event": "state_updated", "data": {
                        "jobs": [], "transfers": [], "pending_requests": [],
                        "devices": [{
                            "name": "Neighbor", "address": "192.168.1.15:7878",
                            "peer_id": "a".repeat(64), "receiver_available": name == "second"
                        }],
                        "receiver": {
                            "status": if name == "first" { "listening" } else { "failed" },
                            "error": if name == "first" { None } else { Some("Port in use") }
                        },
                        "settings": {
                            "device_name": name, "receive_directory": "/tmp",
                            "max_outgoing_sessions": 4, "automatic_discovery": true,
                            "incoming_transfers": name == "first",
                            "notifications": name == "first"
                        }
                    }
                });
                socket
                    .send(Message::Text(message.to_string().into()))
                    .await
                    .unwrap();
                socket.close(None).await.unwrap();
            }
        });
        let (sender, mut receiver) = mpsc::unbounded_channel();
        let api = BackendApi::new(
            crate::backend::api::http_client().unwrap(),
            port,
            "test-token".into(),
        );
        let client = tokio::spawn(async move {
            watch(&api, |event| {
                let _ = sender.send(event);
            })
            .await;
        });
        let next = async {
            time::timeout(Duration::from_secs(3), receiver.recv())
                .await
                .unwrap()
                .unwrap()
        };
        match next.await {
            Update::Snapshot(snapshot) => {
                assert_eq!(snapshot.settings.device_name, "first");
                assert!(snapshot.settings.automatic_discovery);
                assert!(snapshot.settings.incoming_transfers);
                assert!(snapshot.settings.notifications);
                assert_eq!(snapshot.receiver.status, ReceiverStatus::Listening);
                assert!(!snapshot.devices[0].receiver_available);
            }
            Update::Reconnecting => panic!("missing first state"),
        }
        assert!(matches!(
            time::timeout(Duration::from_secs(3), receiver.recv())
                .await
                .unwrap(),
            Some(Update::Reconnecting)
        ));
        match time::timeout(Duration::from_secs(3), receiver.recv())
            .await
            .unwrap()
            .unwrap()
        {
            Update::Snapshot(snapshot) => {
                assert_eq!(snapshot.settings.device_name, "second");
                assert!(!snapshot.settings.incoming_transfers);
                assert!(!snapshot.settings.notifications);
                assert_eq!(snapshot.receiver.status, ReceiverStatus::Failed);
                assert_eq!(snapshot.receiver.error.as_deref(), Some("Port in use"));
                assert!(snapshot.devices[0].receiver_available);
            }
            Update::Reconnecting => panic!("missing new state"),
        }
        client.abort();
        server.await.unwrap();
    }

    #[test]
    fn reconnect_delay_caps_at_five_seconds() {
        let delay = (0..20).fold(INITIAL_DELAY, |delay, _| next_delay(delay));
        assert_eq!(delay, MAX_DELAY);
    }
}
