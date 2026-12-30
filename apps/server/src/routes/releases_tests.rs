use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use actix_web::http::StatusCode;
use actix_web::{App, HttpRequest, HttpResponse, HttpServer, test, web};
use serde_json::{Value, json};
use sqlx::MySqlPool;

use crate::Services;
use crate::util::mail::Mailer;
use crate::util::releases::Releases;

const SETUP: &str = "zestrel-v1.0.0-windows-x86_64-setup.exe";

/// Answers like GitHub, and counts how often it was asked for the list.
fn github(asked: Arc<AtomicUsize>, state: StatusCode) -> String {
	let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
	let address = format!("http://{}", listener.local_addr().unwrap());
	let own = address.clone();
	let server = HttpServer::new(move || {
		let (asked, own) = (asked.clone(), own.clone());
		let list = move || {
			asked.fetch_add(1, Ordering::SeqCst);
			let release = |version: &str, day: u32, preview: bool, draft: bool, body: Value| {
				let name = format!("zestrel-v{version}-windows-x86_64-setup.exe");
				json!({
					"tag_name": format!("v{version}"), "body": body, "prerelease": preview, "draft": draft,
					"published_at": format!("2026-12-{day}T10:00:00Z"),
					"assets": [{ "name": name, "size": 7, "browser_download_url": format!("{own}/moved") }],
				})
			};
			let answer = HttpResponse::build(state).json([
				release("1.0.0", 10, false, false, json!("### Added\n\n- A thing\n")),
				release("1.1.0-beta.1", 11, true, false, Value::Null),
				release("2.0.0", 12, false, true, json!("secret")),
			]);
			async { answer }
		};
		App::new()
			.route("/list", web::get().to(list))
			.route(
				"/moved",
				web::get().to(|| async { HttpResponse::Found().insert_header(("Location", "/file")).finish() }),
			)
			.route(
				"/file",
				web::get().to(|request: HttpRequest| async move {
					match request.headers().contains_key("Range") {
						true => HttpResponse::PartialContent()
							.insert_header(("Content-Range", "bytes 4-6/7"))
							.body("ram"),
						false => HttpResponse::Ok().body("program"),
					}
				}),
			)
	})
	.workers(1)
	.listen(listener)
	.unwrap()
	.run();
	tokio::spawn(server);
	format!("{address}/list")
}

macro_rules! api {
	($pool:expr, $github:expr) => {{
		let releases = Releases::new(&$github);
		let services = Services::new($pool, Mailer::Log, super::account_tests::relay(), releases);
		test::init_service(App::new().configure(|cfg| services.register(cfg))).await
	}};
}

macro_rules! get {
	($app:expr, $path:expr) => {
		test::call_service(&$app, test::TestRequest::get().uri($path).to_request()).await
	};
}

#[sqlx::test]
async fn versions_come_newest_first_without_drafts(pool: MySqlPool) {
	let asked = Arc::new(AtomicUsize::new(0));
	let app = api!(pool, github(asked.clone(), StatusCode::OK));
	let answer = get!(app, "/releases?skip=1&count=1");
	assert_eq!(answer.headers().get("Access-Control-Allow-Origin").unwrap(), "*");
	assert_eq!(answer.headers().get("Cache-Control").unwrap(), "public, max-age=300");
	let text = String::from_utf8(test::read_body(answer).await.to_vec()).unwrap();
	assert!(!text.contains("secret") && !text.contains("http"), "{text}");
	let body: Value = serde_json::from_str(&text).unwrap();
	assert_eq!(body["versions"][0]["version"], "1.1.0-beta.1");
	assert_eq!(body["versions"][1]["version"], "1.0.0");
	assert_eq!(body["versions"].as_array().unwrap().len(), 2);
	assert_eq!(body["releases"].as_array().unwrap().len(), 1);
	assert_eq!(body["releases"][0]["notes"], "### Added\n\n- A thing");

	let newest: Value = test::read_body_json(get!(app, "/releases/latest")).await;
	assert_eq!(newest["version"], "1.0.0", "previews are not for everyone");
	assert_eq!(asked.load(Ordering::SeqCst), 1, "the answer is kept");
}

#[sqlx::test]
async fn files_are_passed_on(pool: MySqlPool) {
	let app = api!(pool, github(Arc::default(), StatusCode::OK));
	for path in [
		format!("/releases/1.0.0/{SETUP}"),
		"/releases/latest/windows-x86_64-setup.exe".to_string(),
	] {
		let answer = get!(app, &path);
		assert_eq!(answer.status(), StatusCode::OK, "{path}");
		let kind = answer.headers().get("Content-Disposition").unwrap();
		assert_eq!(kind.to_str().unwrap(), format!("attachment; filename=\"{SETUP}\""));
		assert_eq!(&test::read_body(answer).await[..], b"program");
	}
	let rest = test::TestRequest::get()
		.uri("/releases/latest/windows-x86_64-setup.exe")
		.insert_header(("Range", "bytes=4-"));
	let rest = test::call_service(&app, rest.to_request()).await;
	assert_eq!(rest.status(), StatusCode::PARTIAL_CONTENT);
	assert_eq!(rest.headers().get("Content-Range").unwrap(), "bytes 4-6/7");
	assert_eq!(&test::read_body(rest).await[..], b"ram");

	for path in ["/releases/1.0.0/other", "/releases/2.0.0/x", "/releases/9/..%2f..%2fx"] {
		assert_eq!(get!(app, path).status(), StatusCode::NOT_FOUND, "{path}");
	}
}

#[sqlx::test]
async fn a_silent_github_is_not_asked_again_at_once(pool: MySqlPool) {
	let asked = Arc::new(AtomicUsize::new(0));
	let app = api!(pool, github(asked.clone(), StatusCode::FORBIDDEN));
	for _ in 0..3 {
		assert_eq!(get!(app, "/releases").status(), StatusCode::SERVICE_UNAVAILABLE);
	}
	assert_eq!(asked.load(Ordering::SeqCst), 1);
}
