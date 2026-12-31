// The connection every signed-in computer keeps open. It is what makes a computer online, and it brings the
// account's computers and friends whenever something about them changes.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::time::{Duration, Instant};

use actix_web::{HttpRequest, HttpResponse, get, web};
use actix_ws::{AggregatedMessage, CloseCode, CloseReason, MessageStream};
use futures_util::StreamExt;
use sqlx::MySqlPool;
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::time::interval;
use tracing::*;
use uuid::Uuid;
use zestrel_protocol::{ClientMessage, Control, Hosting, MAX_ADDRESSES, MAX_VISITORS, ServerMessage};

use crate::util::config::RelaySettings;
use crate::util::limits::client_address;
use crate::util::presence::{Event, Online, Part, Presence};
use crate::util::session::{SignedIn, SystemHost};
use crate::util::{devices, friends, hosts, visits};

const PING_EVERY: Duration = Duration::from_secs(20);
/// A computer that lost its network doesn't say goodbye.
const GONE_AFTER: Duration = Duration::from_secs(50);
const MAX_MESSAGE: usize = 4096;
/// Relay passes last a day.
const NEW_PASS_EVERY: Duration = Duration::from_secs(12 * 60 * 60);

/// GET /ws
#[get("/ws")]
async fn connect(
	signed_in: SignedIn,
	req: HttpRequest,
	stream: web::Payload,
	pool: web::Data<MySqlPool>,
	presence: web::Data<Presence>,
	relay: web::Data<RelaySettings>,
) -> actix_web::Result<HttpResponse> {
	open(signed_in, None, req, stream, (pool, presence, relay)).await
}

/// GET /host/ws: the same for the system host of a computer, which only hears about sessions.
#[get("/host/ws")]
async fn connect_host(
	host: SystemHost,
	req: HttpRequest,
	stream: web::Payload,
	pool: web::Data<MySqlPool>,
	presence: web::Data<Presence>,
	relay: web::Data<RelaySettings>,
) -> actix_web::Result<HttpResponse> {
	open(host.computer, Some(host.token), req, stream, (pool, presence, relay)).await
}

type Shared = (web::Data<MySqlPool>, web::Data<Presence>, web::Data<RelaySettings>);

