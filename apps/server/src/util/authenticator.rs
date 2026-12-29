// Codes from an authenticator app (RFC 6238), and the recovery codes for when the phone is gone.

use chrono::Utc;
use data_encoding::BASE32_NOPAD;
use hmac::{Hmac, KeyInit, Mac};
use sha1::Sha1;
use sha2::{Digest, Sha256};
use sqlx::{MySqlConnection, MySqlPool};
use uuid::Uuid;
use zestrel_protocol::NewAuthenticator;

use crate::util::http_error::{Error, Result};

const STEP_SECONDS: i64 = 30;
/// Steps before and after now that count too, because clocks differ.
const TOLERANCE: i64 = 1;
const RECOVERY_CODES: usize = 8;

pub async fn is_on(db: &mut MySqlConnection, user: Uuid) -> Result<bool> {
	let found: Option<i32> = sqlx::query_scalar("SELECT 1 FROM authenticators WHERE user_id = ? AND confirmed")
		.bind(user)
		.fetch_optional(db)
		.await?;
	Ok(found.is_some())
}

/// Makes a new secret. It counts once [`confirm`] has seen a code made with it.
pub async fn start(pool: &MySqlPool, user: Uuid, email: &str) -> Result<NewAuthenticator> {
	let secret: [u8; 20] = rand::random();
	let mut db = pool.begin().await?;
	sqlx::query("DELETE FROM authenticators WHERE user_id = ? AND NOT confirmed")
		.bind(user)
		.execute(&mut *db)
		.await?;
	let added = sqlx::query("INSERT IGNORE INTO authenticators (user_id, secret) VALUES (?, ?)")
		.bind(user)
		.bind(secret.as_slice())
		.execute(&mut *db)
		.await?;
	if added.rows_affected() == 0 {
		return Err(Error::BadRequest(
			"You already use an authenticator app. Turn it off first.".to_string(),
		));
	}
	db.commit().await?;
	let secret = BASE32_NOPAD.encode(&secret);
	Ok(NewAuthenticator {
		uri: format!(
			"otpauth://totp/Zestrel:{}?secret={secret}&issuer=Zestrel",
			percent_encode(email)
		),
		secret,
	})
}

/// Turns the app on when the code is right, and returns the recovery codes. They are shown this once.
pub async fn confirm(pool: &MySqlPool, user: Uuid, code: &str) -> Result<Vec<String>> {
	let mut db = pool.begin().await?;
	let secret: Option<Vec<u8>> =
		sqlx::query_scalar("SELECT secret FROM authenticators WHERE user_id = ? AND NOT confirmed FOR UPDATE")
			.bind(user)
			.fetch_optional(&mut *db)
			.await?;
	let secret = secret.ok_or_else(|| Error::BadRequest("Start setting up the app again.".to_string()))?;
	let step = matching_step(&secret, code, Utc::now().timestamp()).ok_or_else(wrong_code)?;
	sqlx::query("UPDATE authenticators SET confirmed = TRUE, last_step = ? WHERE user_id = ?")
		.bind(step)
		.bind(user)
		.execute(&mut *db)
		.await?;
	let mut codes = Vec::new();
	for _ in 0..RECOVERY_CODES {
		let code = BASE32_NOPAD.encode(&rand::random::<[u8; 10]>());
		sqlx::query("INSERT INTO recovery_codes (user_id, code_hash) VALUES (?, ?)")
			.bind(user)
			.bind(hash(&code))
			.execute(&mut *db)
			.await?;
		codes.push(format!(
			"{}-{}-{}-{}",
			&code[..4],
			&code[4..8],
			&code[8..12],
			&code[12..]
		));
	}
	db.commit().await?;
	Ok(codes)
}

