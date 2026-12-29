// A computer is known by its public key. To sign in, it signs a challenge to show that the key is its own.

use chrono::Utc;
use data_encoding::HEXLOWER;
use hmac::{Hmac, KeyInit, Mac};
use iroh_base::{PublicKey, Signature};
use sha2::Sha256;
use zestrel_protocol::{DeviceProof, proof_message};

use crate::util::http_error::{Error, Result};

const LIFETIME_SECONDS: i64 = 120;
const TIME_LENGTH: usize = 8;
const NONCE_LENGTH: usize = 16;

/// Makes challenges and recognizes them later without keeping a list. A restart only voids those still in use.
#[derive(Clone)]
pub struct Challenges {
	secret: [u8; 32],
}

impl Challenges {
	pub fn new() -> Self {
		Self { secret: rand::random() }
	}

	pub fn issue(&self) -> String {
		self.issue_at(Utc::now().timestamp())
	}

	fn issue_at(&self, now: i64) -> String {
		let mut challenge = now.to_be_bytes().to_vec();
		challenge.extend(rand::random::<[u8; NONCE_LENGTH]>());
		let tag = self.mac(&challenge).finalize().into_bytes();
		challenge.extend(tag);
		HEXLOWER.encode(&challenge)
	}

	/// Returns the computer's public key when it signed one of our challenges for this account.
	pub fn check(&self, proof: &DeviceProof, email: &str) -> Result<[u8; 32]> {
		if !self.is_fresh(&proof.challenge) {
			return Err(Error::BadRequest("That took too long. Please try again.".to_string()));
		}
		signed_by(proof, email).ok_or_else(|| Error::BadRequest("This computer's key isn't valid.".to_string()))
	}

	fn is_fresh(&self, challenge: &str) -> bool {
		let Ok(challenge) = HEXLOWER.decode(challenge.as_bytes()) else {
			return false;
		};
		let Some((content, tag)) = challenge.split_at_checked(TIME_LENGTH + NONCE_LENGTH) else {
			return false;
		};
		if self.mac(content).verify_slice(tag).is_err() {
			return false;
		}
		let Some(time) = content.first_chunk::<TIME_LENGTH>() else {
			return false;
		};
		(0..=LIFETIME_SECONDS).contains(&(Utc::now().timestamp() - i64::from_be_bytes(*time)))
	}

	fn mac(&self, content: &[u8]) -> Hmac<Sha256> {
		let mut mac = Hmac::<Sha256>::new_from_slice(&self.secret).expect("any length works");
		mac.update(content);
		mac
	}
}

fn signed_by(proof: &DeviceProof, email: &str) -> Option<[u8; 32]> {
	let key: [u8; 32] = HEXLOWER.decode(proof.key.as_bytes()).ok()?.try_into().ok()?;
	let signature: [u8; Signature::LENGTH] = HEXLOWER.decode(proof.signature.as_bytes()).ok()?.try_into().ok()?;
	PublicKey::from_bytes(&key)
		.ok()?
		.verify(
			&proof_message(&proof.challenge, email),
			&Signature::from_bytes(&signature),
		)
		.ok()?;
	Some(key)
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn challenges_expire_and_cannot_be_made_up() {
		let ours = Challenges::new();
		assert!(ours.is_fresh(&ours.issue()));
		assert!(!Challenges::new().is_fresh(&ours.issue()));
		let now = Utc::now().timestamp();
		assert!(!ours.is_fresh(&ours.issue_at(now - LIFETIME_SECONDS - 1)));
		assert!(!ours.is_fresh(&ours.issue_at(now + 60)));
		for bad in ["", "00", "not hexadecimal"] {
			assert!(!ours.is_fresh(bad));
		}
	}
}
