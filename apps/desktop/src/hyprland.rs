//! Hyprland turns HDR off for the whole monitor when a window without HDR fills it, and on again afterwards. Many
//! monitors go dark for seconds each time. It leaves HDR alone for windows with a certain property, which programs can
//! ask for. That ends with the window, and changes no settings of the user.

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result};
use serde::Deserialize;

const LIMIT: Duration = Duration::from_millis(300);

#[derive(Deserialize)]
struct Client {
    address: String,
    pid: i64,
}

/// For every window of this app. Does nothing on other desktops.
pub fn keep_hdr() {
    if let Some(socket) = socket()
        && let Err(error) = ask_for_windows(&socket)
    {
        tracing::debug!("Hyprland may switch HDR: {error:#}");
    }
}

/// `None` when this isn't Hyprland.
fn socket() -> Option<PathBuf> {
    let instance = std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE")?;
    let folder = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?);
    Some(folder.join("hypr").join(instance).join(".socket.sock"))
}

fn ask_for_windows(socket: &PathBuf) -> Result<()> {
    let clients: Vec<Client> =
        serde_json::from_str(&ask(socket, "j/clients")?).context("the list of windows makes no sense")?;
    for address in own(clients, std::process::id()) {
        let answer = ask(socket, &request(&address))?;
        anyhow::ensure!(answer.trim() == "ok", "{}", answer.trim());
    }
    Ok(())
}

fn own(clients: Vec<Client>, process: u32) -> impl Iterator<Item = String> {
    let clients = clients.into_iter();
    clients
        .filter(move |client| client.pid == i64::from(process))
        .map(|client| client.address)
}

fn request(address: &str) -> String {
    // Only letters and digits, so it can't end the text it is in.
    let address: String = address.chars().filter(char::is_ascii_alphanumeric).collect();
    format!(r#"dispatch hl.dsp.window.set_prop({{ prop = "no_auto_hdr", value = "1", window = "address:{address}" }})"#)
}

fn ask(socket: &PathBuf, request: &str) -> Result<String> {
    let mut stream = UnixStream::connect(socket)?;
    stream.set_read_timeout(Some(LIMIT))?;
    stream.set_write_timeout(Some(LIMIT))?;
    stream.write_all(request.as_bytes())?;
    let mut answer = String::new();
    stream.read_to_string(&mut answer)?;
    Ok(answer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_our_own_windows_are_named() {
        let list = r#"[{"address":"0x55d0","pid":7,"title":"Zestrel"},{"address":"0x55d1","pid":8},{"address":"0x1","pid":-1}]"#;
        let found: Vec<_> = own(serde_json::from_str(list).unwrap(), 7).collect();
        assert_eq!(found, ["0x55d0"]);
        assert!(request("0x5\"5d0").contains(r#"window = "address:0x55d0""#));
    }
}
