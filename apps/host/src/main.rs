//! The system host of a Windows computer. It runs with every right, so other computers of the same account can also see
//! and use the login screen and admin prompts. The service starts it, once an admin allowed that.
//!
//! It takes orders only from computers that the server announced and that proved their key. Programs on this computer
//! can't tell it to do anything but end a session.

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(windows)]
mod app;
#[cfg(windows)]
mod online;
#[cfg(windows)]
mod setup;
#[cfg(windows)]
mod sign;

#[cfg(windows)]
fn main() -> anyhow::Result<()> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
    match arguments.as_slice() {
        [zestrel_system::ALLOW, ticket] => setup::allow(ticket),
        [zestrel_system::FORGET] => {
            zestrel_system::forget();
            Ok(())
        }
        [] => {
            setup::write_log();
            online::run()
        }
        _ => anyhow::bail!("only Zestrel starts this"),
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("Only Windows needs this.");
}
