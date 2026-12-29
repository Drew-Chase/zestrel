// Limits on guessing passwords and on sending email.
//
// Each check adds its own row before counting, so requests arriving together see each other and can't slip past at once.

use std::net::{IpAddr, Ipv6Addr};

use actix_web::HttpRequest;
use sqlx::MySqlPool;

use crate::util::http_error::{Error, Result};

const SENDS_PER_MINUTE: i64 = 1;
const SENDS_PER_HOUR: i64 = 5;
const SENDS_PER_DAY: i64 = 10;
const SENDS_PER_IP_HOUR: i64 = 20;

const INVITES_PER_DAY: i64 = 20;

/// From one place. A stranger guessing somewhere else doesn't lock the owner out until the limit below.
const LOGINS_PER_EMAIL_AND_IP_HOUR: i64 = 10;
const LOGINS_PER_EMAIL_HOUR: i64 = 100;
const LOGINS_PER_IP_HOUR: i64 = 60;

/// Guesses at a code from an authenticator app. Three of a million are right at any time.
const CODES_PER_HOUR: i64 = 10;
const CODES_PER_DAY: i64 = 20;

/// Counts an email about to be sent, or refuses it.
pub async fn check_send(pool: &MySqlPool, email: &str, ip: &str) -> Result<()> {
	let id = record(pool, "send", email, ip).await?;
	let (minute, hour, day): (i64, i64, i64) = sqlx::query_as(
		"SELECT COUNT(CASE WHEN created_at > NOW(3) - INTERVAL 1 MINUTE THEN 1 END),
		        COUNT(CASE WHEN created_at > NOW(3) - INTERVAL 1 HOUR THEN 1 END), COUNT(*)
		 FROM attempts WHERE kind = 'send' AND email = ? AND created_at > NOW(3) - INTERVAL 1 DAY",
	)
	.bind(email)
	.fetch_one(pool)
	.await?;
	let from_ip: i64 = sqlx::query_scalar(
		"SELECT COUNT(*) FROM attempts WHERE kind = 'send' AND ip = ? AND created_at > NOW(3) - INTERVAL 1 HOUR",
	)
	.bind(ip)
	.fetch_one(pool)
	.await?;

	let refusal = if day > SENDS_PER_DAY {
		"Too many codes requested. Try again tomorrow."
	} else if hour > SENDS_PER_HOUR || from_ip > SENDS_PER_IP_HOUR {
		"Too many codes requested. Try again in an hour."
	} else if minute > SENDS_PER_MINUTE {
		"We just sent a code. Wait a minute before asking for another."
	} else {
		return Ok(());
	};
	// Asking again too early doesn't make the wait longer.
	forget(pool, id).await?;
	Err(Error::TooManyRequests(refusal.to_string()))
}

/// Counts an invitation, which sends an email to someone who may not know the sender.
pub async fn check_invite(pool: &MySqlPool, sender: &str, ip: &str) -> Result<()> {
	let id = record(pool, "invite", sender, ip).await?;
	let today: i64 = sqlx::query_scalar(
		"SELECT COUNT(*) FROM attempts WHERE kind = 'invite' AND email = ? AND created_at > NOW(3) - INTERVAL 1 DAY",
	)
	.bind(sender)
	.fetch_one(pool)
	.await?;
	if today > INVITES_PER_DAY {
		forget(pool, id).await?;
		return Err(Error::TooManyRequests(
			"You've invited a lot of people today. Try again tomorrow.".to_string(),
		));
	}
	Ok(())
}

/// Counts a password guess before it is checked. Call [`login_succeeded`] when it was right.
pub async fn check_login(pool: &MySqlPool, email: &str, ip: &str) -> Result<()> {
	let id = record(pool, "login", email, ip).await?;
	let (email_total, from_here): (i64, i64) = sqlx::query_as(
		"SELECT COUNT(*), COUNT(CASE WHEN ip = ? THEN 1 END) FROM attempts
		 WHERE kind = 'login' AND email = ? AND created_at > NOW(3) - INTERVAL 1 HOUR",
	)
	.bind(ip)
	.bind(email)
	.fetch_one(pool)
	.await?;
	let from_ip: i64 = sqlx::query_scalar(
		"SELECT COUNT(*) FROM attempts WHERE kind = 'login' AND ip = ? AND created_at > NOW(3) - INTERVAL 1 HOUR",
	)
	.bind(ip)
	.fetch_one(pool)
	.await?;
	if from_here > LOGINS_PER_EMAIL_AND_IP_HOUR || email_total > LOGINS_PER_EMAIL_HOUR || from_ip > LOGINS_PER_IP_HOUR {
		forget(pool, id).await?;
		return Err(Error::TooManyRequests(
			"Too many tries. Wait an hour, or reset your password.".to_string(),
		));
	}
	Ok(())
}

