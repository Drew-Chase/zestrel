use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::watch;
use tokio::time::{sleep, timeout};
use tokio_tungstenite::connect_async_with_config;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::{HeaderValue, StatusCode, header::AUTHORIZATION};
use tokio_tungstenite::tungstenite::{Error as SocketError, Message};
use uuid::Uuid;
use zestrel_protocol::{ClientMessage, Control, Hosting, Overview, RelayPass, ServerMessage, Visitor};

use crate::Client;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// The server pings every 20 seconds. Silence for longer means the connection died, for example during sleep.
const SILENCE: Duration = Duration::from_secs(50);
const FIRST_WAIT: Duration = Duration::from_secs(1);
const LONGEST_WAIT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Live {
    Overview(Overview),
    /// The overview may be out of date until the next one arrives.
    Disconnected,
    /// The token doesn't work any more. Nothing follows.
    SignedOut,
    Relay(RelayPass),
    /// This computer may start a session here within the next minute.
    Visitor(Visitor),
    /// This computer's session has to end.
    Dismiss(Uuid),
    /// What this computer may use here has changed.
    Limit(Uuid, Control),
}

enum Ended {
    SignedOut,
    /// `was_connected` starts the waiting times over.
    Lost {
        was_connected: bool,
    },
    NobodyListens,
}

impl Client {
    /// Keeps this computer online and reports the account's computers and friends. Connects again by itself, and only ends when the
    /// token stops working or nobody listens. `hosting` tells the server whether this computer accepts sessions.
    pub async fn stay_online(
        &self,
        token: &str,
        listener: UnboundedSender<Live>,
        hosting: watch::Receiver<Option<Hosting>>,
    ) {
        self.stay_connected("ws", token, listener, hosting).await;
    }

    /// The same for a system host, which gets no overview.
    pub async fn stay_online_as_host(
        &self,
        token: &str,
        listener: UnboundedSender<Live>,
        hosting: watch::Receiver<Option<Hosting>>,
    ) {
        self.stay_connected("host/ws", token, listener, hosting).await;
    }

    async fn stay_connected(
        &self,
        path: &str,
        token: &str,
        listener: UnboundedSender<Live>,
        mut hosting: watch::Receiver<Option<Hosting>>,
    ) {
        let mut wait = FIRST_WAIT;
        loop {
            match self.connect(path, token, &listener, &mut hosting).await {
                Ended::SignedOut => {
                    let _ = listener.send(Live::SignedOut);
                    return;
                }
                Ended::NobodyListens => return,
                Ended::Lost { was_connected } => {
                    if was_connected {
                        wait = FIRST_WAIT;
                    }
                }
            }
            if listener.send(Live::Disconnected).is_err() {
                return;
            }
            // Computers spread out, so they don't all return at once after a server restart.
            sleep(wait.mul_f64(jitter())).await;
            wait = (wait * 2).min(LONGEST_WAIT);
        }
    }

    async fn connect(
        &self,
        path: &str,
        token: &str,
        listener: &UnboundedSender<Live>,
        hosting: &mut watch::Receiver<Option<Hosting>>,
    ) -> Ended {
        let lost = |was_connected| Ended::Lost { was_connected };
        // "http" becomes "ws" and "https" becomes "wss".
        let address = format!("{}/{path}", self.server).replacen("http", "ws", 1);
        let (Ok(mut request), Ok(token)) = (
            address.into_client_request(),
            HeaderValue::from_str(&format!("Bearer {token}")),
        ) else {
            return Ended::SignedOut;
        };
        request.headers_mut().insert(AUTHORIZATION, token);
        let mut socket = match timeout(CONNECT_TIMEOUT, connect_async_with_config(request, None, true)).await {
            Ok(Ok((socket, _))) => socket,
            Ok(Err(SocketError::Http(response))) if response.status() == StatusCode::UNAUTHORIZED => {
                return Ended::SignedOut;
            }
            Ok(Err(error)) => {
                tracing::debug!("not connected: {error}");
                return lost(false);
            }
            Err(_) => return lost(false),
        };
        let mut was_hosting = false;
        hosting.mark_changed();
        loop {
            let received = tokio::select! {
                Ok(()) = hosting.changed() => {
                    let message = match hosting.borrow_and_update().clone() {
                        Some(hosting) => ClientMessage::Hosting(hosting),
                        None if was_hosting => ClientMessage::NotHosting,
                        None => continue,
                    };
                    was_hosting = message != ClientMessage::NotHosting;
                    let text = serde_json::to_string(&message).expect("messages are plain data");
                    if socket.send(Message::text(text)).await.is_err() {
                        return lost(true);
                    }
                    continue;
                }
                received = timeout(SILENCE, socket.next()) => received,
                () = listener.closed() => {
                    let _ = timeout(FIRST_WAIT, socket.close(None)).await;
                    return Ended::NobodyListens;
                }
            };
            let Ok(Some(Ok(message))) = received else {
                return lost(true);
            };
            let Message::Text(text) = message else {
                // Answers to pings are queued by the library, and sent here.
                if socket.flush().await.is_err() {
                    return lost(true);
                }
                continue;
            };
            let news = match serde_json::from_str(&text) {
                Ok(ServerMessage::Overview(overview)) => Live::Overview(overview),
                Ok(ServerMessage::Relay(pass)) => Live::Relay(pass),
                Ok(ServerMessage::Visitor(visitor)) => Live::Visitor(visitor),
                Ok(ServerMessage::Dismiss { device }) => Live::Dismiss(device),
                Ok(ServerMessage::Limit { device, control }) => Live::Limit(device, control),
                Ok(ServerMessage::SignedOut) => return Ended::SignedOut,
                Ok(ServerMessage::Unknown) => continue,
                Err(error) => {
                    tracing::warn!("ignoring a message that makes no sense: {error}");
                    continue;
                }
            };
            if listener.send(news).is_err() {
                return Ended::NobodyListens;
            }
        }
    }
}

/// From 0.5 to 1.5.
fn jitter() -> f64 {
    0.5 + f64::from(uuid::Uuid::new_v4().as_bytes()[0]) / 255.
}
