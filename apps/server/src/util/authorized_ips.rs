// The addresses an account has signed in from with a code. There, the password is enough.

use sqlx::{MySqlConnection, MySqlPool};
use uuid::Uuid;
use zestrel_protocol::AuthorizedIp;

use crate::util::http_error::{Error, Result};

/// `ip` is `None` when the visitor's address isn't known. Then a code is always needed.
pub async fn is_authorized(db: &mut MySqlConnection, user: Uuid, ip: Option<&str>) -> Result<bool> {
	let found: Option<i32> = sqlx::query_scalar(
		"SELECT 1 FROM authorized_ips WHERE user_id = ? AND ip = ? AND last_login_at > NOW(3) - INTERVAL 90 DAY",
	)
	.bind(user)
	.bind(ip)
	.fetch_optional(db)
	.await?;
	Ok(found.is_some())
}

/// Remembers a sign-in, which starts the 90 days again.
pub async fn authorize(db: &mut MySqlConnection, user: Uuid, ip: Option<&str>) -> Result<()> {
	let Some(ip) = ip else { return Ok(()) };
	sqlx::query(
		"INSERT INTO authorized_ips (id, user_id, ip) VALUES (?, ?, ?)
		 ON DUPLICATE KEY UPDATE last_login_at = NOW(3)",
	)
	.bind(Uuid::new_v4())
	.bind(user)
	.bind(ip)
	.execute(db)
	.await?;
	Ok(())
}

pub async fn list(pool: &MySqlPool, user: Uuid) -> Result<Vec<AuthorizedIp>> {
	let rows: Vec<(Uuid, String, i64)> = sqlx::query_as(
		"SELECT id, ip, CAST(UNIX_TIMESTAMP(last_login_at) AS SIGNED) FROM authorized_ips
		 WHERE user_id = ? AND last_login_at > NOW(3) - INTERVAL 90 DAY ORDER BY last_login_at DESC, id",
	)
	.bind(user)
	.fetch_all(pool)
	.await?;
	let ips = rows
		.into_iter()
		.map(|(id, ip, last_login)| AuthorizedIp { id, ip, last_login });
	Ok(ips.collect())
}

pub async fn forget(pool: &MySqlPool, user: Uuid, id: Uuid) -> Result<()> {
	let removed = sqlx::query("DELETE FROM authorized_ips WHERE id = ? AND user_id = ?")
		.bind(id)
		.bind(user)
		.execute(pool)
		.await?;
	if removed.rows_affected() == 0 {
		return Err(Error::NotFound("That address isn't on your account.".to_string()));
	}
	Ok(())
}

pub async fn forget_all(db: &mut MySqlConnection, user: Uuid) -> Result<()> {
	sqlx::query("DELETE FROM authorized_ips WHERE user_id = ?")
		.bind(user)
		.execute(db)
		.await?;
	Ok(())
}
