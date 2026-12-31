// Who may start a session with which computer, and when that ends.

use std::time::Duration;

use sqlx::MySqlPool;
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::sync::watch;
use zestrel_client::{Error, Live};
use zestrel_protocol::{Control, Hosting, Session};

use super::account_tests::{EMAIL, PASSWORD, Server, computer, passes, refused};

const BOB: &str = "bob@example.com";

async fn next<T>(live: &mut UnboundedReceiver<Live>, wanted: impl Fn(Live) -> Option<T>) -> T {
	let search = async {
		loop {
			if let Some(found) = wanted(live.recv().await.expect("still connected")) {
				return found;
			}
		}
	};
	tokio::time::timeout(Duration::from_secs(5), search)
		.await
		.expect("it should arrive")
}

async fn accepts(live: &mut UnboundedReceiver<Live>, session: &Session, wanted: bool) {
	next(live, |live| match live {
		Live::Overview(seen) => seen
			.devices
			.iter()
			.any(|device| device.id == session.device && device.accepts_sessions == wanted)
			.then_some(()),
		_ => None,
	})
	.await;
}

#[sqlx::test]
async fn a_computer_hears_who_is_coming(pool: MySqlPool) {
	let server = Server::start(pool).await;
	let desk = server.sign_up(EMAIL, &computer("Desk")).await;
	let key = computer("Laptop");
	let laptop = server.login(EMAIL, PASSWORD, &key).await.unwrap();
	let connect = || server.client.start_session(&laptop.token, desk.device);
	refused(connect().await, "is offline");

	let (hosting, changes) = watch::channel(None);
	let mut desks = server.host(&desk, changes);
	accepts(&mut desks, &desk, false).await;
	refused(connect().await, "doesn't accept");

	hosting.send_replace(Some(Hosting {
		addresses: vec!["192.168.1.5:41000".to_string()],
		visitors: Vec::new(),
		..Hosting::default()
	}));
	accepts(&mut desks, &desk, true).await;
	let route = connect().await.unwrap();
	assert_eq!(route.addresses, ["192.168.1.5:41000"]);
	assert!(passes().is_valid(&route.relay.token, key.key.public().as_bytes()));
	let visitor = next(&mut desks, |live| match live {
		Live::Visitor(visitor) => Some(visitor),
		_ => None,
	})
	.await;
	assert_eq!((visitor.device, visitor.name.as_str()), (laptop.device, "Laptop"));
	assert_eq!(visitor.key, key.key.public().to_string());
	assert_eq!(visitor.owner, EMAIL);

	// Not to itself, and not without signing in.
	refused(server.client.start_session(&desk.token, desk.device).await, "can't use");
	assert_eq!(
		server.client.start_session("nothing", desk.device).await,
		Err(Error::SignedOut)
	);
	hosting.send_replace(None);
	accepts(&mut desks, &desk, false).await;
	refused(connect().await, "doesn't accept");
}

#[sqlx::test]
async fn sessions_end_when_access_does(pool: MySqlPool) {
	let server = Server::start(pool).await;
	let desk = server.sign_up(EMAIL, &computer("Desk")).await;
	let laptop = server.login(EMAIL, PASSWORD, &computer("Laptop")).await.unwrap();
	let bob = server.sign_up(BOB, &computer("Phone")).await;
	let (hosting, changes) = watch::channel(Some(Hosting::default()));
	let mut desks = server.host(&desk, changes);
	accepts(&mut desks, &desk, true).await;

	// Being friends isn't enough.
	let connect = || server.client.start_session(&bob.token, desk.device);
	refused(connect().await, "can't use");
	server.client.invite(&desk.token, BOB).await.unwrap();
	let request = next(&mut server.listen(&bob), |live| match live {
		Live::Overview(seen) => Some(seen.received[0].id),
		_ => None,
	})
	.await;
	server.client.accept(&bob.token, request).await.unwrap();
	refused(connect().await, "can't use");
	let friend = next(&mut desks, |live| match live {
		Live::Overview(seen) => seen.friends.first().map(|friend| friend.id),
		_ => None,
	})
	.await;
	let share = |control| server.client.share(&desk.token, desk.device, friend, control);
	share(Some(Control::ALL)).await.unwrap();
	connect().await.unwrap();

	// The server may say it more than once until the session is reported as over.
	let dismissed = |gone| {
		move |live| match live {
			Live::Dismiss(device) if device == gone => Some(()),
			_ => None,
		}
	};
	let in_session = |visitors| {
		hosting.send_replace(Some(Hosting {
			addresses: Vec::new(),
			visitors,
			knows_limits: true,
		}));
	};
	in_session(vec![bob.device, laptop.device]);

	// A limit reaches the session that is going on, and the next one.
	let mouse = Control {
		mouse: true,
		keyboard: false,
	};
	let limited = |control| {
		move |live| match live {
			Live::Limit(device, new) if device == bob.device && new == control => Some(()),
			_ => None,
		}
	};
	share(Some(mouse)).await.unwrap();
	next(&mut desks, limited(mouse)).await;
	let http = reqwest::Client::new();
	// Older apps don't say how much, which must not lift the limit.
	let path = format!("{}/devices/{}/friends/{friend}", server.address, desk.device);
	let old_app = http.put(&path).bearer_auth(&desk.token);
	assert_eq!(old_app.send().await.unwrap().status(), 204);
	let nonsense = http.put(&path).bearer_auth(&desk.token).body("{\"control\":{}}");
	assert_eq!(nonsense.send().await.unwrap().status(), 400);
	in_session(vec![laptop.device]);
	connect().await.unwrap();
	let visitor = next(&mut desks, |live| match live {
		Live::Visitor(visitor) if visitor.control != Control::ALL => Some(visitor),
		_ => None,
	})
	.await;
	assert_eq!((visitor.device, visitor.control), (bob.device, mouse));

	// Computers that don't know limits get nobody who has one.
	hosting.send_replace(Some(Hosting {
		visitors: vec![bob.device],
		..Hosting::default()
	}));
	next(&mut desks, dismissed(bob.device)).await;
	hosting.send_replace(Some(Hosting::default()));
	refused(connect().await, "needs the newest");
	server.client.start_session(&laptop.token, desk.device).await.unwrap();
	share(Some(Control::ALL)).await.unwrap();
	connect().await.unwrap();

	in_session(vec![bob.device, laptop.device]);
	share(None).await.unwrap();
	next(&mut desks, dismissed(bob.device)).await;
	refused(connect().await, "can't use");
	in_session(vec![laptop.device]);
	server.client.remove(&desk.token, laptop.device).await.unwrap();
	next(&mut desks, dismissed(laptop.device)).await;
	// Also when it is only reported later, for example after the server was away.
	in_session(vec![bob.device]);
	next(&mut desks, dismissed(bob.device)).await;
}