/// Uses up a code from the app, or a recovery code. Count the guess first, with
/// [`limits::check_code`](crate::util::limits::check_code).
pub async fn use_code(db: &mut MySqlConnection, user: Uuid, code: &str) -> Result<()> {
	let code: String = code.chars().filter(char::is_ascii_alphanumeric).collect();
	if code.len() != 6 {
		let used = sqlx::query("DELETE FROM recovery_codes WHERE user_id = ? AND code_hash = ?")
			.bind(user)
			.bind(hash(&code.to_uppercase()))
			.execute(db)
			.await?;
		return if used.rows_affected() == 1 {
			Ok(())
		} else {
			Err(wrong_code())
		};
	}
	let secret: Option<Vec<u8>> =
		sqlx::query_scalar("SELECT secret FROM authenticators WHERE user_id = ? AND confirmed")
			.bind(user)
			.fetch_optional(&mut *db)
			.await?;
	let step = secret
		.and_then(|secret| matching_step(&secret, &code, Utc::now().timestamp()))
		.ok_or_else(wrong_code)?;
	// Someone who watched the code being typed can't use it again.
	let used = sqlx::query("UPDATE authenticators SET last_step = ? WHERE user_id = ? AND last_step < ?")
		.bind(step)
		.bind(user)
		.bind(step)
		.execute(db)
		.await?;
	if used.rows_affected() == 1 {
		Ok(())
	} else {
		Err(wrong_code())
	}
}

pub async fn remove(db: &mut MySqlConnection, user: Uuid) -> Result<()> {
	sqlx::query("DELETE FROM authenticators WHERE user_id = ?")
		.bind(user)
		.execute(db)
		.await?;
	Ok(())
}

pub async fn recovery_codes_left(pool: &MySqlPool, user: Uuid) -> Result<i64> {
	Ok(
		sqlx::query_scalar("SELECT COUNT(*) FROM recovery_codes WHERE user_id = ?")
			.bind(user)
			.fetch_one(pool)
			.await?,
	)
}

fn wrong_code() -> Error {
	Error::BadRequest("That code is wrong or was already used.".to_string())
}

/// They are random enough that a plain hash can't be turned back.
fn hash(code: &str) -> Vec<u8> {
	Sha256::digest(code).to_vec()
}

fn matching_step(secret: &[u8], code: &str, now: i64) -> Option<i64> {
	let code: String = code.split_whitespace().collect();
	let step = now / STEP_SECONDS;
	(step - TOLERANCE..=step + TOLERANCE).find(|step| code_at(secret, *step) == code)
}

fn code_at(secret: &[u8], step: i64) -> String {
	let mut mac = Hmac::<Sha1>::new_from_slice(secret).expect("any length works");
	mac.update(&step.to_be_bytes());
	let digest = mac.finalize().into_bytes();
	let start = usize::from(digest[19] & 15);
	let number = u32::from_be_bytes([
		digest[start] & 127,
		digest[start + 1],
		digest[start + 2],
		digest[start + 3],
	]);
	format!("{:06}", number % 1_000_000)
}

#[cfg(test)]
pub fn current_code(secret: &str, steps_ahead: i64) -> String {
	let secret = BASE32_NOPAD.decode(secret.as_bytes()).unwrap();
	code_at(&secret, Utc::now().timestamp() / STEP_SECONDS + steps_ahead)
}

fn percent_encode(text: &str) -> String {
	let mut encoded = String::new();
	for byte in text.bytes() {
		match byte {
			b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'.' | b'-' | b'_' | b'@' => encoded.push(char::from(byte)),
			_ => encoded.push_str(&format!("%{byte:02X}")),
		}
	}
	encoded
}

#[cfg(test)]
mod tests {
	use super::*;

	/// The examples in RFC 6238, shortened to six digits.
	#[test]
	fn codes_match_the_standard() {
		let secret = b"12345678901234567890";
		for (time, code) in [
			(59, "287082"),
			(1_111_111_109, "081804"),
			(1_234_567_890, "005924"),
			(20_000_000_000, "353130"),
		] {
			assert_eq!(code_at(secret, time / STEP_SECONDS), code);
		}
	}

	#[test]
	fn clocks_may_differ_a_little() {
		let secret = b"12345678901234567890";
		assert_eq!(matching_step(secret, "287 082", 59 + 30), Some(1));
		assert_eq!(matching_step(secret, "287082", 59 - 30), Some(1));
		assert_eq!(matching_step(secret, "287082", 59 + 61), None);
	}

	#[test]
	fn addresses_cannot_change_the_link() {
		assert_eq!(
			percent_encode("a+b&secret=x@example.com"),
			"a%2Bb%26secret%3Dx@example.com"
		);
	}
}
