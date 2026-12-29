use actix_web::{HttpResponse, Responder, delete, get, patch, web};
use sqlx::MySqlPool;
use uuid::Uuid;
use zestrel_protocol::{Account, MAX_NAME_LENGTH, Rename};

use crate::util::devices;
use crate::util::http_error::{Error, Result};
use crate::util::presence::Presence;
use crate::util::session::SignedIn;

/// GET /api/me
#[get("/me")]
async fn me(signed_in: SignedIn) -> impl Responder {
	HttpResponse::Ok().json(Account { email: signed_in.email })
}

/// GET /api/devices
#[get("/devices")]
async fn list(
	signed_in: SignedIn,
	pool: web::Data<MySqlPool>,
	presence: web::Data<Presence>,
) -> Result<impl Responder> {
	Ok(HttpResponse::Ok().json(devices::list(&pool, &presence, signed_in.user_id).await?))
}

/// PATCH /api/devices/{id}
#[patch("/devices/{id}")]
async fn rename(
	signed_in: SignedIn,
	id: web::Path<Uuid>,
	body: web::Json<Rename>,
	pool: web::Data<MySqlPool>,
	presence: web::Data<Presence>,
) -> Result<impl Responder> {
	let name = body.name.trim();
	if name.is_empty() || name.chars().count() > MAX_NAME_LENGTH || name.chars().any(char::is_control) {
		return Err(Error::BadRequest(format!(
			"Names have 1 to {MAX_NAME_LENGTH} characters."
		)));
	}
	devices::rename(&pool, &presence, signed_in.user_id, *id, name).await?;
	Ok(HttpResponse::NoContent().finish())
}

/// DELETE /api/devices/{id}: signs the computer out at once.
#[delete("/devices/{id}")]
async fn remove(
	signed_in: SignedIn,
	id: web::Path<Uuid>,
	pool: web::Data<MySqlPool>,
	presence: web::Data<Presence>,
) -> Result<impl Responder> {
	devices::remove(&pool, &presence, signed_in.user_id, *id).await?;
	Ok(HttpResponse::NoContent().finish())
}

pub fn configure(cfg: &mut web::ServiceConfig) {
	cfg.service(me).service(list).service(rename).service(remove);
}
