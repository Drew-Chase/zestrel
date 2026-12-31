use actix_web::{HttpResponse, Responder, post, web};
use sqlx::MySqlPool;
use uuid::Uuid;
use zestrel_protocol::Route;

use crate::util::config::RelaySettings;
use crate::util::hosts;
use crate::util::http_error::{Error, Result};
use crate::util::presence::{Part, Presence, Refusal};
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
	// Read before it hears of the visitor, who has to come within a minute.
	let host_key = hosts::key(&pool, *id).await?;
	let is_own = owner == signed_in.user_id;
	let (part, addresses) = presence.announce(owner, *id, visitor, is_own).map_err(|refusal| {
		Error::BadRequest(match refusal {
			Refusal::Busy => "Someone else is connected to that computer.".to_string(),
			Refusal::Outdated => {
				"That computer needs the newest Zestrel first, because its owner limits what you may use.".to_string()
			}
			Refusal::NotHosting if presence.is_online(owner, *id) => {
				"That computer doesn't accept connections.".to_string()
			}
			Refusal::NotHosting => "That computer is offline.".to_string(),
		})
	})?;
	let key = match part {
		Part::App => key,
		Part::SystemHost => host_key.ok_or_else(visits::not_found)?,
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
