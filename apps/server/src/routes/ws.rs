// The connection every signed-in computer keeps open. It is what makes a computer online, and it brings the
// account's computers and friends whenever something about them changes.

use std::time::{Duration, Instant};

use actix_web::{HttpRequest, HttpResponse, get, web};
use actix_ws::{AggregatedMessage, CloseCode, CloseReason, MessageStream};
use futures_util::StreamExt;
use sqlx::MySqlPool;
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::time::interval;
use tracing::*;
use zestrel_protocol::ServerMessage;

use crate::util::limits::client_address;
use crate::util::presence::{Event, Presence};
use crate::util::session::SignedIn;
use crate::util::{devices, friends};

const PING_EVERY: Duration = Duration::from_secs(20);
/// A computer that lost its network doesn't say goodbye.
const GONE_AFTER: Duration = Duration::from_secs(50);
const MAX_MESSAGE: usize = 4096;

/// GET /api/ws
#[get("/ws")]
async fn connect(
	signed_in: SignedIn,
	req: HttpRequest,
	stream: web::Payload,
	pool: web::Data<MySqlPool>,
	presence: web::Data<Presence>,
) -> actix_web::Result<HttpResponse> {
	let address = client_address(&req);
	let (response, session, messages) = actix_ws::handle(&req, stream)?;
	devices::seen(&pool, signed_in.device_id, address).await?;
	actix_web::rt::spawn(async move {
		let (online, events) = presence.connect(signed_in.user_id, signed_in.device_id);
		let reason = serve(&signed_in, session.clone(), messages, events, &pool, &presence).await;
		// Written before going offline, because that makes the others look at the list again.
		if let Err(e) = devices::seen(&pool, signed_in.device_id, address).await {
			warn!("a computer's last visit was not saved: {e}");
		}
		drop(online);
		let _ = session.close(reason).await;
	});
	Ok(response)
}

async fn serve(
	signed_in: &SignedIn,
	mut session: actix_ws::Session,
	messages: MessageStream,
	mut events: UnboundedReceiver<Event>,
	pool: &MySqlPool,
	presence: &Presence,
) -> Option<CloseReason> {
	let mut messages = messages
		.max_frame_size(MAX_MESSAGE)
		.aggregate_continuations()
		.max_continuation_size(MAX_MESSAGE);
	let mut ping = interval(PING_EVERY);
	let mut last_sent = None;
	let mut last_heard = Instant::now();
	loop {
		tokio::select! {
			event = events.recv() => {
				let mut event = event?;
				// Several changes at once need only one new list.
				while event == Event::Changed && let Ok(next) = events.try_recv() {
					event = next;
				}
				let message = match event {
					Event::Replaced => return Some(CloseCode::Policy.into()),
					Event::SignedOut => ServerMessage::SignedOut,
					Event::Changed => match friends::overview(pool, presence, signed_in).await {
						// Friends' changes are announced even when they show nothing new here.
						Ok(overview) if last_sent.as_ref() == Some(&overview) => continue,
						Ok(overview) if overview.devices.iter().any(|device| device.id == signed_in.device_id) => {
							last_sent = Some(overview.clone());
							ServerMessage::Overview(overview)
						}
						Ok(_) => ServerMessage::SignedOut,
						Err(e) => {
							error!("the account could not be read: {e}");
							return Some(CloseCode::Error.into());
						}
					},
				};
				let text = serde_json::to_string(&message).expect("messages are plain data");
				session.text(text).await.ok()?;
				if message == ServerMessage::SignedOut {
					return Some(CloseCode::Normal.into());
				}
			}
			message = messages.next() => {
				last_heard = Instant::now();
				match message?.ok()? {
					AggregatedMessage::Ping(content) => session.pong(&content).await.ok()?,
					AggregatedMessage::Close(reason) => return reason,
					_ => {}
				}
			}
			_ = ping.tick() => {
				if last_heard.elapsed() > GONE_AFTER {
					return None;
				}
				session.ping(b"").await.ok()?;
			}
		}
	}
}

pub fn configure(cfg: &mut web::ServiceConfig) {
	cfg.service(connect);
}
