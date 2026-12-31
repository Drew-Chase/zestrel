use std::net::IpAddr;

use sqlx::{MySqlConnection, MySqlPool};
use uuid::Uuid;
use zestrel_protocol::{Device, DeviceProof, MAX_NAME_LENGTH, System};

use crate::util::http_error::{Error, Result};
use crate::util::presence::Presence;
use crate::util::session::Token;

const MAX_DEVICES: i64 = 100;

pub struct Arrival {
	pub device: Uuid,
	/// Whether this account didn't have the computer before.
	pub is_new: bool,
	/// The account and entry this computer was signed in with until now.
	pub before: Option<(Uuid, Uuid)>,
}

/// Puts a computer on an account. It leaves the account it was on before, because it can only belong to one.
pub async fn sign_in(
	db: &mut MySqlConnection,
	user: Uuid,
	key: [u8; 32],
	proof: &DeviceProof,
	token: &Token,
	address: Option<IpAddr>,
) -> Result<Arrival> {
	let address = address.map(|address| address.to_string());
	let before: Option<(Uuid, Uuid)> =
		sqlx::query_as("SELECT user_id, id FROM devices WHERE public_key = ? FOR UPDATE")
			.bind(key.as_slice())
			.fetch_optional(&mut *db)
			.await?;
	if let Some((owner, device)) = before {
		if owner == user {
			// Keeps the name, which may have been chosen by hand.
			sqlx::query(
				"UPDATE devices SET token_hash = ?, operating_system = ?, address = ?, last_seen_at = NOW(3) WHERE id = ?",
			)
			.bind(&token.hash)
			.bind(proof.system.name())
			.bind(address)
			.bind(device)
			.execute(&mut *db)
			.await?;
			return Ok(Arrival {
				device,
				is_new: false,
				before,
			});
		}
		sqlx::query("DELETE FROM devices WHERE id = ?")
			.bind(device)
			.execute(&mut *db)
			.await?;
	}
	let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM devices WHERE user_id = ?")
		.bind(user)
		.fetch_one(&mut *db)
		.await?;
	if count >= MAX_DEVICES {
		return Err(Error::BadRequest(format!(
			"This account already has {MAX_DEVICES} computers. Remove one first."
		)));
	}
	let device = Uuid::new_v4();
	sqlx::query(
		"INSERT INTO devices (id, user_id, public_key, token_hash, name, operating_system, address) VALUES (?, ?, ?, ?, ?, ?, ?)",
	)
	.bind(device)
	.bind(user)
	.bind(key.as_slice())
	.bind(&token.hash)
	.bind(clean_name(&proof.name))
	.bind(proof.system.name())
	.bind(address)
	.execute(&mut *db)
	.await?;
	Ok(Arrival {
		device,
		is_new: true,
		before,
	})
}

/// Makes any name a computer reports usable.
pub fn clean_name(name: &str) -> String {
	let name: String = name.chars().filter(|c| !c.is_control()).collect();
	let name: String = name.trim().chars().take(MAX_NAME_LENGTH).collect();
	if name.is_empty() { "Computer".to_string() } else { name }
}

/// Without `shared_with` and `limits`, which [`friends::overview`](crate::util::friends::overview) adds.
pub async fn list(pool: &MySqlPool, presence: &Presence, user: Uuid) -> Result<Vec<Device>> {
	#[derive(sqlx::FromRow)]
	struct Row {
		id: Uuid,
		name: String,
		operating_system: String,
		public_key: Vec<u8>,
		address: Option<String>,
		last_seen: i64,
	}
	let rows: Vec<Row> = sqlx::query_as(
		"SELECT id, name, operating_system, public_key, address, CAST(UNIX_TIMESTAMP(last_seen_at) AS SIGNED) AS last_seen
		 FROM devices WHERE user_id = ? ORDER BY created_at, id",
	)
	.bind(user)
	.fetch_all(pool)
	.await?;
	let devices = rows.into_iter().map(|row| Device {
		online: presence.is_online(user, row.id),
		accepts_sessions: presence.accepts_sessions(user, row.id),
		id: row.id,
		name: row.name,
		system: System::from_name(&row.operating_system),
		key: data_encoding::HEXLOWER.encode(&row.public_key),
		address: row.address,
		last_seen: row.last_seen,
		shared_with: Vec::new(),
		limits: Vec::new(),
	});
	Ok(devices.collect())
}

pub async fn seen(pool: &MySqlPool, device: Uuid, address: Option<IpAddr>) -> Result<()> {
	sqlx::query("UPDATE devices SET last_seen_at = NOW(3), address = ? WHERE id = ?")
		.bind(address.map(|address| address.to_string()))
		.bind(device)
		.execute(pool)
		.await?;
	Ok(())
}

pub async fn rename(pool: &MySqlPool, presence: &Presence, user: Uuid, device: Uuid, name: &str) -> Result<()> {
	sqlx::query("UPDATE devices SET name = ? WHERE id = ? AND user_id = ?")
		.bind(name)
		.bind(device)
		.bind(user)
		.execute(pool)
		.await?;
	// MySQL doesn't count rows that already had the name, so look instead.
	let exists: Option<i32> = sqlx::query_scalar("SELECT 1 FROM devices WHERE id = ? AND user_id = ?")
		.bind(device)
		.bind(user)
		.fetch_optional(pool)
		.await?;
	exists.ok_or_else(not_found)?;
	presence.changed(user);
	Ok(())
}

pub async fn remove(pool: &MySqlPool, presence: &Presence, user: Uuid, device: Uuid) -> Result<()> {
	let removed = sqlx::query("DELETE FROM devices WHERE id = ? AND user_id = ?")
		.bind(device)
		.bind(user)
		.execute(pool)
		.await?;
	if removed.rows_affected() == 0 {
		return Err(not_found());
	}
	presence.signed_out(user, device);
	Ok(())
}

fn not_found() -> Error {
	Error::NotFound("That computer isn't on your account.".to_string())
}
