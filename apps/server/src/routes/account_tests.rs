// The whole account flow, with the app's own client against a real server and database.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use actix_web::{App, HttpServer};
use sqlx::MySqlPool;
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
use tokio::sync::watch;
use uuid::Uuid;
use zestrel_client::{Client, Computer, Error, Live, SecretKey, SignIn};
use zestrel_hosting::RelayPasses;
use zestrel_protocol::{Device, Hosting, Session};

use crate::Services;
use crate::util::config::RelaySettings;
use crate::util::mail::{Mail, Mailer};
use crate::util::releases::Releases;

pub(super) const EMAIL: &str = "ada@example.com";
pub(super) const PASSWORD: &str = "correct horse";

pub(super) struct Server {
	pub(super) client: Client,
	pub(super) address: String,
	outbox: Arc<Mutex<Vec<Mail>>>,
	pub(super) pool: MySqlPool,
}

impl Server {
	pub(super) async fn start(pool: MySqlPool) -> Self {
		let outbox = Arc::<Mutex<Vec<Mail>>>::default();
		let services = Services::new(
			pool.clone(),
			Mailer::Outbox(outbox.clone()),
			relay(),
			Releases::official(),
		);
		let server = HttpServer::new(move || App::new().configure(|cfg| services.register(cfg)))
			.workers(1)
			.shutdown_timeout(0)
			.bind(("127.0.0.1", 0))
			.unwrap();
		let address = format!("http://{}", server.addrs()[0]);
		tokio::spawn(server.run());
		Self {
			client: Client::new(&address),
			address,
			outbox,
			pool,
		}
	}

	pub(super) async fn mail(&self, count: usize) -> Vec<Mail> {
		for _ in 0..100 {
			let sent = self.outbox.lock().unwrap().clone();
			if sent.len() >= count {
				return sent;
			}
			actix_web::rt::time::sleep(Duration::from_millis(20)).await;
		}
		panic!("{count} messages expected, sent: {:?}", self.outbox.lock().unwrap());
	}

	pub(super) async fn last_code(&self, count: usize) -> String {
		let sent = self.mail(count).await;
		let text = &sent.last().unwrap().text;
		text.strip_prefix("Your code is ").expect("a code")[..6].to_string()
	}

	/// Lets the next code be asked for without waiting a minute.
	pub(super) async fn forget_sends(&self) {
		sqlx::query("DELETE FROM attempts").execute(&self.pool).await.unwrap();
	}

	pub(super) async fn sign_up(&self, email: &str, computer: &Computer) -> Session {
		let count = self.outbox.lock().unwrap().len();
		let id = self.client.register(email, PASSWORD).await.unwrap();
		let code = self.last_code(count + 1).await;
		self.client.verify(id, &code, email, computer).await.unwrap()
	}

	/// Signs in where the password is enough.
	pub(super) async fn login(&self, email: &str, password: &str, computer: &Computer) -> Result<Session, Error> {
		match self.client.login(email, password, None, computer).await? {
			SignIn::Done(session) => Ok(session),
			SignIn::CodeNeeded(needed) => panic!("{needed:?}"),
		}
	}

	pub(super) fn listen(&self, session: &Session) -> UnboundedReceiver<Live> {
		self.host(session, watch::channel(None).1)
	}

	/// Also says that the computer accepts sessions.
	pub(super) fn host(&self, session: &Session, hosting: watch::Receiver<Option<Hosting>>) -> UnboundedReceiver<Live> {
		let (sender, receiver) = unbounded_channel();
		let (client, token) = (self.client.clone(), session.token.clone());
		tokio::spawn(async move { client.stay_online(&token, sender, hosting).await });
		receiver
	}
}

pub(super) fn relay() -> RelaySettings {
	RelaySettings {
		url: "http://localhost:8091".to_string(),
		passes: passes(),
	}
}

pub(super) fn passes() -> RelayPasses {
	RelayPasses::new(None, true).unwrap()
}

pub(super) fn computer(name: &str) -> Computer {
	Computer {
		name: name.to_string(),
		key: SecretKey::generate(),
	}
}

pub(super) fn other_than(code: &str) -> &'static str {
	if code == "000000" { "111111" } else { "000000" }
}