pub async fn login_succeeded(pool: &MySqlPool, email: &str, ip: &str) -> Result<()> {
	sqlx::query("DELETE FROM attempts WHERE kind = 'login' AND email = ? AND ip = ?")
		.bind(email)
		.bind(ip)
		.execute(pool)
		.await?;
	Ok(())
}

/// Counts a guess at a code from an authenticator app before it is checked. Call [`code_succeeded`] when it was right.
pub async fn check_code(pool: &MySqlPool, email: &str, ip: &str) -> Result<()> {
	let id = record(pool, "code", email, ip).await?;
	let (hour, day): (i64, i64) = sqlx::query_as(
		"SELECT COUNT(CASE WHEN created_at > NOW(3) - INTERVAL 1 HOUR THEN 1 END), COUNT(*)
		 FROM attempts WHERE kind = 'code' AND email = ? AND created_at > NOW(3) - INTERVAL 1 DAY",
	)
	.bind(email)
	.fetch_one(pool)
	.await?;
	let wait = if day > CODES_PER_DAY {
		"Try again tomorrow."
	} else if hour > CODES_PER_HOUR {
		"Try again in an hour."
	} else {
		return Ok(());
	};
	forget(pool, id).await?;
	Err(Error::TooManyRequests(format!("Too many wrong codes. {wait}")))
}

pub async fn code_succeeded(pool: &MySqlPool, email: &str) -> Result<()> {
	sqlx::query("DELETE FROM attempts WHERE kind = 'code' AND email = ?")
		.bind(email)
		.execute(pool)
		.await?;
	Ok(())
}

async fn record(pool: &MySqlPool, kind: &str, email: &str, ip: &str) -> Result<u64> {
	let added = sqlx::query("INSERT INTO attempts (kind, email, ip) VALUES (?, ?, ?)")
		.bind(kind)
		.bind(email)
		.bind(ip)
		.execute(pool)
		.await?;
	Ok(added.last_insert_id())
}

async fn forget(pool: &MySqlPool, id: u64) -> Result<()> {
	sqlx::query("DELETE FROM attempts WHERE id = ?")
		.bind(id)
		.execute(pool)
		.await?;
	Ok(())
}

/// Where a request comes from. nginx passes the address in `X-Real-IP`, which is only believed when this machine is who
/// connected.
pub fn client_address(req: &HttpRequest) -> Option<IpAddr> {
	let peer = req.peer_addr()?.ip();
	let forwarded = || req.headers().get("X-Real-IP")?.to_str().ok()?.trim().parse().ok();
	let address = if peer.is_loopback() {
		forwarded().unwrap_or(peer)
	} else {
		peer
	};
	Some(address.to_canonical())
}

/// What limits are counted by. One IPv6 customer usually holds a whole /64, so that counts as one.
pub fn client_group(req: &HttpRequest) -> String {
	client_address(req).map_or_else(|| "unknown".to_string(), group)
}

/// What a sign-in is remembered by. Behind a proxy that doesn't say who is asking, everyone would seem to be this
/// machine and nobody would need a code, so that counts as unknown.
pub fn client_ip(req: &HttpRequest) -> Option<String> {
	client_address(req)
		.filter(|address| !address.is_loopback() || crate::DEBUG)
		.map(group)
}

fn group(address: IpAddr) -> String {
	match address {
		IpAddr::V4(v4) => v4.to_string(),
		IpAddr::V6(v6) => format!("{}/64", Ipv6Addr::from_bits(v6.to_bits() & !u128::from(u64::MAX))),
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use actix_web::test::TestRequest;

	#[test]
	fn forwarded_address_is_only_believed_from_this_machine() {
		let from = |peer: &str| {
			let request = TestRequest::default()
				.peer_addr(peer.parse().unwrap())
				.insert_header(("X-Real-IP", "203.0.113.9"));
			client_group(&request.to_http_request())
		};
		assert_eq!(from("127.0.0.1:5000"), "203.0.113.9");
		assert_eq!(from("198.51.100.7:5000"), "198.51.100.7");
	}

	#[test]
	fn ipv6_neighbors_count_as_one() {
		let group = |address: &str| super::group(address.parse().unwrap());
		assert_eq!(group("2001:db8:1:2:aaaa::1"), group("2001:db8:1:2:bbbb::2"));
		assert_ne!(group("2001:db8:1:2::1"), group("2001:db8:1:3::1"));
	}
}
