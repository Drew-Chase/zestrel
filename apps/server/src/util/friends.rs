// Friends and what is shared with them. Being friends alone gives access to nothing: each computer is shared one by one.

use sqlx::{MySqlConnection, MySqlPool};
use uuid::Uuid;
use zestrel_protocol::{Control, Friend, FriendRequest, Limit, Overview, SharedDevice, System};

use crate::util::devices;
use crate::util::http_error::{Error, Result};
use crate::util::presence::Presence;
use crate::util::session::SignedIn;

const MAX_FRIENDS: i64 = 100;
const MAX_REQUESTS: i64 = 50;

/// Everything the app shows about an account.
pub async fn overview(pool: &MySqlPool, presence: &Presence, user: &SignedIn) -> Result<Overview> {
	let friends: Vec<(Uuid, String)> = sqlx::query_as(
		"SELECT u.id, u.email FROM friendships f JOIN users u ON u.id = f.friend_id
		 WHERE f.user_id = ? ORDER BY u.email",
	)
	.bind(user.user_id)
	.fetch_all(pool)
	.await?;
	// Before reading on, so that anything a friend changes from here on leads to another look.
	presence.watch(user.user_id, friends.iter().map(|(id, _)| *id).collect());

	let shares: Vec<(Uuid, Uuid, bool, bool)> = sqlx::query_as(
		"SELECT device_id, friend_id, mouse, keyboard FROM shares WHERE owner_id = ? ORDER BY friend_id",
	)
	.bind(user.user_id)
	.fetch_all(pool)
	.await?;
	let mut devices = devices::list(pool, presence, user.user_id).await?;
	for device in &mut devices {
		for (_, friend, mouse, keyboard) in shares.iter().filter(|(id, ..)| *id == device.id) {
			let (friend, control) = (
				*friend,
				Control {
					mouse: *mouse,
					keyboard: *keyboard,
				},
			);
			device.shared_with.push(friend);
			if control != Control::ALL {
				device.limits.push(Limit { friend, control });
			}
		}
		device.shared_with.sort();
	}
	Ok(Overview {
		devices,
		shared: shared_with(pool, presence, user.user_id).await?,
		friends: friends.into_iter().map(|(id, email)| Friend { id, email }).collect(),
		received: requests(
			pool,
			"SELECT r.id, u.email FROM friend_requests r JOIN users u ON u.id = r.sender_id
			 JOIN users me ON me.email = r.email WHERE me.id = ? AND NOT r.declined ORDER BY r.created_at, r.id",
			user.user_id,
		)
		.await?,
		sent: requests(
			pool,
			"SELECT id, email FROM friend_requests WHERE sender_id = ? AND NOT withdrawn ORDER BY created_at, id",
			user.user_id,
		)
		.await?,
	})
}

async fn requests(pool: &MySqlPool, query: &'static str, user: Uuid) -> Result<Vec<FriendRequest>> {
	let rows: Vec<(Uuid, String)> = sqlx::query_as(query).bind(user).fetch_all(pool).await?;
	Ok(rows
		.into_iter()
		.map(|(id, email)| FriendRequest { id, email })
		.collect())
}

/// The computers friends share with this account. Leaves out their addresses, which show where someone is.
async fn shared_with(pool: &MySqlPool, presence: &Presence, user: Uuid) -> Result<Vec<SharedDevice>> {
	#[derive(sqlx::FromRow)]
	struct Row {
		id: Uuid,
		owner_id: Uuid,
		email: String,
		name: String,
		operating_system: String,
		last_seen: i64,
		mouse: bool,
		keyboard: bool,
	}
	let rows: Vec<Row> = sqlx::query_as(
		"SELECT d.id, s.owner_id, u.email, d.name, d.operating_system,
		        CAST(UNIX_TIMESTAMP(d.last_seen_at) AS SIGNED) AS last_seen, s.mouse, s.keyboard
		 FROM shares s JOIN devices d ON d.id = s.device_id JOIN users u ON u.id = s.owner_id
		 WHERE s.friend_id = ? ORDER BY u.email, d.created_at, d.id",
	)
	.bind(user)
	.fetch_all(pool)
	.await?;
	let devices = rows.into_iter().map(|row| SharedDevice {
		online: presence.is_online(row.owner_id, row.id),
		accepts_sessions: presence.accepts_sessions(row.owner_id, row.id),
		id: row.id,
		owner: row.email,
		name: row.name,
		system: System::from_name(&row.operating_system),
		last_seen: row.last_seen,
		control: Control {
			mouse: row.mouse,
			keyboard: row.keyboard,
		},
	});
	Ok(devices.collect())
}

