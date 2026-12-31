// Friends and sharing, with the app's own client against a real server and database.

use std::time::Duration;

use sqlx::MySqlPool;
use tokio::sync::mpsc::UnboundedReceiver;
use uuid::Uuid;
use zestrel_client::{Error, Live};
use zestrel_protocol::{Control, Overview, Session};

use super::account_tests::{EMAIL, PASSWORD, Server, computer, refused, signed_out};

const BOB: &str = "bob@example.com";
const EVE: &str = "eve@example.com";

async fn next(live: &mut UnboundedReceiver<Live>, wanted: impl Fn(&Overview) -> bool) -> Overview {
	let search = async {
		loop {
			match live.recv().await.expect("still connected") {
				Live::Overview(overview) if wanted(&overview) => return overview,
				Live::SignedOut => panic!("signed out"),
				_ => {}
			}
		}
	};
	tokio::time::timeout(Duration::from_secs(5), search)
		.await
		.expect("it should arrive")
}

/// What the account looks like right now.
async fn look(server: &Server, session: &Session) -> Overview {
	next(&mut server.listen(session), |_| true).await
}

async fn befriend(server: &Server, one: &Session, other: &Session) {
	server.client.invite(&one.token, &other.account.email).await.unwrap();
	let request = look(server, other).await.received[0].id;
	server.client.accept(&other.token, request).await.unwrap();
}

#[sqlx::test]
async fn a_friend_sees_only_what_is_shared(pool: MySqlPool) {
	let server = Server::start(pool).await;
	let ada = server.sign_up(EMAIL, &computer("Desk")).await;
	server.login(EMAIL, PASSWORD, &computer("Laptop")).await.unwrap();
	let bob = server.sign_up(BOB, &computer("Phone")).await;
	let (mut adas, mut bobs) = (server.listen(&ada), server.listen(&bob));
	next(&mut bobs, |_| true).await;

	server.client.invite(&ada.token, " Bob@Example.com ").await.unwrap();
	assert_eq!(next(&mut adas, |seen| seen.sent.len() == 1).await.sent[0].email, BOB);
	let request = next(&mut bobs, |seen| seen.received.len() == 1).await.received[0].clone();
	assert_eq!(request.email, EMAIL);
	server.client.accept(&bob.token, request.id).await.unwrap();
	let seen = next(&mut adas, |seen| seen.friends.len() == 1).await;
	assert!(seen.sent.is_empty());
	let bobs_id = seen.friends[0].id;
	// Friendship alone shows nothing.
	let seen = next(&mut bobs, |seen| seen.friends.len() == 1).await;
	assert!(seen.shared.is_empty() && seen.received.is_empty());

	let share = |control| server.client.share(&ada.token, ada.device, bobs_id, control);
	share(Some(Control::ALL)).await.unwrap();
	share(Some(Control::ALL)).await.unwrap();
	let seen = next(&mut bobs, |seen| !seen.shared.is_empty()).await;
	assert_eq!(seen.shared.len(), 1);
	assert_eq!(
		(seen.shared[0].name.as_str(), seen.shared[0].owner.as_str()),
		("Desk", EMAIL)
	);
	assert!(seen.shared[0].online);
	assert_eq!(seen.devices.len(), 1, "it doesn't become the friend's own");
	let seen = next(&mut adas, |seen| !seen.devices[0].shared_with.is_empty()).await;
	assert_eq!(seen.devices[0].shared_with, [bobs_id]);
	assert!(seen.devices[1].shared_with.is_empty());

	// The friend hears about changes, but can't make any.
	server.client.rename(&ada.token, ada.device, "Tower").await.unwrap();
	next(&mut bobs, |seen| seen.shared[0].name == "Tower").await;
	refused(
		server.client.rename(&bob.token, ada.device, "Mine").await,
		"isn't on your account",
	);
	refused(
		server.client.remove(&bob.token, ada.device).await,
		"isn't on your account",
	);
	drop(adas);
	next(&mut bobs, |seen| !seen.shared[0].online).await;

	share(None).await.unwrap();
	share(None).await.unwrap();
	next(&mut bobs, |seen| seen.shared.is_empty()).await;
}