async fn next_list(live: &mut UnboundedReceiver<Live>, wanted: impl Fn(&[Device]) -> bool) -> Vec<Device> {
	let search = async {
		loop {
			match live.recv().await.expect("still connected") {
				Live::Overview(overview) if wanted(&overview.devices) => return overview.devices,
				Live::SignedOut => panic!("signed out"),
				_ => {}
			}
		}
	};
	actix_web::rt::time::timeout(Duration::from_secs(5), search)
		.await
		.expect("the list should arrive")
}

pub(super) async fn signed_out(live: &mut UnboundedReceiver<Live>) {
	let search = async { while live.recv().await.expect("it should say so") != Live::SignedOut {} };
	actix_web::rt::time::timeout(Duration::from_secs(5), search)
		.await
		.expect("should be signed out");
}

pub(super) fn refused<T>(result: Result<T, Error>, part: &str) {
	match result {
		Err(Error::Refused(message)) => assert!(message.contains(part), "{message}"),
		Err(other) => panic!("{other:?}"),
		Ok(_) => panic!("should have been refused"),
	}
}

#[sqlx::test]
async fn computers_see_each_other_come_and_go(pool: MySqlPool) {
	let server = Server::start(pool).await;
	let desk = server.sign_up(" Ada@Example.com ", &computer("Desk")).await;
	assert_eq!(desk.account.email, EMAIL);
	let mut live = server.listen(&desk);
	let list = next_list(&mut live, |list| list.len() == 1).await;
	assert!(list[0].online);
	assert_eq!((list[0].id, list[0].name.as_str()), (desk.device, "Desk"));
	assert_eq!(list[0].address.as_deref(), Some("127.0.0.1"));

	let laptop = server.login(EMAIL, PASSWORD, &computer("Laptop")).await.unwrap();
	next_list(&mut live, |list| list.len() == 2 && !list[1].online).await;
	assert!(server.mail(2).await[1].text.contains("\"Laptop\""));
	let laptop_live = server.listen(&laptop);
	next_list(&mut live, |list| list[1].online).await;

	server
		.client
		.rename(&laptop.token, desk.device, "Big one")
		.await
		.unwrap();
	next_list(&mut live, |list| list[0].name == "Big one").await;
	drop(laptop_live);
	next_list(&mut live, |list| !list[1].online).await;
	server.client.logout(&laptop.token).await.unwrap();
	next_list(&mut live, |list| list.len() == 1).await;
	assert_eq!(server.client.logout(&laptop.token).await, Err(Error::SignedOut));
}

#[sqlx::test]
async fn removing_a_computer_signs_it_out_at_once(pool: MySqlPool) {
	let server = Server::start(pool).await;
	let desk = server.sign_up(EMAIL, &computer("Desk")).await;
	let laptop = server.login(EMAIL, PASSWORD, &computer("Laptop")).await.unwrap();
	let mut live = server.listen(&laptop);
	next_list(&mut live, |list| list.len() == 2).await;
	server.client.remove(&desk.token, laptop.device).await.unwrap();
	signed_out(&mut live).await;
	assert_eq!(
		server.client.remove(&laptop.token, desk.device).await,
		Err(Error::SignedOut)
	);
	signed_out(&mut server.listen(&laptop)).await;
}

#[sqlx::test]
async fn accounts_cannot_touch_each_other(pool: MySqlPool) {
	let server = Server::start(pool).await;
	let ada = server.sign_up(EMAIL, &computer("Desk")).await;
	let eve = server.sign_up("eve@example.com", &computer("Evil")).await;
	refused(
		server.client.rename(&eve.token, ada.device, "Mine").await,
		"isn't on your account",
	);
	refused(
		server.client.remove(&eve.token, ada.device).await,
		"isn't on your account",
	);
	let list = next_list(&mut server.listen(&eve), |_| true).await;
	assert_eq!(list.iter().map(|device| device.id).collect::<Vec<_>>(), [eve.device]);
	let list = next_list(&mut server.listen(&ada), |_| true).await;
	assert_eq!(list[0].name, "Desk");
}

