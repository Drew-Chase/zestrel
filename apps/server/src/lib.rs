use actix_web::{App, HttpResponse, HttpServer, middleware, web};
use color_eyre::Result;
use serde_json::json;
use sqlx::MySqlPool;
use tracing::*;

mod routes;
mod util;

pub static DEBUG: bool = cfg!(debug_assertions);
pub const VERSION: &str = concat!(env!("CARGO_PKG_VERSION"), "+", env!("BUILD"));

/// Everything the routes share.
#[derive(Clone)]
struct Services {
	pool: MySqlPool,
}

impl Services {
	/// Mounts the API under `/api`.
	fn register(&self, cfg: &mut web::ServiceConfig) {
		cfg.app_data(web::Data::new(self.pool.clone()))
			.app_data(web::JsonConfig::default().limit(4096).error_handler(|err, _req| {
				let error = json!({ "error": format!("{err}") });
				actix_web::error::InternalError::from_response(err, HttpResponse::BadRequest().json(error)).into()
			}))
			.service(
				web::scope("api")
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
		"starting on http://{}:{}/api/", settings.bind_address, settings.port
	);
	let services = Services { pool };
	let server = HttpServer::new(move || {
		App::new()
			.wrap(middleware::Logger::default())
			.configure(|cfg| services.register(cfg))
	})
	.workers(4)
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
