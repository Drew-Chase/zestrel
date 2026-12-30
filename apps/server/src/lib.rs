use std::time::Duration;

use actix_web::{App, HttpResponse, HttpServer, middleware, web};
use color_eyre::Result;
use serde_json::json;
use sqlx::MySqlPool;
use tracing::*;

use util::config::RelaySettings;
use util::device_key::Challenges;
use util::hosts::Tickets;
use util::http_error::Error;
use util::mail::Mailer;
use util::presence::Presence;
use util::releases::Releases;

mod routes;
mod util;

pub static DEBUG: bool = cfg!(debug_assertions);
pub const VERSION: &str = concat!(env!("CARGO_PKG_VERSION"), "+", env!("BUILD"));

/// Everything the routes share.
#[derive(Clone)]
struct Services {
	pool: MySqlPool,
	mailer: Mailer,
	challenges: Challenges,
	presence: Presence,
	tickets: Tickets,
	relay: RelaySettings,
	releases: Releases,
}

impl Services {
	fn new(pool: MySqlPool, mailer: Mailer, relay: RelaySettings, releases: Releases) -> Self {
		Self {
			pool,
			mailer,
			challenges: Challenges::new(),
			presence: Presence::default(),
			tickets: Tickets::default(),
			relay,
			releases,
		}
	}

	/// Mounts the API at the root, since it has a domain of its own.
	fn register(&self, cfg: &mut web::ServiceConfig) {
		cfg.app_data(web::Data::new(self.pool.clone()))
			.app_data(web::Data::new(self.mailer.clone()))
			.app_data(web::Data::new(self.challenges.clone()))
			.app_data(web::Data::new(self.presence.clone()))
			.app_data(web::Data::new(self.tickets.clone()))
			.app_data(web::Data::new(self.relay.clone()))
			.app_data(web::Data::new(self.releases.clone()))
			.app_data(
				web::PathConfig::default()
					.error_handler(|_, _| Error::NotFound("There is nothing here".to_string()).into()),
			)
			.app_data(web::JsonConfig::default().limit(4096).error_handler(|err, _req| {
				let error = json!({ "error": format!("{err}") });
				actix_web::error::InternalError::from_response(err, HttpResponse::BadRequest().json(error)).into()
			}))
			.service(
				web::scope("")
					.wrap(middleware::DefaultHeaders::new().add(("Cache-Control", "no-store")))
					.configure(routes::configure),
			)
			.default_service(web::to(|| async {
				HttpResponse::NotFound().json(json!({ "error": "There is nothing here" }))
			}));
	}
}

pub async fn run() -> Result<()> {
	let upload = zestrel_hosting::Upload::of_this_program();
	util::logging::setup_logging()?;
	color_eyre::install()?;

	let settings = util::config::Settings::from_env()?;
	// Fail fast if the database is unreachable.
	let pool = util::db::init_pool(&settings.database_url).await?;

	info!(
		version = VERSION,
		"starting on http://{}:{}/", settings.bind_address, settings.port
	);
	actix_web::rt::spawn(clean_up_hourly(pool.clone()));
	let mailer = Mailer::new(settings.mail, DEBUG)?;
	let services = Services::new(pool, mailer, settings.relay, Releases::official());
	let server = HttpServer::new(move || {
		App::new()
			.wrap(middleware::Logger::default())
			.configure(|cfg| services.register(cfg))
	})
	.workers(4)
	// Connected computers never hang up by themselves, and a new version waits for this.
	.shutdown_timeout(3)
	.bind((settings.bind_address, settings.port))?
	.run();
	if let Some(upload) = upload {
		let server = server.handle();
		actix_web::rt::spawn(async move {
			upload.replaced().await;
			server.stop(true).await;
		});
	}
	server.await?;

	debug!("Server stopped");
	Ok(())
}

async fn clean_up_hourly(pool: MySqlPool) {
	let mut every_hour = actix_web::rt::time::interval(Duration::from_secs(3600));
	loop {
		every_hour.tick().await;
		for query in [
			"DELETE FROM email_codes WHERE expires_at < NOW(3)",
			"DELETE FROM authorized_ips WHERE last_login_at < NOW(3) - INTERVAL 90 DAY",
			"DELETE FROM attempts WHERE created_at < NOW(3) - INTERVAL 1 DAY",
		] {
			if let Err(e) = sqlx::query(query).execute(&pool).await {
				warn!("clean-up failed: {e}");
			}
		}
	}
}
