//! This computer's key and sign-in, kept in the system's keychain.

use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use keyring::Entry;
use zestrel_brand::NAME;
use zestrel_client::{Computer, SecretKey};
use zestrel_protocol::Session;

const KEY: &str = "computer key";
const SESSION: &str = "session";

/// Long enough to answer when the system asks for permission. A keychain service that hangs must not block the app.
const LIMIT: Duration = Duration::from_secs(60);

#[derive(Clone)]
pub struct Identity {
    pub computer: Computer,
    /// Without a keychain the user signs in again after each start.
    pub is_kept: bool,
}

impl Identity {
    /// Reads who this computer is and its sign-in. May wait for the user, so call it in the background.
    pub fn open() -> (Self, Option<Session>) {
        let (answer, answered) = mpsc::channel();
        thread::spawn(move || {
            // Nobody listens any more once the limit has passed.
            let _ = answer.send(read_keychain());
        });
        let (key, session, is_kept) = match answered.recv_timeout(LIMIT) {
            Ok(Ok((key, session))) => (key, session, true),
            Ok(Err(error)) => {
                tracing::warn!("the keychain can't be used: {error}");
                (SecretKey::generate(), None, false)
            }
            Err(_) => {
                tracing::warn!("the keychain doesn't answer");
                (SecretKey::generate(), None, false)
            }
        };
        let name = gethostname::gethostname().to_string_lossy().into_owned();
        let computer = Computer { name, key };
        (Self { computer, is_kept }, session)
    }

    /// Remembers the sign-in, or forgets it. Blocks.
    pub fn keep(&self, session: Option<&Session>) {
        if !self.is_kept {
            return;
        }
        if let Err(error) = write_session(session) {
            tracing::error!("the keychain was not changed: {error}");
        }
    }
}

fn read_keychain() -> keyring::Result<(SecretKey, Option<Session>)> {
    let key = match read(KEY)?.and_then(|saved| <[u8; 32]>::try_from(saved).ok()) {
        Some(saved) => SecretKey::from_bytes(&saved),
        None => {
            let new = SecretKey::generate();
            entry(KEY)?.set_secret(&new.to_bytes())?;
            new
        }
    };
    let session = read(SESSION)?.and_then(|saved| serde_json::from_slice(&saved).ok());
    Ok((key, session))
}

fn read(name: &str) -> keyring::Result<Option<Vec<u8>>> {
    match entry(name)?.get_secret() {
        Ok(saved) => Ok(Some(saved)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(error) => Err(error),
    }
}

fn write_session(session: Option<&Session>) -> keyring::Result<()> {
    let entry = entry(SESSION)?;
    match session {
        Some(session) => entry.set_secret(&serde_json::to_vec(session).expect("sessions can be written as JSON")),
        None => match entry.delete_credential() {
            Err(keyring::Error::NoEntry) => Ok(()),
            result => result,
        },
    }
}

fn entry(name: &str) -> keyring::Result<Entry> {
    Entry::new(&program_name(), name)
}

/// Development builds keep their own things. `ZESTREL_PROFILE` lets two of them run as two computers.
pub fn program_name() -> String {
    if !cfg!(debug_assertions) {
        return NAME.to_owned();
    }
    match std::env::var("ZESTREL_PROFILE") {
        Ok(profile) => format!("{NAME} Dev {profile}"),
        Err(_) => format!("{NAME} Dev"),
    }
}
