use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use data_encoding::HEXLOWER;
use iroh::endpoint::{
    Connection, IdleTimeout, Incoming, QuicTransportConfig, RecvStream, RelayMode, SendStream, VarInt, presets,
};
use iroh::{Endpoint, EndpointAddr, EndpointId, RelayConfig, RelayMap, RelayUrl, SecretKey};
use n0_watcher::Watcher;
use serde::Serialize;
use serde::de::DeserializeOwned;
use tokio::sync::watch;
use tokio::time::timeout;
use zestrel_protocol::{MAX_ADDRESSES, RelayPass, Route};

use crate::rate::RateFactory;

const ALPN: &[u8] = b"zestrel/session/1";
/// A computer that lost its network doesn't say goodbye.
const GONE_AFTER: Duration = Duration::from_secs(10);
const KEEP_ALIVE: Duration = Duration::from_secs(2);
const CONNECT_LIMIT: Duration = Duration::from_secs(15);
const MAX_MESSAGE: usize = 16 * 1024;
/// Room for video that waits to be sent, in bytes.
pub(crate) const QUEUE: usize = 4 << 20;

/// This computer's place in the network. Others reach it by its key.
#[derive(Clone)]
pub struct Network {
    endpoint: Endpoint,
}

impl Network {
    pub async fn open(key: SecretKey) -> Result<Self> {
        // No services of others: computers meet through our API and our relay.
        let builder = Endpoint::builder(presets::Minimal).relay_mode(RelayMode::Custom(RelayMap::empty()));
        Self::with(builder, key).await
    }

    /// Only at one address, and without a relay. For tests.
    pub async fn open_at(key: SecretKey, address: SocketAddr) -> Result<Self> {
        let builder = Endpoint::builder(presets::Minimal)
            .relay_mode(RelayMode::Disabled)
            .clear_ip_transports()
            .bind_addr(address)?;
        Self::with(builder, key).await
    }

    async fn with(builder: iroh::endpoint::Builder, key: SecretKey) -> Result<Self> {
        let transport = QuicTransportConfig::builder()
            .congestion_controller_factory(Arc::new(RateFactory))
            // Video that doesn't fit is late anyway.
            .datagram_send_buffer_size(QUEUE)
            .datagram_receive_buffer_size(Some(4 << 20))
            .max_concurrent_bidi_streams(VarInt::from_u32(4))
            .max_concurrent_uni_streams(VarInt::from_u32(4))
            .max_idle_timeout(Some(IdleTimeout::try_from(GONE_AFTER)?))
            .keep_alive_interval(KEEP_ALIVE)
            .build();
        let endpoint = builder
            .secret_key(key)
            .alpns(vec![ALPN.to_vec()])
            .transport_config(transport)
            .bind()
            .await?;
        Ok(Self { endpoint })
    }

    /// Lets this computer use the relay, or renews that.
    pub async fn use_relay(&self, pass: &RelayPass) -> Result<()> {
        let (url, config) = relay(pass)?;
        self.endpoint.insert_relay(url, Arc::new(config)).await;
        Ok(())
    }

    /// Where others can reach this computer directly. Changes with the network.
    pub fn addresses(&self) -> watch::Receiver<Vec<String>> {
        let mut found = self.endpoint.watch_addr();
        let read = |address: EndpointAddr| {
            let addresses = address.ip_addrs().take(MAX_ADDRESSES);
            addresses.map(ToString::to_string).collect::<Vec<_>>()
        };
        let (sender, receiver) = watch::channel(read(found.get()));
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    () = sender.closed() => return,
                    news = found.updated() => {
                        let Ok(address) = news else { return };
                        let new = read(address);
                        sender.send_if_modified(|old| {
                            let is_news = *old != new;
                            *old = new;
                            is_news
                        });
                    }
                }
            }
        });
        receiver
    }

    /// The next computer that wants to connect. `None` once this network is closed.
    pub async fn incoming(&self) -> Option<Incoming> {
        self.endpoint.accept().await
    }

    pub async fn connect(&self, route: &Route) -> Result<Connection> {
        let key: [u8; 32] = HEXLOWER
            .decode(route.key.as_bytes())
            .ok()
            .and_then(|key| key.try_into().ok())
            .context("the computer's key makes no sense")?;
        let mut address = EndpointAddr::new(EndpointId::from_bytes(&key)?);
        for direct in route.addresses.iter().take(MAX_ADDRESSES) {
            if let Ok(direct) = direct.parse() {
                address = address.with_ip_addr(direct);
            }
        }
        if !route.relay.url.is_empty() {
            self.use_relay(&route.relay).await?;
            address = address.with_relay_url(route.relay.url.parse()?);
        }
        let connection = timeout(CONNECT_LIMIT, self.endpoint.connect(address, ALPN))
            .await
            .context("the computer doesn't answer")??;
        Ok(connection)
    }

    /// Says goodbye to everyone.
    pub async fn close(&self) {
        self.endpoint.close().await;
    }
}

fn relay(pass: &RelayPass) -> Result<(RelayUrl, RelayConfig)> {
    let url: RelayUrl = pass.url.parse()?;
    // Without the relay's own QUIC port, which it doesn't have yet.
    let config = RelayConfig::new(url.clone(), None).with_auth_token(&pass.token);
    Ok((url, config))
}

/// Messages go as JSON after their length.
pub async fn write_message(stream: &mut SendStream, message: &impl Serialize) -> Result<()> {
    let text = serde_json::to_vec(message)?;
    ensure!(text.len() <= MAX_MESSAGE, "the message is too long");
    let mut data = Vec::with_capacity(4 + text.len());
    data.extend((text.len() as u32).to_be_bytes());
    data.extend(text);
    stream.write_all(&data).await?;
    Ok(())
}

/// Not to be cancelled: half a message would be lost.
pub async fn read_message<T: DeserializeOwned>(stream: &mut RecvStream) -> Result<T> {
    let mut length = [0; 4];
    stream.read_exact(&mut length).await?;
    let length = u32::from_be_bytes(length) as usize;
    ensure!(length <= MAX_MESSAGE, "the message is too long");
    let mut text = vec![0; length];
    stream.read_exact(&mut text).await?;
    Ok(serde_json::from_slice(&text)?)
}
