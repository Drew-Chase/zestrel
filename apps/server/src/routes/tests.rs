// Whole-API tests: real requests against a real MySQL database. `#[sqlx::test]`
// gives each its own database; DATABASE_URL says where the server is.

use actix_web::http::StatusCode;
use actix_web::{App, test};
use serde_json::Value;
use sqlx::MySqlPool;

use crate::Services;
use crate::util::mail::Mailer;
use crate::util::releases::Releases;

async fn get(pool: MySqlPool, path: &str) -> (StatusCode, Value) {
	let services = Services::new(pool, Mailer::Log, super::account_tests::relay(), Releases::official());
	let app = test::init_service(App::new().configure(|cfg| services.register(cfg))).await;
	let response = test::call_service(&app, test::TestRequest::get().uri(path).to_request()).await;
	let status = response.status();
	(
		status,
		serde_json::from_slice(&test::read_body(response).await).expect("every answer is JSON"),
	)
}

#[sqlx::test]
async fn health_is_ok_with_a_database(pool: MySqlPool) {
	let (status, body) = get(pool, "/health").await;
	assert_eq!(status, StatusCode::OK);
	assert_eq!(body["status"], "ok");
	assert_eq!(body["version"], crate::VERSION);
}

#[sqlx::test]
async fn health_fails_without_a_database(pool: MySqlPool) {
	pool.close().await;
	let (status, body) = get(pool, "/health").await;
	assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
	assert_eq!(body["error"], "The database is not answering");
}

#[sqlx::test]
async fn unknown_paths_answer_in_json(pool: MySqlPool) {
	for path in ["/", "/index.html", "/nothing"] {
		let (status, body) = get(pool.clone(), path).await;
		assert_eq!(status, StatusCode::NOT_FOUND, "{path}");
		assert!(body["error"].is_string(), "{path}");
	}
}
