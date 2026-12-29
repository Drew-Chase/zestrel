use actix_web::{HttpRequest, HttpResponse, Responder, get, post, web};
use sqlx::MySqlPool;
use uuid::Uuid;
use zestrel_protocol::{
	Account, Challenge, CodeNeeded, CodeSent, CodeSource, Forgot, Login, LoginCode, Register, Reset, Session, Verify,
	normalize_email,
};

use crate::util::codes::{self, Purpose};
use crate::util::device_key::Challenges;
use crate::util::devices::{self, Arrival};
use crate::util::http_error::{Error, Result};
use crate::util::limits::{self, client_address, client_group, client_ip};
use crate::util::mail::{self, Mail, Mailer};
use crate::util::presence::Presence;
use crate::util::session::{SignedIn, Token};
use crate::util::{authenticator, authorized_ips, password};

async fn has_account(pool: &MySqlPool, email: &str) -> Result<bool> {
	let found: Option<i32> = sqlx::query_scalar("SELECT 1 FROM users WHERE email = ?")
		.bind(email)
		.fetch_optional(pool)
		.await?;
	Ok(found.is_some())
}

/// GET /auth/challenge: something for a computer to sign before it signs in.
#[get("/challenge")]
async fn challenge(challenges: web::Data<Challenges>) -> impl Responder {
	HttpResponse::Ok().json(Challenge {
		challenge: challenges.issue(),
	})
}

/// POST /auth/register: emails a code. The account is created by `verify`.
#[post("/register")]
async fn register(
	req: HttpRequest,
	body: web::Json<Register>,
	pool: web::Data<MySqlPool>,
	mailer: web::Data<Mailer>,
) -> Result<impl Responder> {
	let Register { email, password } = body.into_inner();
	let email = mail::address(&email)?;
	password::check_strength(&password)?;
	limits::check_send(&pool, &email, &client_group(&req)).await?;

	// Both cases do the same work and send one message, so neither the answer nor its timing tells them apart.
	let password_hash = password::hash(password).await?;
	let code = codes::create(&pool, Purpose::Register, &email, Some(&password_hash)).await?;
	let message = if has_account(&pool, &email).await? {
		mail::already_registered(&email)
	} else {
		mail::register_code(&email, &code.code)
	};
	send_code(&mailer, message).await?;
	Ok(HttpResponse::Accepted().json(CodeSent { id: code.id }))
}

/// POST /auth/verify: creates the account and signs the computer in.
#[post("/verify")]
async fn verify(
	req: HttpRequest,
	body: web::Json<Verify>,
	pool: web::Data<MySqlPool>,
	challenges: web::Data<Challenges>,
	presence: web::Data<Presence>,
) -> Result<impl Responder> {
	let Verify { id, code, device } = body.into_inner();
	let wrong = || Error::BadRequest("That code is wrong or has expired.".to_string());
	let used = codes::check(&pool, Purpose::Register, id, &code).await?;
	let key = challenges.check(&device, &used.email)?;
	let password_hash = used.password_hash.ok_or_else(wrong)?;

	let user = Uuid::new_v4();
	let token = Token::new();
	let mut db = pool.begin().await?;
	if !codes::use_up(&mut db, Purpose::Register, id, &used.email).await? {
		return Err(wrong());
	}
	let created = sqlx::query("INSERT IGNORE INTO users (id, email, password_hash) VALUES (?, ?, ?)")
		.bind(user)
		.bind(&used.email)
		.bind(password_hash)
		.execute(&mut *db)
		.await?;
	if created.rows_affected() == 0 {
		return Err(wrong());
	}
	authorized_ips::authorize(&mut db, user, client_ip(&req).as_deref()).await?;
	let arrival = devices::sign_in(&mut db, user, key, &device, &token, client_address(&req)).await?;
	db.commit().await?;
	announce(&presence, user, &arrival);
	Ok(HttpResponse::Created().json(Session {
		token: token.text,
		device: arrival.device,
		account: Account { email: used.email },
	}))
}

