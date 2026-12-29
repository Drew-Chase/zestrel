// Passwords and email codes are stored as argon2id hashes.

use std::sync::LazyLock;

use actix_web::web;
use argon2::{Argon2, PasswordHash, PasswordHasher, PasswordVerifier};
use color_eyre::eyre::eyre;
use tokio::sync::Semaphore;
use zestrel_protocol::{MAX_PASSWORD_LENGTH, MIN_PASSWORD_LENGTH};

use crate::util::http_error::{Error, Result};

/// Each hash takes about 19 MB of memory, so a flood of sign-ins waits in line instead of using it all up.
static TURNS: LazyLock<Semaphore> =
	LazyLock::new(|| Semaphore::new(std::thread::available_parallelism().map_or(2, |cores| cores.get())));

/// Compared with when there is no account, so that takes as long as a wrong password.
static NOBODY: LazyLock<String> =
	LazyLock::new(|| hash_now(&rand::random::<u128>().to_string()).expect("argon2 works"));

pub fn check_strength(password: &str) -> Result<()> {
	let length = password.chars().count();
	if length < MIN_PASSWORD_LENGTH {
		return Err(Error::BadRequest(format!(
			"Use at least {MIN_PASSWORD_LENGTH} characters for your password."
		)));
	}
	if length > MAX_PASSWORD_LENGTH {
		return Err(Error::BadRequest(format!(
			"Use at most {MAX_PASSWORD_LENGTH} characters for your password."
		)));
	}
	Ok(())
}

pub async fn hash(secret: String) -> Result<String> {
	Ok(in_turn(move || hash_now(&secret)).await??)
}

/// `stored` is `None` when there is nothing to compare with. The answer is then always no, after the same time.
pub async fn matches(secret: String, stored: Option<String>) -> Result<bool> {
	in_turn(move || {
		let exists = stored.is_some();
		let stored = stored.unwrap_or_else(|| NOBODY.clone());
		let is_right = PasswordHash::new(&stored)
			.is_ok_and(|stored| Argon2::default().verify_password(secret.as_bytes(), &stored).is_ok());
		is_right && exists
	})
	.await
}

/// Runs slow work off the request threads.
async fn in_turn<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Result<T> {
	let _turn = TURNS.acquire().await.map_err(|e| Error::Internal(e.into()))?;
	web::block(work).await.map_err(|e| Error::Internal(eyre!("{e}")))
}

fn hash_now(secret: &str) -> color_eyre::Result<String> {
	let hashed = Argon2::default()
		.hash_password(secret.as_bytes())
		.map_err(|e| eyre!("argon2 failed: {e}"))?;
	Ok(hashed.to_string())
}