/// `host_token` is only there for a system host.
async fn open(
	signed_in: SignedIn,
	host_token: Option<String>,
	req: HttpRequest,
	stream: web::Payload,
	(pool, presence, relay): Shared,
) -> actix_web::Result<HttpResponse> {
	let address = client_address(&req);
	let (response, session, messages) = actix_ws::handle(&req, stream)?;
	devices::seen(&pool, signed_in.device_id, address).await?;
	actix_web::rt::spawn(async move {
		let (online, events) = presence.connect(
			signed_in.user_id,
			signed_in.device_id,
			match host_token {
				Some(_) => Part::SystemHost,
				None => Part::App,
			},
		);
		let reason = serve(
			(&signed_in, host_token.as_deref()),
			session.clone(),
			messages,
			(&online, events),
			&pool,
			&presence,
			&relay,
		)
		.await;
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
	(signed_in, host_token): (&SignedIn, Option<&str>),
	mut session: actix_ws::Session,
	messages: MessageStream,
	(online, mut events): (&Online, UnboundedReceiver<Event>),
	pool: &MySqlPool,
	presence: &Presence,
	relay: &RelaySettings,
) -> Option<CloseReason> {
	let mut messages = messages
		.max_frame_size(MAX_MESSAGE)
		.aggregate_continuations()
		.max_continuation_size(MAX_MESSAGE);
	let mut ping = interval(PING_EVERY);
	let mut new_pass = interval(NEW_PASS_EVERY);
	let mut last_sent = None;
	let mut guests = Guests::default();
	let mut last_heard = Instant::now();
	loop {
		tokio::select! {
			event = events.recv() => {
				let mut event = Some(event?);
				// Several changes at once need only one new list.
				let mut has_changed = false;
				let mut is_in_doubt = false;
				while let Some(next) = event {
					match next {
						Event::Changed => has_changed = true,
						Event::Replaced => return Some(CloseCode::Policy.into()),
						Event::SignedOut => {
							send(&mut session, &ServerMessage::SignedOut).await?;
							return Some(CloseCode::Normal.into());
						}
						Event::HostChanged => is_in_doubt = true,
						Event::Visitor(visitor) => send(&mut session, &ServerMessage::Visitor(visitor)).await?,
					}
					event = events.try_recv().ok();
				}
				if is_in_doubt && let Some(token) = host_token {
					match hosts::is_current(pool, token).await {
						Ok(true) => {}
						Ok(false) => {
							send(&mut session, &ServerMessage::SignedOut).await?;
							return Some(CloseCode::Normal.into());
						}
						Err(e) => {
							error!("a host could not be checked: {e}");
							return Some(CloseCode::Error.into());
						}
					}
				}
				if !has_changed {
					continue;
				}
				guests.check(&mut session, pool, signed_in).await?;
				if host_token.is_some() {
					continue;
				}
				match friends::overview(pool, presence, signed_in).await {
					// Friends' changes are announced even when they show nothing new here.
					Ok(overview) if last_sent.as_ref() == Some(&overview) => {}
					Ok(overview) if overview.devices.iter().any(|device| device.id == signed_in.device_id) => {
						last_sent = Some(overview.clone());
						send(&mut session, &ServerMessage::Overview(overview)).await?;
					}
					Ok(_) => {
						send(&mut session, &ServerMessage::SignedOut).await?;
						return Some(CloseCode::Normal.into());
					}
					Err(e) => {
						error!("the account could not be read: {e}");
						return Some(CloseCode::Error.into());
					}
				}
			}
			_ = new_pass.tick() => {
				let pass = match host_token {
					None => visits::relay_pass(pool, relay, signed_in.device_id).await.ok()?,
					Some(_) => visits::relay_pass_for(relay, &hosts::key(pool, signed_in.device_id).await.ok()??),
				};
				send(&mut session, &ServerMessage::Relay(pass)).await?;
			}
			message = messages.next() => {
				last_heard = Instant::now();
				match message?.ok()? {
					AggregatedMessage::Ping(content) => session.pong(&content).await.ok()?,
					AggregatedMessage::Close(reason) => return reason,
					AggregatedMessage::Text(text) => match serde_json::from_str(&text) {
						Ok(ClientMessage::Hosting(hosting)) if is_sensible(&hosting) => {
							guests.report(&hosting);
							online.set_hosting(Some(hosting));
							// Someone may have lost access while this computer or the server was away.
							guests.check(&mut session, pool, signed_in).await?;
						}
						Ok(ClientMessage::NotHosting) => {
							guests = Guests::default();
							online.set_hosting(None);
						}
						_ => debug!("ignoring a message from a computer"),
					},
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

async fn send(session: &mut actix_ws::Session, message: &ServerMessage) -> Option<()> {
	let text = serde_json::to_string(message).expect("messages are plain data");
	session.text(text).await.ok()
}

/// Who is in a session with this computer.
#[derive(Default)]
struct Guests {
	/// With what the computer was last told that they may use.
	devices: HashMap<Uuid, Option<Control>>,
	knows_limits: bool,
}

impl Guests {
	fn report(&mut self, hosting: &Hosting) {
		self.knows_limits = hosting.knows_limits;
		self.devices.retain(|device, _| hosting.visitors.contains(device));
		for device in &hosting.visitors {
			self.devices.entry(*device).or_default();
		}
	}

	/// Ends the sessions of those who may no longer use this computer, and says what the others may use.
	async fn check(&mut self, session: &mut actix_ws::Session, pool: &MySqlPool, signed_in: &SignedIn) -> Option<()> {
		for (device, told) in &mut self.devices {
			let device = *device;
			match visits::visitor(pool, device, signed_in.device_id).await {
				Ok(Some(visitor)) if self.knows_limits => {
					if told.replace(visitor.control) != Some(visitor.control) {
						let control = visitor.control;
						send(session, &ServerMessage::Limit { device, control }).await?;
					}
				}
				Ok(Some(visitor)) if visitor.control == Control::ALL => {}
				Ok(_) => send(session, &ServerMessage::Dismiss { device }).await?,
				// Connecting again repeats the check.
				Err(e) => {
					error!("a visitor could not be checked: {e}");
					return None;
				}
			}
		}
		Some(())
	}
}

/// These are passed on to other computers.
fn is_sensible(hosting: &Hosting) -> bool {
	hosting.visitors.len() <= MAX_VISITORS
		&& hosting.addresses.len() <= MAX_ADDRESSES
		&& hosting
			.addresses
			.iter()
			.all(|address| address.parse::<SocketAddr>().is_ok())
}

pub fn configure(cfg: &mut web::ServiceConfig) {
	cfg.service(connect).service(connect_host);
}
