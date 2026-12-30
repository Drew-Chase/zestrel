//! The Windows service: keeps the app running for whoever is signed in, and installs updates without asking for an
//! admin. It runs as the system, so it listens to nobody. The app can only tell it to look for an update.

#[cfg(windows)]
mod host;
#[cfg(windows)]
mod service;
#[cfg(windows)]
mod sessions;
#[cfg(windows)]
mod update;

#[cfg(windows)]
fn main() -> anyhow::Result<()> {
    service::run()
}

#[cfg(not(windows))]
fn main() {
    eprintln!("Only Windows needs this.");
}
