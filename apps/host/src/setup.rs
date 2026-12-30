use std::fs::OpenOptions;
use std::sync::Mutex;

use anyhow::{Context, Result};
use zestrel_brand::API_URL;
use zestrel_client::{Client, SecretKey};
use zestrel_system::Kept;

pub fn client() -> Client {
    // Only development builds can be pointed elsewhere.
    let other = std::env::var("ZESTREL_API").ok().filter(|_| cfg!(debug_assertions));
    Client::new(other.unwrap_or_else(|| API_URL.to_owned()))
}

/// An admin allowed this program to host. It gets a key that never leaves the part of the registry only admins see.
pub fn allow(ticket: &str) -> Result<()> {
    let key = SecretKey::generate();
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    let session = runtime.block_on(client().add_host(ticket, &key))?;
    zestrel_system::keep(&Kept {
        key: key.to_bytes(),
        session,
    })
}

/// Beside the service's log, where only admins can write.
pub fn write_log() {
    let filter = tracing_subscriber::EnvFilter::try_from_env("ZESTREL_LOG")
        .ok()
        .filter(|_| cfg!(debug_assertions))
        .unwrap_or_else(|| "warn,zestrel_host=info,zestrel_session=info".into());
    let log = tracing_subscriber::fmt().with_ansi(false).with_env_filter(filter);
    if cfg!(debug_assertions) {
        log.with_writer(std::io::stderr).init();
        return;
    }
    let file = || -> Result<_> {
        let program = std::env::current_exe()?;
        let folder = program.parent().context("the host has no folder")?.join("update");
        std::fs::create_dir_all(&folder)?;
        // Every start begins a new one, so it can't grow forever.
        let _ = std::fs::rename(folder.join("host.log"), folder.join("host.old.log"));
        Ok(OpenOptions::new()
            .create(true)
            .append(true)
            .open(folder.join("host.log"))?)
    };
    // Without a log it still does its work.
    if let Ok(file) = file() {
        log.with_writer(Mutex::new(file)).init();
    }
}
