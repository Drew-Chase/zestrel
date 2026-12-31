//! This computer's key and sign-in, kept in the system's keychain, or beside a portable program.

use std::fs;
use std::io::Write;
use std::path::Path;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use anyhow::{Context, Result};
use keyring::Entry;
use zestrel_brand::NAME;
use zestrel_client::{Computer, SecretKey};
use zestrel_protocol::Session;

use crate::settings::portable_folder;

const KEY: &str = "computer key";
const SESSION: &str = "session";
#[cfg(target_os = "linux")]
const PERMISSION: &str = "screen permission";

/// Long enough to answer when the system asks for permission. A keychain service that hangs must not block the app.
const LIMIT: Duration = Duration::from_secs(60);

#[derive(Clone)]
pub struct Identity {
    pub computer: Computer,
    /// Without a place for it the user signs in again after each start.
    pub is_kept: bool,
}

impl Identity {
    /// Reads who this computer is and its sign-in. May wait for the user, so call it in the background.
    pub fn open() -> (Self, Option<Session>) {
        let (answer, answered) = mpsc::channel();
        thread::spawn(move || {
            // Nobody listens any more once the limit has passed.
            let _ = answer.send(open());
        });
        let (key, session, is_kept) = match answered.recv_timeout(LIMIT) {
            Ok(Ok((key, session))) => (key, session, true),
            Ok(Err(error)) => {
                tracing::warn!("this computer's key can't be kept: {error:#}");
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
        // Whoever signs in next has to ask for it again.
        #[cfg(target_os = "linux")]
        if session.is_none()
            && let Some(token) = permission()
        {
            if let Err(error) = zestrel_session::forget_permission(&token) {
                tracing::debug!("the desktop keeps its entry: {error:#}");
            }
            keep_permission(None);
        }
        if !self.is_kept {
            return;
        }
        let session = session.map(|session| serde_json::to_vec(session).expect("sessions can be written as JSON"));
        if let Err(error) = write(SESSION, session.as_deref()) {
            tracing::error!("the sign-in was not written down: {error:#}");
        }
    }
}

/// What the desktop gave us to show the screen without asking again. Blocks.
#[cfg(target_os = "linux")]
pub fn permission() -> Option<String> {
    let saved = read(PERMISSION).inspect_err(|error| tracing::warn!("the permission can't be read: {error:#}"));
    String::from_utf8(saved.ok()??).ok()
}

/// Remembers it, or forgets it. Blocks.
#[cfg(target_os = "linux")]
pub fn keep_permission(token: Option<&str>) {
    if let Err(error) = write(PERMISSION, token.map(str::as_bytes)) {
        tracing::error!("the permission was not written down: {error:#}");
    }
}

fn open() -> Result<(SecretKey, Option<Session>)> {
    let key = match read(KEY)?.and_then(|saved| <[u8; 32]>::try_from(saved).ok()) {
        Some(saved) => SecretKey::from_bytes(&saved),
        None => {
            let new = SecretKey::generate();
            write(KEY, Some(&new.to_bytes()))?;
            new
        }
    };
    let session = read(SESSION)?.and_then(|saved| serde_json::from_slice(&saved).ok());
    Ok((key, session))
}

fn read(name: &str) -> Result<Option<Vec<u8>>> {
    if let Some(folder) = portable_folder() {
        return read_file(&folder.join(name));
    }
    match entry(name)?.get_secret() {
        Ok(saved) => Ok(Some(saved)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

/// `None` removes it.
fn write(name: &str, secret: Option<&[u8]>) -> Result<()> {
    if let Some(folder) = portable_folder() {
        return write_file(&folder.join(name), secret);
    }
    let entry = entry(name)?;
    match secret {
        Some(secret) => entry.set_secret(secret)?,
        None => match entry.delete_credential() {
            Err(keyring::Error::NoEntry) => {}
            result => result?,
        },
    }
    Ok(())
}

fn entry(name: &str) -> keyring::Result<Entry> {
    Entry::new(&program_name(), name)
}

fn read_file(path: &Path) -> Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(saved) => Ok(Some(saved)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).with_context(|| path.display().to_string()),
    }
}

fn write_file(path: &Path, secret: Option<&[u8]>) -> Result<()> {
    let Some(secret) = secret else {
        return match fs::remove_file(path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.into()),
            _ => Ok(()),
        };
    };
    let folder = path.parent().context("secrets need a folder")?;
    fs::create_dir_all(folder).with_context(|| folder.display().to_string())?;
    let new = path.with_extension("new");
    // A leftover could be readable by others.
    let _ = fs::remove_file(&new);
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&new).with_context(|| new.display().to_string())?;
    file.write_all(secret)?;
    file.sync_all()?;
    drop(file);
    fs::rename(new, path)?;
    Ok(())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_beside_the_program_come_back() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("data").join(KEY);
        assert_eq!(read_file(&path).unwrap(), None);
        write_file(&path, None).unwrap();
        for secret in [b"one", b"two"] {
            write_file(&path, Some(secret)).unwrap();
            assert_eq!(read_file(&path).unwrap().as_deref(), Some(&secret[..]));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }
        write_file(&path, None).unwrap();
        assert_eq!(read_file(&path).unwrap(), None);
    }
}
