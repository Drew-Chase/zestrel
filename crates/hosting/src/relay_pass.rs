//! The API gives each signed-in computer a pass for the relay. The relay checks it without asking the API.

use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Result, bail, ensure};
use data_encoding::HEXLOWER;
use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;

const MIN_SECRET_LENGTH: usize = 32;
const LIFETIME_SECONDS: u64 = 24 * 60 * 60;
const TIME_LENGTH: usize = 8;

#[derive(Clone)]
pub struct RelayPasses {
    secret: Vec<u8>,
}

impl std::fmt::Debug for RelayPasses {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("RelayPasses")
    }
}

impl RelayPasses {
    /// `secret` is the setting `RELAY_ACCESS_TOKEN`, which the API and the relay share.
    pub fn new(secret: Option<String>, debug: bool) -> Result<Self> {
        let secret = match secret {
            Some(secret) => secret,
            None if debug => "development".to_owned(),
            None => bail!("Can't start, RELAY_ACCESS_TOKEN is not set"),
        };
        ensure!(
            debug || secret.len() >= MIN_SECRET_LENGTH,
            "RELAY_ACCESS_TOKEN must be at least {MIN_SECRET_LENGTH} characters"
        );
        Ok(Self {
            secret: secret.into_bytes(),
        })
    }

    /// Only works for the computer with this public key.
    pub fn issue(&self, key: &[u8]) -> String {
        self.issue_until(now() + LIFETIME_SECONDS, key)
    }

    fn issue_until(&self, end: u64, key: &[u8]) -> String {
        let mut pass = end.to_be_bytes().to_vec();
        pass.extend(self.mac(&pass, key).finalize().into_bytes());
        HEXLOWER.encode(&pass)
    }

    /// The relay has already made sure that the computer holds this key.
    pub fn is_valid(&self, pass: &str, key: &[u8]) -> bool {
        let Ok(pass) = HEXLOWER.decode(pass.as_bytes()) else {
            return false;
        };
        let Some((end, tag)) = pass.split_first_chunk::<TIME_LENGTH>() else {
            return false;
        };
        self.mac(end, key).verify_slice(tag).is_ok() && now() < u64::from_be_bytes(*end)
    }

    fn mac(&self, end: &[u8], key: &[u8]) -> Hmac<Sha256> {
        let mut mac = Hmac::<Sha256>::new_from_slice(&self.secret).expect("any length works");
        mac.update(b"zestrel relay pass 1");
        mac.update(end);
        mac.update(key);
        mac
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passes_are_personal_and_expire() {
        let passes = RelayPasses::new(None, true).unwrap();
        let pass = passes.issue(b"mine");
        assert!(passes.is_valid(&pass, b"mine"));
        assert!(!passes.is_valid(&pass, b"yours"));
        assert!(!passes.is_valid(&passes.issue_until(now(), b"mine"), b"mine"));
        let other = RelayPasses::new(Some("another secret".to_owned()), true).unwrap();
        assert!(!other.is_valid(&pass, b"mine"));
        for bad in ["", "00", "nonsense"] {
            assert!(!passes.is_valid(bad, b"mine"));
        }
    }

    #[test]
    fn releases_need_a_long_secret() {
        assert!(RelayPasses::new(None, false).is_err());
        assert!(RelayPasses::new(Some("short".to_owned()), false).is_err());
    }
}