#[sqlx::test]
async fn sharing_ends_with_the_friendship_and_the_computer(pool: MySqlPool) {
	let server = Server::start(pool).await;
	let ada = server.sign_up(EMAIL, &computer("Desk")).await;
	let bob = server.sign_up(BOB, &computer("Phone")).await;
	befriend(&server, &ada, &bob).await;
	let bobs_id = look(&server, &ada).await.friends[0].id;
	let adas_id = look(&server, &bob).await.friends[0].id;
	server
		.client
		.share(&ada.token, ada.device, bobs_id, Some(Control::ALL))
		.await
		.unwrap();
	let mut bobs = server.listen(&bob);
	next(&mut bobs, |seen| seen.shared.len() == 1).await;

	// Either side can end it. Being friends again doesn't bring old access back.
	server.client.unfriend(&bob.token, adas_id).await.unwrap();
	next(&mut bobs, |seen| seen.shared.is_empty() && seen.friends.is_empty()).await;
	assert!(look(&server, &ada).await.friends.is_empty());
	refused(server.client.unfriend(&bob.token, adas_id).await, "aren't friends");
	refused(
		server
			.client
			.share(&ada.token, ada.device, bobs_id, Some(Control::ALL))
			.await,
		"only with friends",
	);
	befriend(&server, &bob, &ada).await;
	assert!(look(&server, &bob).await.shared.is_empty());

	server
		.client
		.share(&ada.token, ada.device, bobs_id, Some(Control::ALL))
		.await
		.unwrap();
	next(&mut bobs, |seen| seen.shared.len() == 1).await;
	server.client.logout(&ada.token).await.unwrap();
	next(&mut bobs, |seen| seen.shared.is_empty()).await;
}

#[sqlx::test]
async fn strangers_cannot_interfere(pool: MySqlPool) {
	let server = Server::start(pool).await;
	let ada = server.sign_up(EMAIL, &computer("Desk")).await;
	let bob = server.sign_up(BOB, &computer("Phone")).await;
	let eve = server.sign_up(EVE, &computer("Evil")).await;
	server.client.invite(&ada.token, BOB).await.unwrap();
	let request = look(&server, &bob).await.received[0].id;
	// Not even the sender can accept for the other side.
	for token in [&eve.token, &ada.token] {
		refused(server.client.accept(token, request).await, "isn't there");
	}
	refused(server.client.dismiss(&eve.token, request).await, "isn't there");
	server.client.accept(&bob.token, request).await.unwrap();
	refused(server.client.accept(&bob.token, request).await, "isn't there");

	let bobs_id = look(&server, &ada).await.friends[0].id;
	let adas_id = look(&server, &bob).await.friends[0].id;
	// Someone else's computer, by a stranger and by a friend, and a friend of someone else.
	for (token, device, friend) in [
		(&eve.token, ada.device, bobs_id),
		(&bob.token, ada.device, bobs_id),
		(&bob.token, ada.device, adas_id),
		(&eve.token, eve.device, bobs_id),
		(&ada.token, ada.device, Uuid::new_v4()),
	] {
		refused(
			server.client.share(token, device, friend, Some(Control::ALL)).await,
			"only with friends",
		);
	}
	server
		.client
		.share(&ada.token, ada.device, bobs_id, Some(Control::ALL))
		.await
		.unwrap();
	server
		.client
		.share(&eve.token, ada.device, bobs_id, None)
		.await
		.unwrap();
	assert_eq!(look(&server, &bob).await.shared.len(), 1, "nobody else can stop it");
	let seen = look(&server, &eve).await;
	assert!(seen.friends.is_empty() && seen.shared.is_empty() && seen.received.is_empty());
	assert_eq!(server.client.invite("nothing", BOB).await, Err(Error::SignedOut));
}