#[sqlx::test]
async fn nobody_can_claim_a_computer_without_its_key(pool: MySqlPool) {
	let server = Server::start(pool).await;
	let desk = computer("Desk");
	server.sign_up(EMAIL, &desk).await;
	server.sign_up("eve@example.com", &computer("Evil")).await;

	let http = raw_client(&server.address);
	let challenge = http.challenge().await;
	let evil = SecretKey::generate();
	let hex = data_encoding::HEXLOWER;
	let sign = |key: &SecretKey, email: &str| {
		hex.encode(&key.sign(&zestrel_protocol::proof_message(&challenge, email)).to_bytes())
	};
	let desk_key = hex.encode(desk.key.public().as_bytes());
	// Signed by another key, and signed by the right one but for another account.
	for signature in [sign(&evil, "eve@example.com"), sign(&desk.key, EMAIL), String::new()] {
		let status = http.login("eve@example.com", &desk_key, &challenge, &signature).await;
		assert_eq!(status, 400);
	}
	assert_eq!(
		http.login("eve@example.com", &desk_key, "00", &sign(&desk.key, "eve@example.com"))
			.await,
		400
	);
	assert_eq!(
		http.login(
			"eve@example.com",
			&desk_key,
			&challenge,
			&sign(&desk.key, "eve@example.com")
		)
		.await,
		200
	);
}

#[sqlx::test]
async fn a_computer_belongs_to_one_account(pool: MySqlPool) {
	let server = Server::start(pool).await;
	let shared = computer("Shared");
	let ada = server.sign_up(EMAIL, &shared).await;
	let mut live = server.listen(&ada);
	next_list(&mut live, |_| true).await;
	let bob = server.sign_up("bob@example.com", &shared).await;
	signed_out(&mut live).await;
	// Signing in again on the same account keeps the entry and its name, but not the old token.
	server.client.rename(&bob.token, bob.device, "Kitchen").await.unwrap();
	let again = server.login("bob@example.com", PASSWORD, &shared).await.unwrap();
	assert_eq!(again.device, bob.device);
	assert_eq!(server.client.logout(&bob.token).await, Err(Error::SignedOut));
	assert_eq!(next_list(&mut server.listen(&again), |_| true).await[0].name, "Kitchen");
}

#[sqlx::test]
async fn codes_run_out(pool: MySqlPool) {
	let server = Server::start(pool).await;
	let desk = computer("Desk");
	let id = server.client.register(EMAIL, PASSWORD).await.unwrap();
	let code = server.last_code(1).await;
	refused(
		server.client.verify(Uuid::new_v4(), &code, EMAIL, &desk).await,
		"wrong or has expired",
	);
	for _ in 0..5 {
		refused(
			server.client.verify(id, other_than(&code), EMAIL, &desk).await,
			"wrong or has expired",
		);
	}
	refused(
		server.client.verify(id, &code, EMAIL, &desk).await,
		"wrong or has expired",
	);

	server.forget_sends().await;
	let id = server.client.register(EMAIL, PASSWORD).await.unwrap();
	let code = server.last_code(2).await;
	refused(server.client.reset(id, &code, PASSWORD).await, "wrong or has expired");
	sqlx::query("UPDATE email_codes SET expires_at = NOW(3)")
		.execute(&server.pool)
		.await
		.unwrap();
	refused(
		server.client.verify(id, &code, EMAIL, &desk).await,
		"wrong or has expired",
	);
}

#[sqlx::test]
async fn a_stranger_cannot_choose_the_password(pool: MySqlPool) {
	let server = Server::start(pool).await;
	let desk = computer("Desk");
	let mine = server.client.register(EMAIL, PASSWORD).await.unwrap();
	let code = server.last_code(1).await;
	server.forget_sends().await;
	let theirs = server.client.register(EMAIL, "chosen by eve").await.unwrap();
	refused(
		server
			.client
			.verify(theirs, other_than(&server.last_code(2).await), EMAIL, &desk)
			.await,
		"wrong",
	);
	let session = server.client.verify(mine, &code, EMAIL, &desk).await.unwrap();
	server.client.logout(&session.token).await.unwrap();
	refused(
		server.login(EMAIL, "chosen by eve", &desk).await,
		"Wrong email or password",
	);
	server.login(EMAIL, PASSWORD, &desk).await.unwrap();
}

#[sqlx::test]
async fn answers_do_not_show_who_has_an_account(pool: MySqlPool) {
	let server = Server::start(pool).await;
	let desk = computer("Desk");
	server.sign_up(EMAIL, &desk).await;
	server.forget_sends().await;
	let id = server.client.register(EMAIL, "another password").await.unwrap();
	assert_eq!(server.mail(2).await[1].subject, "You already have a Zestrel account");
	refused(
		server.client.verify(id, "123456", EMAIL, &desk).await,
		"wrong or has expired",
	);
	server.client.forgot("nobody@example.com").await.unwrap();
	refused(
		server.login("nobody@example.com", PASSWORD, &desk).await,
		"Wrong email or password",
	);
	refused(
		server.login(EMAIL, "wrong password", &desk).await,
		"Wrong email or password",
	);
	assert_eq!(server.mail(2).await.len(), 2);
}

