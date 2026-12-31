// The system host of a computer: who it may be, and whom it meets.

use std::time::Duration;

use sqlx::MySqlPool;
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
use tokio::sync::watch;
use uuid::Uuid;
use zestrel_client::{Client, Error, Live, SecretKey};
use zestrel_protocol::{Hosting, Session};

use super::account_tests::{EMAIL, PASSWORD, Server, computer, passes, refused, signed_out};

const BOB: &str = "bob@example.com";

fn at(port: u16, visitors: Vec<Uuid>) -> Option<Hosting> {
	Some(Hosting {
		addresses: vec![format!("192.168.1.5:{port}")],
		visitors,
		knows_limits: true,
	})
}

fn stay(client: &Client, host: &Session, hosting: watch::Receiver<Option<Hosting>>) -> UnboundedReceiver<Live> {
	let (sender, receiver) = unbounded_channel();
	let (client, token) = (client.clone(), host.token.clone());
	tokio::spawn(async move { client.stay_online_as_host(&token, sender, hosting).await });
	receiver
}

/// Tries until the server has heard what the computer said about itself.
async fn reached(server: &Server, visitor: &Session, host: Uuid, address: &str) -> String {
	for _ in 0..100 {
		if let Ok(route) = server.client.start_session(&visitor.token, host).await
			&& route.addresses == [address]
		{
			return route.key;
		}
		tokio::time::sleep(Duration::from_millis(50)).await;
	}
	panic!("{address} wasn't reached");
}

#[sqlx::test]
async fn only_the_own_account_meets_the_system_host(pool: MySqlPool) {
	let server = Server::start(pool.clone()).await;
	let desk_computer = computer("Desk");
	let desk = server.sign_up(EMAIL, &desk_computer).await;
	let laptop = server.login(EMAIL, PASSWORD, &computer("Laptop")).await.unwrap();
	let bob = server.sign_up(BOB, &computer("Phone")).await;
	for (user, friend) in [(EMAIL, BOB), (BOB, EMAIL)] {
		sqlx::query("INSERT INTO friendships (user_id, friend_id) SELECT a.id, b.id FROM users a JOIN users b WHERE a.email = ? AND b.email = ?")
			.bind(user).bind(friend).execute(&pool).await.unwrap();
	}
	sqlx::query("INSERT INTO shares (device_id, owner_id, friend_id) SELECT d.id, d.user_id, u.id FROM devices d JOIN users u ON u.email = ? WHERE d.id = ?")
		.bind(BOB).bind(desk.device).execute(&pool).await.unwrap();

	let (app, changes) = watch::channel(at(1, Vec::new()));
	let _app = server.host(&desk, changes);
	let app_key = desk_computer.key.public().to_string();
	assert_eq!(reached(&server, &laptop, desk.device, "192.168.1.5:1").await, app_key);

	let key = SecretKey::generate();
	let ticket = server.client.host_ticket(&desk.token).await.unwrap();
	let host = server.client.add_host(&ticket, &key).await.unwrap();
	assert_eq!((host.device, host.account.email.as_str()), (desk.device, EMAIL));
	let (system, changes) = watch::channel(at(2, Vec::new()));
	let mut live = stay(&server.client, &host, changes);
	assert_eq!(
		reached(&server, &laptop, desk.device, "192.168.1.5:2").await,
		key.public().to_string()
	);
	let (mut has_pass, mut has_visitor) = (false, false);
	while !(has_pass && has_visitor) {
		match live.recv().await.unwrap() {
			Live::Relay(pass) => has_pass = passes().is_valid(&pass.token, key.public().as_bytes()),
			Live::Visitor(visitor) => has_visitor = visitor.device == laptop.device,
			other => panic!("a host needs no {other:?}"),
		}
	}
	// A friend only ever meets the app, also when that isn't there.
	assert_eq!(reached(&server, &bob, desk.device, "192.168.1.5:1").await, app_key);
	system.send_replace(at(2, vec![laptop.device]));
	let connect = || server.client.start_session(&bob.token, desk.device);
	for _ in 0..100 {
		if connect().await.is_err() {
			break;
		}
		tokio::time::sleep(Duration::from_millis(50)).await;
	}
	refused(connect().await, "Someone else");
	system.send_replace(at(2, Vec::new()));
	reached(&server, &bob, desk.device, "192.168.1.5:1").await;
	app.send_replace(None);
	for _ in 0..100 {
		if connect().await.is_err() {
			break;
		}
		tokio::time::sleep(Duration::from_millis(50)).await;
	}
	refused(connect().await, "doesn't accept");
	reached(&server, &laptop, desk.device, "192.168.1.5:2").await;

	// Without the app, the computer is still there.
	server.client.remove_host(&desk.token).await.unwrap();
	signed_out(&mut live).await;
}

#[sqlx::test]
async fn a_host_can_do_nothing_else(pool: MySqlPool) {
	let server = Server::start(pool).await;
	let desk = server.sign_up(EMAIL, &computer("Desk")).await;
	let key = SecretKey::generate();
	refused(server.client.add_host("made up", &key).await, "too long");
	assert_eq!(server.client.host_ticket("nothing").await, Err(Error::SignedOut));
	let ticket = server.client.host_ticket(&desk.token).await.unwrap();
	let host = server.client.add_host(&ticket, &key).await.unwrap();
	refused(server.client.add_host(&ticket, &key).await, "too long");
	assert_eq!(server.client.security(&host.token).await, Err(Error::SignedOut));
	assert_eq!(
		server.client.start_session(&host.token, desk.device).await,
		Err(Error::SignedOut)
	);
	// The app's token is no host's either.
	signed_out(&mut stay(&server.client, &desk, watch::channel(None).1)).await;

	// A new one takes the place of the old one.
	let mut old = stay(&server.client, &host, watch::channel(None).1);
	assert!(matches!(old.recv().await, Some(Live::Relay(_))));
	let ticket = server.client.host_ticket(&desk.token).await.unwrap();
	let new = server.client.add_host(&ticket, &SecretKey::generate()).await.unwrap();
	signed_out(&mut old).await;

	// Removing the computer removes its host.
	let mut host = stay(&server.client, &new, watch::channel(None).1);
	assert!(matches!(host.recv().await, Some(Live::Relay(_))));
	server.client.logout(&desk.token).await.unwrap();
	signed_out(&mut host).await;
}
