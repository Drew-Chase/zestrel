use actix_web::{HttpRequest, HttpResponse, Responder, delete, get, post, put, web};
use sqlx::MySqlPool;
use uuid::Uuid;
use zestrel_protocol::{Invite, Share};

use crate::util::friends;
use crate::util::http_error::{Error, Result};
use crate::util::limits::{self, client_group};
use crate::util::mail::{self, Mailer};
use crate::util::presence::Presence;
use crate::util::session::SignedIn;

/// GET /overview: what the live connection also sends.
#[get("/overview")]
async fn overview(
	signed_in: SignedIn,
	pool: web::Data<MySqlPool>,
	presence: web::Data<Presence>,
) -> Result<impl Responder> {
	Ok(HttpResponse::Ok().json(friends::overview(&pool, &presence, &signed_in).await?))
}

/// POST /friends: invites someone. The answer is the same whether or not they have an account.
#[post("/friends")]
async fn invite(
	req: HttpRequest,
	signed_in: SignedIn,
	body: web::Json<Invite>,
	pool: web::Data<MySqlPool>,
	presence: web::Data<Presence>,
	mailer: web::Data<Mailer>,
) -> Result<impl Responder> {
	let email = mail::address(&body.email)?;
	limits::check_invite(&pool, &signed_in.email, &client_group(&req)).await?;
	if friends::invite(&pool, &presence, &signed_in, &email).await? {
		mailer.send_later(mail::invitation(&email, &signed_in.email));
	}
	Ok(HttpResponse::Accepted().finish())
}

/// DELETE /friends/{id}
#[delete("/friends/{id}")]
async fn unfriend(
	signed_in: SignedIn,
	id: web::Path<Uuid>,
	pool: web::Data<MySqlPool>,
	presence: web::Data<Presence>,
) -> Result<impl Responder> {
	friends::unfriend(&pool, &presence, &signed_in, *id).await?;
	Ok(HttpResponse::NoContent().finish())
}

/// PUT /friend-requests/{id}: accepts an invitation.
#[put("/friend-requests/{id}")]
async fn accept(
	signed_in: SignedIn,
	id: web::Path<Uuid>,
	pool: web::Data<MySqlPool>,
	presence: web::Data<Presence>,
) -> Result<impl Responder> {
	friends::accept(&pool, &presence, &signed_in, *id).await?;
	Ok(HttpResponse::NoContent().finish())
}

/// DELETE /friend-requests/{id}: declines a received invitation, or takes back a sent one.
#[delete("/friend-requests/{id}")]
async fn dismiss(
	signed_in: SignedIn,
	id: web::Path<Uuid>,
	pool: web::Data<MySqlPool>,
	presence: web::Data<Presence>,
) -> Result<impl Responder> {
	friends::dismiss(&pool, &presence, &signed_in, *id).await?;
	Ok(HttpResponse::NoContent().finish())
}

/// PUT /devices/{id}/friends/{friend}: lets a friend use a computer.
#[put("/devices/{id}/friends/{friend}")]
async fn share(
	signed_in: SignedIn,
	path: web::Path<(Uuid, Uuid)>,
	body: web::Bytes,
	pool: web::Data<MySqlPool>,
	presence: web::Data<Presence>,
) -> Result<impl Responder> {
	let (device, friend) = path.into_inner();
	// Older apps send nothing. Anything else must not end up as a share without limits.
	let share: Option<Share> = match body.is_empty() {
		true => None,
		false => Some(
			serde_json::from_slice(&body)
				.map_err(|_| Error::BadRequest("That's no way to share a computer.".to_string()))?,
		),
	};
	let control = share.map(|share| share.control);
	friends::share(&pool, &presence, &signed_in, (device, friend), control).await?;
	Ok(HttpResponse::NoContent().finish())
}

/// DELETE /devices/{id}/friends/{friend}
#[delete("/devices/{id}/friends/{friend}")]
async fn unshare(
	signed_in: SignedIn,
	path: web::Path<(Uuid, Uuid)>,
	pool: web::Data<MySqlPool>,
	presence: web::Data<Presence>,
) -> Result<impl Responder> {
	let (device, friend) = path.into_inner();
	friends::unshare(&pool, &presence, &signed_in, device, friend).await?;
	Ok(HttpResponse::NoContent().finish())
}

pub fn configure(cfg: &mut web::ServiceConfig) {
	cfg.service(overview)
		.service(invite)
		.service(unfriend)
		.service(accept)
		.service(dismiss)
		.service(share)
		.service(unshare);
}
