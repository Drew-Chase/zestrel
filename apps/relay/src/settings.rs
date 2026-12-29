use std::net::{IpAddr, SocketAddr};
use std::num::NonZeroU32;

use anyhow::{Context, Result, bail, ensure};
use iroh_relay::server::RelayUrls;

const DEBUG: bool = cfg!(debug_assertions);
const DEFAULT_PORT: u16 = 8091;
const DEFAULT_CLIENT_MEGABITS: u32 = 50;
const MIN_TOKEN_LENGTH: usize = 32;

pub struct Settings {
    pub address: SocketAddr,
    pub token: String,
    pub urls: RelayUrls,
    pub client_bytes_per_second: NonZeroU32,
}

impl Settings {
    pub fn from_env() -> Result<Self> {
        Self::load(|name| std::env::var(name).ok(), DEBUG)
    }

    pub fn load(var: impl Fn(&str) -> Option<String>, debug: bool) -> Result<Self> {
        let var = |name: &str| var(name).map(|v| v.trim().to_owned()).filter(|v| !v.is_empty());

        let port = match var("RELAY_PORT") {
            None => DEFAULT_PORT,
            Some(raw) => raw
                .parse()
                .ok()
                .filter(|port| *port != 0)
                .with_context(|| format!("RELAY_PORT must be a number from 1 to 65535, not '{raw}'"))?,
        };
        let ip: IpAddr = match var("BIND_ADDRESS") {
            None => [127, 0, 0, 1].into(),
            Some(raw) => raw
                .parse()
                .with_context(|| format!("BIND_ADDRESS must be an IP address, not '{raw}'"))?,
        };
        let token = match var("RELAY_ACCESS_TOKEN") {
            Some(token) => token,
            None if debug => "development".to_owned(),
            None => bail!("Can't start, RELAY_ACCESS_TOKEN is not set"),
        };
        ensure!(
            debug || token.len() >= MIN_TOKEN_LENGTH,
            "RELAY_ACCESS_TOKEN must be at least {MIN_TOKEN_LENGTH} characters"
        );
        let url = var("RELAY_URL").unwrap_or_else(|| {
            if debug {
                format!("http://localhost:{port}")
            } else {
                "https://relay.zestrel.app".to_owned()
            }
        });
        let url = url
            .parse()
            .with_context(|| format!("RELAY_URL is not valid: '{url}'"))?;
        let megabits: u32 = match var("RELAY_CLIENT_MEGABITS") {
            None => DEFAULT_CLIENT_MEGABITS,
            Some(raw) => raw
                .parse()
                .with_context(|| format!("RELAY_CLIENT_MEGABITS must be a whole number, not '{raw}'"))?,
        };
        let client_bytes_per_second = megabits
            .checked_mul(125_000)
            .and_then(NonZeroU32::new)
            .context("RELAY_CLIENT_MEGABITS must be from 1 to 34000")?;
        Ok(Self {
            address: (ip, port).into(),
            token,
            urls: RelayUrls::new([url])?,
            client_bytes_per_second,
        })
    }
}
