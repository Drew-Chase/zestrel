use actix_web::{HttpResponse, Responder, delete, post, web};
use sqlx::MySqlPool;
use zestrel_protocol::{HostTicket, NewHost};

use crate::util::hosts::{self, Tickets};
use crate::util::http_error::Result;
use crate::util::presence::Presence;
use crate::util::session::SignedIn;

/// POST /host/ticket: lets this computer get a system host within five minutes.
#[post("/host/ticket")]
async fn ticket(signed_in: SignedIn, tickets: web::Data<Tickets>) -> impl Responder {
	HttpResponse::Ok().json(HostTicket {
		ticket: tickets.issue(signed_in.device_id),
	})
}

/// POST /host: sets up the system host of the computer that asked for the ticket.
#[post("/host")]
async fn add(
	body: web::Json<NewHost>,
	pool: web::Data<MySqlPool>,
	tickets: web::Data<Tickets>,
	presence: web::Data<Presence>,
) -> Result<impl Responder> {
	let (user, session) = hosts::add(&pool, &tickets, &body).await?;
	// The one before has to go.
	presence.host_changed(user, session.device);
	Ok(HttpResponse::Ok().json(session))
}

/// DELETE /host: turns this computer's system host off.
#[delete("/host")]
async fn remove(
	signed_in: SignedIn,
	pool: web::Data<MySqlPool>,
	presence: web::Data<Presence>,
) -> Result<impl Responder> {
	hosts::remove(&pool, signed_in.device_id).await?;
	presence.host_changed(signed_in.user_id, signed_in.device_id);
	Ok(HttpResponse::NoContent().finish())
}

pub fn configure(cfg: &mut web::ServiceConfig) {
	cfg.service(ticket).service(add).service(remove);
}
