// Six-digit codes sent by email. Each belongs to the request that asked for it, by id.

use sqlx::MySqlPool;
use uuid::Uuid;

use crate::util::http_error::{Error, Result};
use crate::util::password;

/// Wrong guesses allowed at one code.
const MAX_ATTEMPTS: u8 = 5;

#[derive(Clone, Copy)]
pub enum Purpose {
	Register,
	Reset,
	Login,
}

impl Purpose {
	fn name(self) -> &'static str {
		match self {
			Self::Register => "register",
			Self::Reset => "reset",
			Self::Login => "login",
		}
	}
}

pub struct NewCode {
	pub id: Uuid,
	pub code: String,
}

#[derive(sqlx::FromRow)]
pub struct UsedCode {
	pub email: String,
	pub password_hash: Option<String>,
}

pub async fn create(pool: &MySqlPool, purpose: Purpose, email: &str, password_hash: Option<&str>) -> Result<NewCode> {
	let code = format!("{:06}", rand::random_range(0..1_000_000));
	let code_hash = password::hash(code.clone()).await?;
	let id = Uuid::new_v4();
	sqlx::query(
		"INSERT INTO email_codes (id, purpose, email, code_hash, password_hash, expires_at)
		 VALUES (?, ?, ?, ?, ?, NOW(3) + INTERVAL 15 MINUTE)",
	)
	.bind(id)
	.bind(purpose.name())
	.bind(email)
	.bind(code_hash)
	.bind(password_hash)
	.execute(pool)
	.await?;
	Ok(NewCode { id, code })
}

/// Checks a code without using it up, and returns the address it was sent to.
pub async fn check(pool: &MySqlPool, purpose: Purpose, id: Uuid, code: &str) -> Result<UsedCode> {
	let wrong = || Error::BadRequest("That code is wrong or has expired.".to_string());
	// The guess is counted before it is checked, so guesses arriving together all count.
	let counted = sqlx::query(
		"UPDATE email_codes SET attempts = attempts + 1
		 WHERE id = ? AND purpose = ? AND expires_at > NOW(3) AND attempts < ?",
	)
	.bind(id)
	.bind(purpose.name())
	.bind(MAX_ATTEMPTS)
	.execute(pool)
	.await?;
	if counted.rows_affected() == 0 {
		return Err(wrong());
	}
	let (hash,): (String,) = sqlx::query_as("SELECT code_hash FROM email_codes WHERE id = ?")
		.bind(id)
		.fetch_optional(pool)
		.await?
		.ok_or_else(wrong)?;
	if !password::matches(code.trim().to_string(), Some(hash)).await? {
		return Err(wrong());
	}
	sqlx::query_as("SELECT email, password_hash FROM email_codes WHERE id = ?")
		.bind(id)
		.fetch_optional(pool)
		.await?
		.ok_or_else(wrong)
}

/// Uses up every code of this kind for the address. Returns false when another request was faster.
pub async fn use_up(db: &mut sqlx::MySqlConnection, purpose: Purpose, id: Uuid, email: &str) -> Result<bool> {
	let used = sqlx::query("DELETE FROM email_codes WHERE id = ?")
		.bind(id)
		.execute(&mut *db)
		.await?;
	sqlx::query("DELETE FROM email_codes WHERE email = ? AND purpose = ?")
		.bind(email)
		.bind(purpose.name())
		.execute(&mut *db)
		.await?;
	Ok(used.rows_affected() == 1)
}
