use actix_web::{HttpRequest, HttpResponse, Responder, delete, get, post, put, web};
use sqlx::MySqlPool;
use uuid::Uuid;
use zestrel_protocol::{ConfirmAuthenticator, RecoveryCodes, RemoveAuthenticator, Security, StartAuthenticator};

use crate::util::http_error::{Error, Result};
use crate::util::limits::{self, client_group};
use crate::util::mail::{self, Mailer};
use crate::util::session::SignedIn;
use crate::util::{authenticator, authorized_ips, password};

/// Someone who finds a computer signed in must not be able to change how the account is protected.
/// A wrong password isn't 401, because the app takes that to mean that it was signed out.
async fn check_password(req: &HttpRequest, pool: &MySqlPool, signed_in: &SignedIn, password: String) -> Result<()> {
	let from = client_group(req);
	limits::check_login(pool, &signed_in.email, &from).await?;
	let stored: Option<String> = sqlx::query_scalar("SELECT password_hash FROM users WHERE id = ?")
		.bind(signed_in.user_id)
		.fetch_optional(pool)
		.await?;
	if !password::matches(password, stored).await? {
		return Err(Error::BadRequest("That password is wrong.".to_string()));
	}
	limits::login_succeeded(pool, &signed_in.email, &from).await
}

/// GET /account/security
#[get("/security")]
async fn security(signed_in: SignedIn, pool: web::Data<MySqlPool>) -> Result<impl Responder> {
	let has_authenticator = authenticator::is_on(&mut *pool.acquire().await?, signed_in.user_id).await?;
	Ok(HttpResponse::Ok().json(Security {
		has_authenticator,
		recovery_codes: authenticator::recovery_codes_left(&pool, signed_in.user_id).await?,
		authorized_ips: authorized_ips::list(&pool, signed_in.user_id).await?,
	}))
}

/// POST /account/authenticator: makes the secret for an authenticator app.
#[post("/authenticator")]
async fn start(
	req: HttpRequest,
	signed_in: SignedIn,
	body: web::Json<StartAuthenticator>,
	pool: web::Data<MySqlPool>,
) -> Result<impl Responder> {
	check_password(&req, &pool, &signed_in, body.into_inner().password).await?;
	Ok(HttpResponse::Ok().json(authenticator::start(&pool, signed_in.user_id, &signed_in.email).await?))
}

/// PUT /account/authenticator: turns the app on, once it shows the right codes.
#[put("/authenticator")]
async fn confirm(
	req: HttpRequest,
	signed_in: SignedIn,
	body: web::Json<ConfirmAuthenticator>,
	pool: web::Data<MySqlPool>,
	mailer: web::Data<Mailer>,
) -> Result<impl Responder> {
	limits::check_code(&pool, &signed_in.email, &client_group(&req)).await?;
	let codes = authenticator::confirm(&pool, signed_in.user_id, &body.code).await?;
	limits::code_succeeded(&pool, &signed_in.email).await?;
	mailer.send_later(mail::authenticator_on(&signed_in.email));
	Ok(HttpResponse::Ok().json(RecoveryCodes { codes }))
}

/// POST /account/authenticator/remove: goes back to codes by email.
#[post("/authenticator/remove")]
async fn remove(
	req: HttpRequest,
	signed_in: SignedIn,
	body: web::Json<RemoveAuthenticator>,
	pool: web::Data<MySqlPool>,
	mailer: web::Data<Mailer>,
) -> Result<impl Responder> {
	let RemoveAuthenticator { password, code } = body.into_inner();
	check_password(&req, &pool, &signed_in, password).await?;
	limits::check_code(&pool, &signed_in.email, &client_group(&req)).await?;
	let mut db = pool.begin().await?;
	authenticator::use_code(&mut db, signed_in.user_id, &code).await?;
	authenticator::remove(&mut db, signed_in.user_id).await?;
	db.commit().await?;
	limits::code_succeeded(&pool, &signed_in.email).await?;
	mailer.send_later(mail::authenticator_off(&signed_in.email));
	Ok(HttpResponse::NoContent().finish())
}

/// DELETE /account/authorized-ips/{id}: asks for a code there again.
#[delete("/authorized-ips/{id}")]
async fn forget_ip(signed_in: SignedIn, id: web::Path<Uuid>, pool: web::Data<MySqlPool>) -> Result<impl Responder> {
	authorized_ips::forget(&pool, signed_in.user_id, *id).await?;
	Ok(HttpResponse::NoContent().finish())
}

pub fn configure(cfg: &mut web::ServiceConfig) {
	cfg.service(
		web::scope("account")
			.service(security)
			.service(start)
			.service(confirm)
			.service(remove)
			.service(forget_ip),
	);
}
