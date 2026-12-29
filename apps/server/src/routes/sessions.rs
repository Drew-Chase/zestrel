use actix_web::{HttpResponse, Responder, post, web};
use sqlx::MySqlPool;
use uuid::Uuid;
use zestrel_protocol::Route;

use crate::util::config::RelaySettings;
use crate::util::http_error::{Error, Result};
use crate::util::presence::Presence;
use crate::util::session::SignedIn;
use crate::util::visits;

/// POST /devices/{id}/sessions: tells a computer to expect the one asking, and answers how to reach it.
#[post("/devices/{id}/sessions")]
async fn start(
	signed_in: SignedIn,
	id: web::Path<Uuid>,
	pool: web::Data<MySqlPool>,
	presence: web::Data<Presence>,
	relay: web::Data<RelaySettings>,
) -> Result<impl Responder> {
	let visitor = visits::visitor(&pool, signed_in.device_id, *id)
		.await?
		.ok_or_else(visits::not_found)?;
	let (owner, key) = visits::host(&pool, *id).await?;
	let Some(addresses) = presence.announce(owner, *id, visitor) else {
		return Err(Error::BadRequest(match presence.is_online(owner, *id) {
			true => "That computer doesn't accept connections.".to_string(),
			false => "That computer is offline.".to_string(),
		}));
	};
	Ok(HttpResponse::Ok().json(Route {
		key: data_encoding::HEXLOWER.encode(&key),
		addresses,
		relay: visits::relay_pass(&pool, &relay, signed_in.device_id).await?,
	}))
}

pub fn configure(cfg: &mut web::ServiceConfig) {
	cfg.service(start);
}