/// POST /auth/login: answers 403 when a code is needed too. The same request with the code then signs in.
#[post("/login")]
async fn login(
	req: HttpRequest,
	body: web::Json<Login>,
	pool: web::Data<MySqlPool>,
	challenges: web::Data<Challenges>,
	presence: web::Data<Presence>,
	mailer: web::Data<Mailer>,
) -> Result<impl Responder> {
	let Login {
		email,
		password,
		device,
		code,
	} = body.into_inner();
	let email = normalize_email(&email);
	let from = client_group(&req);
	let key = challenges.check(&device, &email)?;
	if email.len() > 254 {
		return Err(Error::Unauthorized("Wrong email or password.".to_string()));
	}
	limits::check_login(&pool, &email, &from).await?;

	let user: Option<(Uuid, String)> = sqlx::query_as("SELECT id, password_hash FROM users WHERE email = ?")
		.bind(&email)
		.fetch_optional(pool.get_ref())
		.await?;
	let (user, stored) = user.unzip();
	let is_right = password::matches(password, stored.clone()).await?;
	let (Some(user), Some(stored), true) = (user, stored, is_right) else {
		return Err(Error::Unauthorized("Wrong email or password.".to_string()));
	};
	limits::login_succeeded(&pool, &email, &from).await?;

	let ip = client_ip(&req);
	let second_step = second_step(&pool, user, &email, ip.as_deref(), &from, code).await?;
	if let SecondStep::Ask(source) = second_step {
		let id = match source {
			CodeSource::Email => Some(send_login_code(&pool, &mailer, &email, &from, &req).await?),
			_ => None,
		};
		return Err(Error::CodeNeeded(CodeNeeded { source, id }));
	}

	let token = Token::new();
	let mut db = pool.begin().await?;
	// A reset that finished meanwhile signed everything out, so the old password must not add a computer after it.
	let current: Option<String> = sqlx::query_scalar("SELECT password_hash FROM users WHERE id = ? FOR UPDATE")
		.bind(user)
		.fetch_optional(&mut *db)
		.await?;
	if current != Some(stored) {
		return Err(Error::Unauthorized("Wrong email or password.".to_string()));
	}
	match second_step {
		SecondStep::Emailed(id) => {
			if !codes::use_up(&mut db, Purpose::Login, id, &email).await? {
				return Err(Error::BadRequest("That code is wrong or has expired.".to_string()));
			}
		}
		SecondStep::Authenticator(code) => authenticator::use_code(&mut db, user, &code).await?,
		SecondStep::NotNeeded | SecondStep::Ask(_) => {}
	}
	authorized_ips::authorize(&mut db, user, ip.as_deref()).await?;
	let arrival = devices::sign_in(&mut db, user, key, &device, &token, client_address(&req)).await?;
	db.commit().await?;
	limits::code_succeeded(&pool, &email).await?;
	announce(&presence, user, &arrival);
	if arrival.is_new {
		mailer.send_later(mail::new_device(&email, &devices::clean_name(&device.name)));
	}
	Ok(HttpResponse::Ok().json(Session {
		token: token.text,
		device: arrival.device,
		account: Account { email },
	}))
}

/// What a sign-in with the right password still has to do.
enum SecondStep {
	NotNeeded,
	Ask(CodeSource),
	/// The code from this email was right.
	Emailed(Uuid),
	/// Not checked yet, only counted as a guess. Checking uses it up, which belongs to the sign-in's transaction.
	Authenticator(String),
}

async fn second_step(
	pool: &MySqlPool,
	user: Uuid,
	email: &str,
	ip: Option<&str>,
	from: &str,
	code: Option<LoginCode>,
) -> Result<SecondStep> {
	let (is_authorized, has_authenticator) = {
		let mut db = pool.acquire().await?;
		(
			authorized_ips::is_authorized(&mut db, user, ip).await?,
			authenticator::is_on(&mut db, user).await?,
		)
	};
	if is_authorized {
		return Ok(SecondStep::NotNeeded);
	}
	match (code, has_authenticator) {
		(Some(LoginCode { code, .. }), true) => {
			limits::check_code(pool, email, from).await?;
			Ok(SecondStep::Authenticator(code))
		}
		(Some(LoginCode { id: Some(id), code }), false) => {
			let sent = codes::check(pool, Purpose::Login, id, &code).await?;
			// Someone else's code, sent for their own account.
			if sent.email != email {
				return Err(Error::BadRequest("That code is wrong or has expired.".to_string()));
			}
			Ok(SecondStep::Emailed(id))
		}
		(_, true) => Ok(SecondStep::Ask(CodeSource::Authenticator)),
		(_, false) => Ok(SecondStep::Ask(CodeSource::Email)),
	}
}

async fn send_login_code(
	pool: &MySqlPool,
	mailer: &Mailer,
	email: &str,
	from: &str,
	req: &HttpRequest,
) -> Result<Uuid> {
	limits::check_send(pool, email, from).await?;
	let code = codes::create(pool, Purpose::Login, email, None).await?;
	let address = client_address(req).map_or_else(|| "an unknown address".to_string(), |ip| ip.to_string());
	send_code(mailer, mail::login_code(email, &code.code, &address)).await?;
	Ok(code.id)
}

