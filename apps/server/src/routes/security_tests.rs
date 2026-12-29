// Codes at sign-in, by email and from an authenticator app.

use sqlx::MySqlPool;
use zestrel_client::{Computer, Error, SignIn};
use zestrel_protocol::{CodeNeeded, CodeSource, LoginCode, Session};

use super::account_tests::{EMAIL, PASSWORD, Server, computer, other_than, refused};
use crate::util::authenticator::current_code;

const WRONG: &str = "wrong or has expired";
const USED: &str = "wrong or was already used";

impl Server {
	/// As if every sign-in so far came from somewhere else.
	async fn move_away(&self) {
		self.run("UPDATE authorized_ips SET ip = CONCAT('203.0.113.', FLOOR(RAND() * 250))")
			.await;
	}

	async fn run(&self, query: &'static str) {
		sqlx::query(query).execute(&self.pool).await.unwrap();
	}

	async fn asked(&self, email: &str, computer: &Computer) -> CodeNeeded {
		match self.client.login(email, PASSWORD, None, computer).await.unwrap() {
			SignIn::CodeNeeded(needed) => needed,
			SignIn::Done(_) => panic!("no code was needed"),
		}
	}

	async fn with_code(&self, needed: CodeNeeded, code: &str, computer: &Computer) -> Result<Session, Error> {
		let code = LoginCode {
			id: needed.id,
			code: code.to_string(),
		};
		match self.client.login(EMAIL, PASSWORD, Some(code), computer).await? {
			SignIn::Done(session) => Ok(session),
			SignIn::CodeNeeded(_) => panic!("asked again"),
		}
	}

	/// Returns the next code and the recovery codes.
	async fn add_authenticator(&self, session: &Session) -> (String, Vec<String>) {
		let new = self.client.start_authenticator(&session.token, PASSWORD).await.unwrap();
		let code = current_code(&new.secret, 0);
		let codes = self.client.confirm_authenticator(&session.token, &code).await.unwrap();
		(current_code(&new.secret, 1), codes)
	}
}

#[sqlx::test]
async fn an_unknown_address_needs_a_code_once(pool: MySqlPool) {
	let server = Server::start(pool).await;
	server.sign_up(EMAIL, &computer("Desk")).await;
	let laptop = computer("Laptop");
	server.login(EMAIL, PASSWORD, &laptop).await.unwrap();

	server.move_away().await;
	server.forget_sends().await;
	let sent = server.mail(2).await.len();
	let needed = server.asked(EMAIL, &laptop).await;
	assert_eq!(needed.source, CodeSource::Email);
	let code = server.last_code(sent + 1).await;
	assert!(server.mail(sent + 1).await[sent].text.contains("from 127.0.0.1"));
	refused(server.with_code(needed, other_than(&code), &laptop).await, WRONG);
	server.with_code(needed, &code, &laptop).await.unwrap();
	server.login(EMAIL, PASSWORD, &laptop).await.unwrap();

	// The code is used up.
	server.move_away().await;
	refused(server.with_code(needed, &code, &laptop).await, WRONG);
}

#[sqlx::test]
async fn addresses_are_forgotten_after_90_days(pool: MySqlPool) {
	let server = Server::start(pool).await;
	let desk = computer("Desk");
	server.sign_up(EMAIL, &desk).await;
	server
		.run("UPDATE authorized_ips SET last_login_at = NOW(3) - INTERVAL 89 DAY")
		.await;
	server.login(EMAIL, PASSWORD, &desk).await.unwrap();
	// That sign-in started the 90 days again.
	server
		.run("UPDATE authorized_ips SET last_login_at = last_login_at - INTERVAL 89 DAY")
		.await;
	server.login(EMAIL, PASSWORD, &desk).await.unwrap();
	server
		.run("UPDATE authorized_ips SET last_login_at = NOW(3) - INTERVAL 91 DAY")
		.await;
	server.forget_sends().await;
	server.asked(EMAIL, &desk).await;
}

#[sqlx::test]
async fn codes_only_work_for_their_own_account(pool: MySqlPool) {
	let server = Server::start(pool).await;
	let evil = computer("Evil");
	server.sign_up(EMAIL, &computer("Desk")).await;
	server.sign_up("eve@example.com", &evil).await;
	server.move_away().await;
	server.forget_sends().await;
	let sent = server.mail(2).await.len();
	let hers = server.asked("eve@example.com", &evil).await;
	let code = server.last_code(sent + 1).await;
	// Eve knows Ada's password, and has a code for her own account.
	refused(server.with_code(hers, &code, &evil).await, WRONG);
	// A code for a new password doesn't sign in either.
	server.forget_sends().await;
	let id = Some(server.client.forgot(EMAIL).await.unwrap());
	let code = server.last_code(sent + 2).await;
	let source = CodeSource::Email;
	refused(server.with_code(CodeNeeded { source, id }, &code, &evil).await, WRONG);
}

#[sqlx::test]
async fn a_wrong_password_sends_and_shows_nothing(pool: MySqlPool) {
	let server = Server::start(pool).await;
	let desk = computer("Desk");
	server.sign_up(EMAIL, &desk).await;
	server.move_away().await;
	refused(
		server.login(EMAIL, "wrong password", &desk).await,
		"Wrong email or password",
	);
	assert_eq!(server.mail(1).await.len(), 1);
}