/// Invites an address. Returns whether it should get an email, which is only so the first time.
pub async fn invite(pool: &MySqlPool, presence: &Presence, user: &SignedIn, email: &str) -> Result<bool> {
	if email == user.email {
		return Err(Error::BadRequest("That's your own address.".to_string()));
	}
	let already: Option<i32> = sqlx::query_scalar(
		"SELECT 1 FROM friendships f JOIN users u ON u.id = f.friend_id WHERE f.user_id = ? AND u.email = ?",
	)
	.bind(user.user_id)
	.bind(email)
	.fetch_optional(pool)
	.await?;
	if already.is_some() {
		return Err(Error::BadRequest("You're already friends.".to_string()));
	}
	// Whoever invites someone that invited them wants the same thing.
	let theirs: Option<(Uuid,)> = sqlx::query_as(
		"SELECT r.id FROM friend_requests r JOIN users u ON u.id = r.sender_id
		 WHERE u.email = ? AND r.email = ? AND NOT r.withdrawn",
	)
	.bind(email)
	.bind(&user.email)
	.fetch_optional(pool)
	.await?;
	if let Some((request,)) = theirs {
		accept(pool, presence, user, request).await?;
		return Ok(false);
	}
	let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM friend_requests WHERE sender_id = ? AND NOT withdrawn")
		.bind(user.user_id)
		.fetch_one(pool)
		.await?;
	if count >= MAX_REQUESTS {
		return Err(Error::BadRequest(
			"Too many invitations are waiting for an answer. Take one back first.".to_string(),
		));
	}
	let added = sqlx::query("INSERT IGNORE INTO friend_requests (id, sender_id, email) VALUES (?, ?, ?)")
		.bind(Uuid::new_v4())
		.bind(user.user_id)
		.bind(email)
		.execute(pool)
		.await?;
	let is_new = added.rows_affected() == 1;
	if !is_new {
		// One that was declined stays declined. The sender just sees it waiting again.
		sqlx::query("UPDATE friend_requests SET withdrawn = FALSE WHERE sender_id = ? AND email = ?")
			.bind(user.user_id)
			.bind(email)
			.execute(pool)
			.await?;
	}
	presence.changed(user.user_id);
	tell(pool, presence, email).await?;
	Ok(is_new)
}

/// Makes the account with this address look again, if there is one.
async fn tell(pool: &MySqlPool, presence: &Presence, email: &str) -> Result<()> {
	let user: Option<Uuid> = sqlx::query_scalar("SELECT id FROM users WHERE email = ?")
		.bind(email)
		.fetch_optional(pool)
		.await?;
	if let Some(user) = user {
		presence.changed(user);
	}
	Ok(())
}

/// Accepts an invitation this account received, also one it declined before.
pub async fn accept(pool: &MySqlPool, presence: &Presence, user: &SignedIn, request: Uuid) -> Result<()> {
	let mut db = pool.begin().await?;
	let sender: Option<(Uuid, String)> = sqlx::query_as(
		"SELECT u.id, u.email FROM friend_requests r JOIN users u ON u.id = r.sender_id
		 WHERE r.id = ? AND r.email = ? AND NOT r.withdrawn FOR UPDATE",
	)
	.bind(request)
	.bind(&user.email)
	.fetch_optional(&mut *db)
	.await?;
	let (friend, friend_email) = sender.ok_or_else(no_request)?;
	check_room(&mut db, user.user_id, "You already have").await?;
	check_room(&mut db, friend, "They already have").await?;
	sqlx::query("INSERT IGNORE INTO friendships (user_id, friend_id) VALUES (?, ?), (?, ?)")
		.bind(user.user_id)
		.bind(friend)
		.bind(friend)
		.bind(user.user_id)
		.execute(&mut *db)
		.await?;
	sqlx::query("DELETE FROM friend_requests WHERE (sender_id = ? AND email = ?) OR (sender_id = ? AND email = ?)")
		.bind(friend)
		.bind(&user.email)
		.bind(user.user_id)
		.bind(friend_email)
		.execute(&mut *db)
		.await?;
	db.commit().await?;
	presence.changed(user.user_id);
	presence.changed(friend);
	Ok(())
}

async fn check_room(db: &mut MySqlConnection, user: Uuid, who: &str) -> Result<()> {
	let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM friendships WHERE user_id = ?")
		.bind(user)
		.fetch_one(db)
		.await?;
	if count >= MAX_FRIENDS {
		return Err(Error::BadRequest(format!("{who} {MAX_FRIENDS} friends.")));
	}
	Ok(())
}