#[sqlx::test]
async fn resetting_the_password_signs_everything_out(pool: MySqlPool) {
	let server = Server::start(pool).await;
	let desk = computer("Desk");
	let session = server.sign_up(EMAIL, &desk).await;
	let mut live = server.listen(&session);
	next_list(&mut live, |_| true).await;
	server.forget_sends().await;
	let id = server.client.forgot(EMAIL).await.unwrap();
	let code = server.last_code(2).await;
	refused(server.client.reset(id, &code, "short").await, "at least 10");
	server.client.reset(id, &code, "a new password").await.unwrap();
	signed_out(&mut live).await;
	refused(
		server.client.reset(id, &code, "yet another one").await,
		"wrong or has expired",
	);
	refused(server.login(EMAIL, PASSWORD, &desk).await, "Wrong email or password");
	server.login(EMAIL, "a new password", &desk).await.unwrap();
}

#[sqlx::test]
async fn guessing_and_sending_are_limited(pool: MySqlPool) {
	let server = Server::start(pool).await;
	let desk = computer("Desk");
	server.sign_up(EMAIL, &desk).await;
	refused(server.client.forgot(EMAIL).await, "Wait a minute");
	for _ in 0..10 {
		refused(
			server.login(EMAIL, "wrong password", &desk).await,
			"Wrong email or password",
		);
	}
	refused(server.login(EMAIL, PASSWORD, &desk).await, "Too many tries");
}

#[sqlx::test]
async fn bad_input_is_refused(pool: MySqlPool) {
	let server = Server::start(pool).await;
	for email in [
		"",
		"ada",
		"ada@localhost",
		"a b@example.com",
		"ada@example.com\r\nBcc: eve@example.com",
	] {
		refused(server.client.register(email, PASSWORD).await, "email address");
	}
	refused(server.client.register(EMAIL, "short").await, "at least 10");
	let session = server.sign_up(EMAIL, &computer("\u{7}")).await;
	assert_eq!(
		next_list(&mut server.listen(&session), |_| true).await[0].name,
		"Computer"
	);
	for name in ["", "  ", "a\nb", &"x".repeat(65)] {
		refused(
			server.client.rename(&session.token, session.device, name).await,
			"1 to 64",
		);
	}
	server
		.client
		.rename(&session.token, session.device, "Büro 🖥")
		.await
		.unwrap();
	assert_eq!(server.client.logout("not a token").await, Err(Error::SignedOut));
}

#[sqlx::test]
async fn secrets_are_not_stored(pool: MySqlPool) {
	let server = Server::start(pool).await;
	let session = server.sign_up(EMAIL, &computer("Desk")).await;
	let (token, password): (Vec<u8>, String) =
		sqlx::query_as("SELECT d.token_hash, u.password_hash FROM devices d JOIN users u ON u.id = d.user_id")
			.fetch_one(&server.pool)
			.await
			.unwrap();
	assert_ne!(data_encoding::HEXLOWER.encode(&token), session.token);
	assert!(password.starts_with("$argon2id$"));
	let codes: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM email_codes")
		.fetch_one(&server.pool)
		.await
		.unwrap();
	assert_eq!(codes, 0, "used codes are deleted");
}

/// Requests the app's client would never make.
struct RawClient {
	http: reqwest::Client,
	address: String,
}

fn raw_client(address: &str) -> RawClient {
	RawClient {
		http: reqwest::Client::new(),
		address: address.to_string(),
	}
}

impl RawClient {
	async fn challenge(&self) -> String {
		let response = self
			.http
			.get(format!("{}/auth/challenge", self.address))
			.send()
			.await
			.unwrap();
		response.json::<zestrel_protocol::Challenge>().await.unwrap().challenge
	}

	async fn login(&self, email: &str, key: &str, challenge: &str, signature: &str) -> u16 {
		let body = serde_json::json!({
			"email": email,
			"password": PASSWORD,
			"device": {
				"name": "Stolen", "system": "windows", "key": key, "challenge": challenge, "signature": signature,
			},
		});
		let request = self.http.post(format!("{}/auth/login", self.address)).json(&body);
		request.send().await.unwrap().status().as_u16()
	}
}