#[sqlx::test]
async fn a_new_password_ends_what_the_old_one_allowed(pool: MySqlPool) {
	let server = Server::start(pool).await;
	let desk = computer("Desk");
	server.sign_up(EMAIL, &desk).await;
	server.move_away().await;
	server.forget_sends().await;
	let old = server.asked(EMAIL, &desk).await;
	let old_code = server.last_code(2).await;
	server.forget_sends().await;
	let id = server.client.forgot(EMAIL).await.unwrap();
	let code = server.last_code(3).await;
	server.client.reset(id, &code, PASSWORD).await.unwrap();
	let ips: Vec<String> = sqlx::query_scalar("SELECT ip FROM authorized_ips")
		.fetch_all(&server.pool)
		.await
		.unwrap();
	assert_eq!(ips, ["127.0.0.1"], "only where the new password was chosen");
	server.login(EMAIL, PASSWORD, &desk).await.unwrap();
	server.move_away().await;
	refused(server.with_code(old, &old_code, &desk).await, WRONG);
}

#[sqlx::test]
async fn an_authenticator_app_replaces_email(pool: MySqlPool) {
	let server = Server::start(pool).await;
	let desk = computer("Desk");
	let session = server.sign_up(EMAIL, &desk).await;
	refused(
		server
			.client
			.start_authenticator(&session.token, "wrong password")
			.await,
		"password is wrong",
	);
	let new = server
		.client
		.start_authenticator(&session.token, PASSWORD)
		.await
		.unwrap();
	refused(server.client.confirm_authenticator(&session.token, "12345").await, USED);
	assert!(!server.client.security(&session.token).await.unwrap().has_authenticator);
	assert!(new.uri.contains(&new.secret));

	let (code, codes) = server.add_authenticator(&session).await;
	refused(
		server.client.start_authenticator(&session.token, PASSWORD).await,
		"Turn it off first",
	);
	let security = server.client.security(&session.token).await.unwrap();
	assert_eq!((security.has_authenticator, security.recovery_codes), (true, 8));

	server.move_away().await;
	let sent = server.mail(2).await.len();
	let needed = server.asked(EMAIL, &desk).await;
	assert_eq!((needed.source, needed.id), (CodeSource::Authenticator, None));
	server.with_code(needed, &code, &desk).await.unwrap();
	server.move_away().await;
	refused(server.with_code(needed, &code, &desk).await, USED);

	server.with_code(needed, &codes[0].to_lowercase(), &desk).await.unwrap();
	server.move_away().await;
	refused(server.with_code(needed, &codes[0], &desk).await, USED);
	assert_eq!(server.mail(sent).await.len(), sent, "no codes by email");
}

#[sqlx::test]
async fn a_new_password_does_not_get_around_the_authenticator(pool: MySqlPool) {
	let server = Server::start(pool).await;
	let desk = computer("Desk");
	let session = server.sign_up(EMAIL, &desk).await;
	let (_, codes) = server.add_authenticator(&session).await;
	server.forget_sends().await;
	let sent = server.mail(2).await.len();
	let id = server.client.forgot(EMAIL).await.unwrap();
	let code = server.last_code(sent + 1).await;
	server.client.reset(id, &code, PASSWORD).await.unwrap();
	let needed = server.asked(EMAIL, &desk).await;
	assert_eq!(needed.source, CodeSource::Authenticator);
	let session = server.with_code(needed, &codes[0], &desk).await.unwrap();

	refused(
		server
			.client
			.remove_authenticator(&session.token, "wrong password", &codes[1])
			.await,
		"password is wrong",
	);
	refused(
		server
			.client
			.remove_authenticator(&session.token, PASSWORD, &codes[0])
			.await,
		USED,
	);
	server
		.client
		.remove_authenticator(&session.token, PASSWORD, &codes[1])
		.await
		.unwrap();
	let security = server.client.security(&session.token).await.unwrap();
	assert_eq!((security.has_authenticator, security.recovery_codes), (false, 0));
}

#[sqlx::test]
async fn guessing_authenticator_codes_is_limited(pool: MySqlPool) {
	let server = Server::start(pool).await;
	let desk = computer("Desk");
	let session = server.sign_up(EMAIL, &desk).await;
	let (code, _) = server.add_authenticator(&session).await;
	server.move_away().await;
	let needed = server.asked(EMAIL, &desk).await;
	for _ in 0..10 {
		refused(server.with_code(needed, "not one", &desk).await, USED);
	}
	refused(server.with_code(needed, &code, &desk).await, "Too many wrong codes");
}

#[sqlx::test]
async fn an_address_can_be_forgotten_by_its_account(pool: MySqlPool) {
	let server = Server::start(pool).await;
	let desk = computer("Desk");
	let ada = server.sign_up(EMAIL, &desk).await;
	let eve = server.sign_up("eve@example.com", &computer("Evil")).await;
	let ip = server.client.security(&ada.token).await.unwrap().authorized_ips[0].clone();
	assert_eq!(ip.ip, "127.0.0.1");
	refused(
		server.client.forget_ip(&eve.token, ip.id).await,
		"isn't on your account",
	);
	server.client.forget_ip(&ada.token, ip.id).await.unwrap();
	server.forget_sends().await;
	server.asked(EMAIL, &desk).await;
	assert!(server.client.security("no token").await == Err(Error::SignedOut));
}
