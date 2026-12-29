use actix_web::{HttpResponse, Responder, get, web};
use sqlx::MySqlPool;
use tracing::error;
use zestrel_protocol::Health;

use crate::util::http_error::{Error, Result};

/// GET /api/health: "ok" only when the database answers too.
#[get("/health")]
async fn health(pool: web::Data<MySqlPool>) -> Result<impl Responder> {
	sqlx::query("SELECT 1").execute(pool.get_ref()).await.map_err(|e| {
		error!("health check failed: {e}");
		Error::Unavailable("The database is not answering".to_string())
	})?;
	Ok(HttpResponse::Ok().json(Health {
		status: "ok".into(),
		version: crate::VERSION.into(),
	}))
}

pub fn configure(cfg: &mut web::ServiceConfig) {
	cfg.service(health);
}