/// Declines an invitation this account received, or takes back one it sent.
pub async fn dismiss(pool: &MySqlPool, presence: &Presence, user: &SignedIn, request: Uuid) -> Result<()> {
	let invited: String = sqlx::query_scalar("SELECT email FROM friend_requests WHERE id = ?")
		.bind(request)
		.fetch_optional(pool)
		.await?
		.ok_or_else(no_request)?;
	let declined =
		sqlx::query("UPDATE friend_requests SET declined = TRUE WHERE id = ? AND email = ? AND NOT declined")
			.bind(request)
			.bind(&user.email)
			.execute(pool)
			.await?;
	let mut dismissed = declined.rows_affected();
	if dismissed == 0 {
		for query in [
			"UPDATE friend_requests SET withdrawn = TRUE WHERE id = ? AND sender_id = ? AND declined AND NOT withdrawn",
			"DELETE FROM friend_requests WHERE id = ? AND sender_id = ? AND NOT declined",
		] {
			let done = sqlx::query(query)
				.bind(request)
				.bind(user.user_id)
				.execute(pool)
				.await?;
			dismissed += done.rows_affected();
		}
	}
	if dismissed == 0 {
		return Err(no_request());
	}
	presence.changed(user.user_id);
	tell(pool, presence, &invited).await
}

/// Ends a friendship, and with it everything the two share.
pub async fn unfriend(pool: &MySqlPool, presence: &Presence, user: &SignedIn, friend: Uuid) -> Result<()> {
	let removed =
		sqlx::query("DELETE FROM friendships WHERE (user_id = ? AND friend_id = ?) OR (user_id = ? AND friend_id = ?)")
			.bind(user.user_id)
			.bind(friend)
			.bind(friend)
			.bind(user.user_id)
			.execute(pool)
			.await?;
	if removed.rows_affected() == 0 {
		return Err(no_friend());
	}
	presence.changed(user.user_id);
	presence.changed(friend);
	Ok(())
}

/// Lets a friend use a computer. Without `control`, a limit from before stays.
pub async fn share(
	pool: &MySqlPool,
	presence: &Presence,
	user: &SignedIn,
	(device, friend): (Uuid, Uuid),
	control: Option<Control>,
) -> Result<()> {
	let first = control.unwrap_or_default();
	// Only shares the account's own computer, and only with a friend.
	sqlx::query(
		"INSERT IGNORE INTO shares (device_id, owner_id, friend_id, mouse, keyboard)
		 SELECT d.id, d.user_id, f.friend_id, ?, ? FROM devices d JOIN friendships f ON f.user_id = d.user_id
		 WHERE d.id = ? AND d.user_id = ? AND f.friend_id = ?",
	)
	.bind(first.mouse)
	.bind(first.keyboard)
	.bind(device)
	.bind(user.user_id)
	.bind(friend)
	.execute(pool)
	.await?;
	if let Some(control) = control {
		sqlx::query("UPDATE shares SET mouse = ?, keyboard = ? WHERE device_id = ? AND owner_id = ? AND friend_id = ?")
			.bind(control.mouse)
			.bind(control.keyboard)
			.bind(device)
			.bind(user.user_id)
			.bind(friend)
			.execute(pool)
			.await?;
	}
	let is_shared: Option<i32> =
		sqlx::query_scalar("SELECT 1 FROM shares WHERE device_id = ? AND owner_id = ? AND friend_id = ?")
			.bind(device)
			.bind(user.user_id)
			.bind(friend)
			.fetch_optional(pool)
			.await?;
	is_shared
		.ok_or_else(|| Error::NotFound("You can only share your own computers, and only with friends.".to_string()))?;
	presence.changed(user.user_id);
	Ok(())
}

/// Stops sharing. Fine to repeat.
pub async fn unshare(pool: &MySqlPool, presence: &Presence, user: &SignedIn, device: Uuid, friend: Uuid) -> Result<()> {
	sqlx::query("DELETE FROM shares WHERE device_id = ? AND owner_id = ? AND friend_id = ?")
		.bind(device)
		.bind(user.user_id)
		.bind(friend)
		.execute(pool)
		.await?;
	presence.changed(user.user_id);
	Ok(())
}

fn no_request() -> Error {
	Error::NotFound("That invitation isn't there any more.".to_string())
}

fn no_friend() -> Error {
	Error::NotFound("You aren't friends.".to_string())
}