/// Sends mail that someone waits for, so they have to know when it fails.
async fn send_code(mailer: &Mailer, message: Mail) -> Result<()> {
	mailer.send(message).await.map_err(|e| {
		tracing::error!("code not sent: {e:#}");
		Error::Unavailable("We couldn't send you an email. Please try again later.".to_string())
	})
}

/// Connections from before this sign-in used a token that no longer works.
fn announce(presence: &Presence, user: Uuid, arrival: &Arrival) {
	match arrival.before {
		Some((owner, device)) => {
			presence.signed_out(owner, device);
			if owner != user {
				presence.changed(user);
			}
		}
		None => presence.changed(user),
	}
}

/// POST /auth/logout: signs out the computer that asks, and takes it off the account.
#[post("/logout")]
async fn logout(
	signed_in: SignedIn,
	pool: web::Data<MySqlPool>,
	presence: web::Data<Presence>,
) -> Result<impl Responder> {
	devices::remove(&pool, &presence, signed_in.user_id, signed_in.device_id).await?;
	Ok(HttpResponse::NoContent().finish())
}

/// POST /auth/forgot: emails a code when there is an account, and answers the same when there isn't.
#[post("/forgot")]
async fn forgot(
	req: HttpRequest,
	body: web::Json<Forgot>,
	pool: web::Data<MySqlPool>,
	mailer: web::Data<Mailer>,
) -> Result<impl Responder> {
	let email = mail::address(&body.email)?;
	limits::check_send(&pool, &email, &client_group(&req)).await?;
	let code = codes::create(&pool, Purpose::Reset, &email, None).await?;
	if has_account(&pool, &email).await? {
		mailer.send_later(mail::reset_code(&email, &code.code));
	}
	Ok(HttpResponse::Accepted().json(CodeSent { id: code.id }))
}

/// POST /auth/reset: changes the password and signs out every computer. An authenticator app stays on.
#[post("/reset")]
async fn reset(
	req: HttpRequest,
	body: web::Json<Reset>,
	pool: web::Data<MySqlPool>,
	presence: web::Data<Presence>,
	mailer: web::Data<Mailer>,
) -> Result<impl Responder> {
	let Reset { id, code, password } = body.into_inner();
	let wrong = || Error::BadRequest("That code is wrong or has expired.".to_string());
	password::check_strength(&password)?;
	let used = codes::check(&pool, Purpose::Reset, id, &code).await?;
	let password_hash = password::hash(password).await?;

	let mut db = pool.begin().await?;
	if !codes::use_up(&mut db, Purpose::Reset, id, &used.email).await? {
		return Err(wrong());
	}
	let user: Uuid = sqlx::query_scalar("SELECT id FROM users WHERE email = ? FOR UPDATE")
		.bind(&used.email)
		.fetch_optional(&mut *db)
		.await?
		.ok_or_else(wrong)?;
	sqlx::query("UPDATE users SET password_hash = ? WHERE id = ?")
		.bind(password_hash)
		.bind(user)
		.execute(&mut *db)
		.await?;
	let signed_out: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM devices WHERE user_id = ?")
		.bind(user)
		.fetch_all(&mut *db)
		.await?;
	sqlx::query("DELETE FROM devices WHERE user_id = ?")
		.bind(user)
		.execute(&mut *db)
		.await?;
	sqlx::query("DELETE FROM email_codes WHERE purpose = 'login' AND email = ?")
		.bind(&used.email)
		.execute(&mut *db)
		.await?;
	authorized_ips::forget_all(&mut db, user).await?;
	// The code came from the mailbox, which is all that signing in here would ask for. An authenticator app asks for more.
	if !authenticator::is_on(&mut db, user).await? {
		authorized_ips::authorize(&mut db, user, client_ip(&req).as_deref()).await?;
	}
	sqlx::query("DELETE FROM attempts WHERE kind = 'login' AND email = ?")
		.bind(&used.email)
		.execute(&mut *db)
		.await?;
	db.commit().await?;
	for device in signed_out {
		presence.signed_out(user, device);
	}
	mailer.send_later(mail::password_changed(&used.email));
	Ok(HttpResponse::NoContent().finish())
}

pub fn configure(cfg: &mut web::ServiceConfig) {
	cfg.service(
		web::scope("auth")
			.service(challenge)
			.service(register)
			.service(verify)
			.service(login)
			.service(logout)
			.service(forgot)
			.service(reset),
	);
}