#[sqlx::test]
async fn declining_stays_private_and_final(pool: MySqlPool) {
	let server = Server::start(pool).await;
	let ada = server.sign_up(EMAIL, &computer("Desk")).await;
	let bob = server.sign_up(BOB, &computer("Phone")).await;
	server.client.invite(&ada.token, BOB).await.unwrap();
	let request = look(&server, &bob).await.received[0].id;
	server.client.dismiss(&bob.token, request).await.unwrap();
	assert!(look(&server, &bob).await.received.is_empty());
	assert_eq!(look(&server, &ada).await.sent.len(), 1, "the sender isn't told");

	// Taking it back and asking again reaches nobody.
	let mails = server.mail(3).await.len();
	server.client.dismiss(&ada.token, request).await.unwrap();
	assert!(look(&server, &ada).await.sent.is_empty());
	server.client.invite(&ada.token, BOB).await.unwrap();
	assert_eq!(look(&server, &ada).await.sent.len(), 1);
	assert!(look(&server, &bob).await.received.is_empty());
	assert_eq!(server.mail(mails).await.len(), mails);

	// The one who declined can still change their mind.
	server.client.invite(&bob.token, EMAIL).await.unwrap();
	assert_eq!(look(&server, &ada).await.friends[0].email, BOB);
	assert_eq!(look(&server, &bob).await.friends[0].email, EMAIL);
	refused(server.client.invite(&ada.token, BOB).await, "already friends");
}

#[sqlx::test]
async fn invitations_do_not_show_who_has_an_account(pool: MySqlPool) {
	let server = Server::start(pool).await;
	let ada = server.sign_up(EMAIL, &computer("Desk")).await;
	server.client.invite(&ada.token, BOB).await.unwrap();
	assert_eq!(look(&server, &ada).await.sent[0].email, BOB);
	let sent = server.mail(2).await;
	assert_eq!(sent[1].to, BOB);
	assert!(sent[1].text.contains(EMAIL));

	// It waits for whoever proves to own the address.
	let mut adas = server.listen(&ada);
	let bob = server.sign_up(BOB, &computer("Phone")).await;
	let request = look(&server, &bob).await.received[0].id;
	server.client.accept(&bob.token, request).await.unwrap();
	next(&mut adas, |seen| seen.friends.len() == 1).await;
}

#[sqlx::test]
async fn inviting_has_limits(pool: MySqlPool) {
	let server = Server::start(pool).await;
	let ada = server.sign_up(EMAIL, &computer("Desk")).await;
	refused(server.client.invite(&ada.token, EMAIL).await, "your own address");
	refused(server.client.invite(&ada.token, "nonsense").await, "email address");
	for number in 0..19 {
		server
			.client
			.invite(&ada.token, &format!("friend{number}@example.com"))
			.await
			.unwrap();
	}
	refused(server.client.invite(&ada.token, BOB).await, "Try again tomorrow");
}

#[sqlx::test]
async fn an_invitation_can_be_taken_back(pool: MySqlPool) {
	let server = Server::start(pool).await;
	let ada = server.sign_up(EMAIL, &computer("Desk")).await;
	let bob = server.sign_up(BOB, &computer("Phone")).await;
	let mut bobs = server.listen(&bob);
	server.client.invite(&ada.token, BOB).await.unwrap();
	let request = next(&mut bobs, |seen| seen.received.len() == 1).await.received[0].id;
	server.client.dismiss(&ada.token, request).await.unwrap();
	next(&mut bobs, |seen| seen.received.is_empty()).await;
	refused(server.client.accept(&bob.token, request).await, "isn't there");
	server.client.logout(&bob.token).await.unwrap();
	signed_out(&mut bobs).await;
}
