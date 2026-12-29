//! Passes encrypted traffic between two computers that can't reach each other directly. A reverse proxy in front of it
//! handles HTTPS.

mod access;
mod settings;

use anyhow::Result;
use iroh_relay::server::{ClientRateLimit, RelayConfig, Server, ServerConfig};
use settings::Settings;
use tracing::info;
use tracing_subscriber::EnvFilter;

const USAGE: &str = "\
zestrel_relay           run the relay
zestrel_relay version   print the version";

#[tokio::main]
async fn main() -> Result<()> {
    let upload = zestrel_hosting::Upload::of_this_program();
    match std::env::args().nth(1).as_deref() {
        None => {}
        Some("version") => {
            println!("{}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        Some(_) => {
            eprintln!("{USAGE}");
            std::process::exit(2);
        }
    }
    dotenvy::dotenv().ok();
    let filter = EnvFilter::try_from_env("RELAY_LOG").unwrap_or_else(|_| "warn,zestrel_relay=info".into());
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_ansi(false)
        .init();

    let settings = Settings::from_env()?;
    let address = settings.address;
    let mut relay = start(settings).await?;
    info!("listening on http://{address}");
    let replaced = async {
        match upload {
            Some(upload) => upload.replaced().await,
            None => std::future::pending().await,
        }
    };
    tokio::select! {
        () = stop_requested() => {}
        () = replaced => {}
        ended = relay.join() => {
            ended??;
            return Ok(());
        }
    }
    relay.shutdown().await?;
    Ok(())
}

async fn start(settings: Settings) -> Result<Server> {
    let mut relay = RelayConfig::new(settings.address);
    relay.access = std::sync::Arc::new(access::SharedToken::new(settings.token));
    relay.relay_urls = Some(settings.urls);
    relay.limits.client_rx = Some(ClientRateLimit::new(settings.client_bytes_per_second));
    let mut server = ServerConfig::default();
    server.relay = Some(relay);
    Ok(Server::spawn(server).await?)
}

/// Supervisor stops programs with SIGTERM.
#[cfg(unix)]
async fn stop_requested() {
    use tokio::signal::unix::{SignalKind, signal};
    let Ok(mut terminate) = signal(SignalKind::terminate()) else {
        return std::future::pending().await;
    };
    tokio::select! {
        _ = terminate.recv() => {}
        _ = tokio::signal::ctrl_c() => {}
    }
}

#[cfg(not(unix))]
async fn stop_requested() {
    let _ = tokio::signal::ctrl_c().await;
}

#[cfg(test)]
mod tests;
