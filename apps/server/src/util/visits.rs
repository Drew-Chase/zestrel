// Who may start a session with which computer: every computer of the same account, and those of friends it is shared
// with.

use data_encoding::HEXLOWER;
use sqlx::MySqlPool;
use uuid::Uuid;
use zestrel_protocol::{Control, RelayPass, Visitor};

use crate::util::config::RelaySettings;
use crate::util::http_error::{Error, Result};

/// The visiting computer, or `None` when it may not use the host.
pub async fn visitor(pool: &MySqlPool, visitor: Uuid, host: Uuid) -> Result<Option<Visitor>> {
	let found: Option<(Vec<u8>, String, String, bool, bool)> = sqlx::query_as(
		"SELECT v.public_key, v.name, u.email,
		        v.user_id = h.user_id OR s.mouse, v.user_id = h.user_id OR s.keyboard
		 FROM devices v JOIN users u ON u.id = v.user_id JOIN devices h ON h.id = ?
		 LEFT JOIN shares s ON s.device_id = h.id AND s.friend_id = v.user_id
		 WHERE v.id = ? AND v.id <> h.id AND (v.user_id = h.user_id OR s.device_id IS NOT NULL)",
	)
	.bind(host)
	.bind(visitor)
	.fetch_optional(pool)
	.await?;
	Ok(found.map(|(key, name, owner, mouse, keyboard)| Visitor {
		device: visitor,
		key: HEXLOWER.encode(&key),
		name,
		owner,
		control: Control { mouse, keyboard },
	}))
}

/// The account and the key of a computer.
pub async fn host(pool: &MySqlPool, device: Uuid) -> Result<(Uuid, Vec<u8>)> {
	sqlx::query_as("SELECT user_id, public_key FROM devices WHERE id = ?")
		.bind(device)
		.fetch_optional(pool)
		.await?
		.ok_or_else(not_found)
}

/// Lets a computer use the relay.
pub async fn relay_pass(pool: &MySqlPool, relay: &RelaySettings, device: Uuid) -> Result<RelayPass> {
	let (_, key) = host(pool, device).await?;
	Ok(relay_pass_for(relay, &key))
}

pub fn relay_pass_for(relay: &RelaySettings, key: &[u8]) -> RelayPass {
	RelayPass {
		url: relay.url.clone(),
		token: relay.passes.issue(key),
	}
}

/// The same for computers that don't exist, so nobody can find out about others'.
pub fn not_found() -> Error {
	Error::NotFound("You can't use that computer.".to_string())
}
