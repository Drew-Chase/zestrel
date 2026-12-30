//! The host tells the app who is connected. The app can only answer whether it shows that, and end the session. Any program
//! of the user could do the same, so nothing else may ever be asked for here.

use std::time::Duration;

use anyhow::{Result, ensure};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader, ReadHalf, WriteHalf};
use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeClient, NamedPipeServer, ServerOptions};
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;

use crate::security::Security;

/// The system may do everything. People at this computer may read and write, but not make another pipe of this name.
const RULES: &str = "D:P(A;;GA;;;SY)(A;;0x12019b;;;IU)";
/// Development builds run as the user.
const DEVELOPMENT_RULES: &str = "D:P(A;;GA;;;SY)(A;;GA;;;IU)";
const RETRY_AFTER: Duration = Duration::from_secs(3);
const MOST_BYTES: u64 = 16 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum FromHost {
    /// The names of the computers that are connected.
    Guests { names: Vec<String> },
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum FromApp {
    /// Whether the user can see that somebody is connected.
    Shows { is_shown: bool },
    /// Ends the session.
    Dismiss,
    #[serde(other)]
    Unknown,
}

/// Each session of Windows has its own app and, at most, its own host.
fn name() -> Result<String> {
    let mut session = 0;
    unsafe { ProcessIdToSessionId(std::process::id(), &mut session)? };
    let kind = if cfg!(debug_assertions) {
        // Two development apps can run side by side, and only one belongs to the host.
        format!("-dev{}", std::env::var("ZESTREL_PROFILE").unwrap_or_default())
    } else {
        String::new()
    };
    Ok(format!(r"\\.\pipe\zestrel-host{kind}-{session}"))
}

pub struct HostTalk<S> {
    lines: BufReader<ReadHalf<S>>,
    writer: WriteHalf<S>,
}

impl<S: AsyncRead + AsyncWrite> HostTalk<S> {
    fn new(stream: S) -> Self {
        let (reader, writer) = tokio::io::split(stream);
        Self {
            lines: BufReader::new(reader),
            writer,
        }
    }

    pub fn split(self) -> (Listener<S>, Speaker<S>) {
        (Listener(self.lines), Speaker(self.writer))
    }
}

pub struct Listener<S>(BufReader<ReadHalf<S>>);
pub struct Speaker<S>(WriteHalf<S>);

impl<S: AsyncRead + AsyncWrite> Listener<S> {
    pub async fn hear<T: DeserializeOwned>(&mut self) -> Result<T> {
        let mut line = String::new();
        (&mut self.0).take(MOST_BYTES).read_line(&mut line).await?;
        ensure!(line.ends_with('\n'), "nobody is there any more");
        Ok(serde_json::from_str(&line)?)
    }
}

impl<S: AsyncRead + AsyncWrite> Speaker<S> {
    pub async fn say(&mut self, message: &impl Serialize) -> Result<()> {
        let mut line = serde_json::to_vec(message)?;
        line.push(b'\n');
        self.0.write_all(&line).await?;
        self.0.flush().await?;
        Ok(())
    }
}

/// For the host: opens the way for the app. Fails if another program has it already.
pub fn serve_app() -> Result<NamedPipeServer> {
    let security = Security::new(if cfg!(debug_assertions) {
        DEVELOPMENT_RULES
    } else {
        RULES
    })?;
    let mut attributes = security.attributes();
    let mut options = ServerOptions::new();
    options
        .first_pipe_instance(true)
        .max_instances(1)
        .reject_remote_clients(true);
    Ok(unsafe { options.create_with_security_attributes_raw(name()?, (&raw mut attributes).cast())? })
}

/// For the host: waits for the app.
pub async fn answer_app(pipe: &mut NamedPipeServer) -> Result<HostTalk<&mut NamedPipeServer>> {
    pipe.connect().await?;
    Ok(HostTalk::new(pipe))
}

/// For the app: waits for a host.
pub async fn find_host() -> Result<HostTalk<NamedPipeClient>> {
    let name = name()?;
    loop {
        match ClientOptions::new().open(&name) {
            Ok(pipe) => return Ok(HostTalk::new(pipe)),
            Err(_) => tokio::time::sleep(RETRY_AFTER).await,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn the_app_and_the_host_understand_each_other() {
        // Somebody's own host may run here.
        let Ok(mut pipe) = serve_app() else { return };
        let app = async {
            let (mut listener, mut speaker) = find_host().await.unwrap().split();
            let heard: FromHost = listener.hear().await.unwrap();
            speaker.say(&FromApp::Shows { is_shown: true }).await.unwrap();
            speaker.say(&FromApp::Dismiss).await.unwrap();
            heard
        };
        let host = async {
            let (mut listener, mut speaker) = answer_app(&mut pipe).await.unwrap().split();
            let names = vec!["Laptop".to_owned()];
            speaker.say(&FromHost::Guests { names }).await.unwrap();
            let first: FromApp = listener.hear().await.unwrap();
            let second: FromApp = listener.hear().await.unwrap();
            // The app is gone.
            assert!(listener.hear::<FromApp>().await.is_err());
            (first, second)
        };
        let (heard, said) = tokio::join!(app, host);
        assert_eq!(
            heard,
            FromHost::Guests {
                names: vec!["Laptop".to_owned()]
            }
        );
        assert_eq!(said, (FromApp::Shows { is_shown: true }, FromApp::Dismiss));
        pipe.disconnect().unwrap();
        assert!(serve_app().is_err(), "only one host may be there");
    }
}
