// The system host of a computer: a second program there, which only the account's own computers reach. An admin of the
// computer sets it up with a ticket that its app asked for.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use data_encoding::HEXLOWER;
use iroh_base::{PublicKey, Signature};
use sqlx::MySqlPool;
use uuid::Uuid;
use zestrel_protocol::{Account, NewHost, Session, host_message};

use crate::util::http_error::{Error, Result};
use crate::util::session::{SignedIn, Token};

/// Long enough to answer Windows' question for an admin.
const LIFETIME: Duration = Duration::from_secs(5 * 60);

/// Tickets that weren't used yet. In memory, like presence.
#[derive(Clone, Default)]
pub struct Tickets(Arc<Mutex<HashMap<String, (Uuid, Instant)>>>);

impl Tickets {
	pub fn issue(&self, device: Uuid) -> String {
		self.issue_at(device, Instant::now())
	}

	fn issue_at(&self, device: Uuid, now: Instant) -> String {
		let ticket = HEXLOWER.encode(&rand::random::<[u8; 32]>());
		let mut tickets = self.0.lock().unwrap_or_else(|e| e.into_inner());
		// Only the newest one of each computer counts, so there are never more than computers.
		tickets.retain(|_, (owner, until)| *owner != device && *until > now);
		tickets.insert(ticket.clone(), (device, now + LIFETIME));
		ticket
	}

	/// Each works once.
	fn redeem(&self, ticket: &str, now: Instant) -> Option<Uuid> {
		let mut tickets = self.0.lock().unwrap_or_else(|e| e.into_inner());
		let (device, until) = tickets.remove(ticket)?;
		(until > now).then_some(device)
	}
}

/// Gives a computer its system host, instead of the one it had.
pub async fn add(pool: &MySqlPool, tickets: &Tickets, new: &NewHost) -> Result<(Uuid, Session)> {
	let key = signed_by(new).ok_or_else(|| Error::BadRequest("This computer's key isn't valid.".to_string()))?;
	let device = tickets
		.redeem(&new.ticket, Instant::now())
		.ok_or_else(|| Error::BadRequest("That took too long. Please try again.".to_string()))?;
	let (user, email): (Uuid, String) =
		sqlx::query_as("SELECT u.id, u.email FROM devices d JOIN users u ON u.id = d.user_id WHERE d.id = ?")
			.bind(device)
			.fetch_optional(pool)
			.await?
			.ok_or_else(|| Error::BadRequest("That computer signed out.".to_string()))?;
	let token = Token::new();
	sqlx::query(
		"INSERT INTO hosts (device_id, public_key, token_hash) VALUES (?, ?, ?) AS new
		 ON DUPLICATE KEY UPDATE public_key = new.public_key, token_hash = new.token_hash",
	)
	.bind(device)
	.bind(key.as_slice())
	.bind(&token.hash)
	.execute(pool)
	.await?;
	let session = Session {
		token: token.text,
		device,
		account: Account { email },
	};
	Ok((user, session))
}

pub async fn remove(pool: &MySqlPool, device: Uuid) -> Result<()> {
	sqlx::query("DELETE FROM hosts WHERE device_id = ?")
		.bind(device)
		.execute(pool)
		.await?;
	Ok(())
}

pub async fn key(pool: &MySqlPool, device: Uuid) -> Result<Option<Vec<u8>>> {
	let key = sqlx::query_scalar("SELECT public_key FROM hosts WHERE device_id = ?");
	Ok(key.bind(device).fetch_optional(pool).await?)
}

/// Whether this token still belongs to a host. Another one may have taken its place.
pub async fn is_current(pool: &MySqlPool, token: &str) -> Result<bool> {
	Ok(find(pool, token).await?.is_some())
}

/// The computer whose system host has this token.
pub async fn find(pool: &MySqlPool, token: &str) -> Result<Option<SignedIn>> {
	let found = sqlx::query_as(
		"SELECT d.id AS device_id, d.user_id, u.email FROM hosts h
		 JOIN devices d ON d.id = h.device_id JOIN users u ON u.id = d.user_id WHERE h.token_hash = ?",
	);
	Ok(found
		.bind(crate::util::session::hash(token))
		.fetch_optional(pool)
		.await?)
}

fn signed_by(new: &NewHost) -> Option<[u8; 32]> {
	let decode = |text: &str| HEXLOWER.decode(text.as_bytes()).ok();
	let key: [u8; 32] = decode(&new.key)?.try_into().ok()?;
	let signature: [u8; 64] = decode(&new.signature)?.try_into().ok()?;
	PublicKey::from_bytes(&key)
		.ok()?
		.verify(&host_message(&new.ticket), &Signature::from_bytes(&signature))
		.ok()?;
	Some(key)
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn tickets_work_once_and_not_for_long() {
		let tickets = Tickets::default();
		let (now, device) = (Instant::now(), Uuid::new_v4());
		let old = tickets.issue_at(device, now);
		let ticket = tickets.issue_at(device, now);
		assert_eq!(tickets.redeem(&old, now), None);
		assert_eq!(tickets.redeem(&ticket, now), Some(device));
		assert_eq!(tickets.redeem(&ticket, now), None);
		let late = tickets.issue_at(device, now);
		assert_eq!(tickets.redeem(&late, now + LIFETIME), None);
	}
}
