use actix_web::http::StatusCode;
use actix_web::http::header::{
	ACCEPT_RANGES, ACCESS_CONTROL_ALLOW_ORIGIN, CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_RANGE, CONTENT_TYPE, RANGE,
	X_CONTENT_TYPE_OPTIONS,
};
use actix_web::{HttpRequest, HttpResponse, Responder, get, web};
use futures_util::TryStreamExt;
use serde::{Deserialize, Serialize};
use tracing::warn;

use crate::util::http_error::{Error, Result};
use crate::util::releases::{Release, Releases, latest};

const LONGEST_PAGE: usize = 50;

#[derive(Deserialize)]
struct Page {
	#[serde(default)]
	skip: usize,
	#[serde(default = "Page::usual")]
	count: usize,
}

impl Page {
	fn usual() -> usize {
		10
	}
}

#[derive(Serialize)]
struct Versions<'a> {
	/// All of them, newest first.
	versions: Vec<Version<'a>>,
	/// Those that were asked for, with everything about them.
	releases: Vec<&'a Release>,
}

#[derive(Serialize)]
struct Version<'a> {
	version: &'a str,
	published: chrono::DateTime<chrono::Utc>,
	is_preview: bool,
}

/// For the website, which has another address.
fn public(content: impl Serialize) -> HttpResponse {
	HttpResponse::Ok()
		.insert_header((ACCESS_CONTROL_ALLOW_ORIGIN, "*"))
		.insert_header((CACHE_CONTROL, "public, max-age=300"))
		.json(content)
}

/// GET /releases: the versions of the app and what changed in them.
#[get("/releases")]
async fn list(page: web::Query<Page>, releases: web::Data<Releases>) -> Result<impl Responder> {
	let releases = releases.all().await?;
	Ok(public(Versions {
		versions: releases
			.iter()
			.map(|release| Version {
				version: &release.version,
				published: release.published,
				is_preview: release.is_preview,
			})
			.collect(),
		releases: releases
			.iter()
			.skip(page.skip)
			.take(page.count.min(LONGEST_PAGE))
			.collect(),
	}))
}

/// GET /releases/latest: the newest version for everyone.
#[get("/releases/latest")]
async fn newest(releases: web::Data<Releases>) -> Result<impl Responder> {
	let releases = releases.all().await?;
	let newest = latest(&releases).ok_or_else(|| Error::NotFound("There is no version yet".to_string()))?;
	Ok(public(newest))
}

/// GET /releases/{version}/{file}: passes a file on. The version may be `latest`.
#[get("/releases/{version}/{file}")]
async fn download(
	request: HttpRequest,
	path: web::Path<(String, String)>,
	releases: web::Data<Releases>,
) -> Result<impl Responder> {
	let (version, name) = path.into_inner();
	let known = releases.all().await?;
	let is_latest = version == "latest";
	let release = match is_latest {
		true => latest(&known),
		false => known.iter().find(|release| release.version == version),
	};
	let file = release
		.and_then(|release| release.file(&name))
		.ok_or_else(|| Error::NotFound("There is no such file".to_string()))?;
	let busy = || Error::Unavailable("Too many downloads at once. Please try again in a minute.".to_string());
	let permit = releases.downloads.clone().try_acquire_owned().map_err(|_| busy())?;

	let mut asked = releases.web.get(&file.address);
	// Browsers continue interrupted downloads this way.
	if let Some(range) = request.headers().get(RANGE).and_then(|range| range.to_str().ok()) {
		asked = asked.header("Range", range);
	}
	let failed = || Error::Unavailable("The file can't be fetched right now. Please try again later.".to_string());
	let found = asked.send().await.map_err(|e| {
		warn!("{} could not be fetched: {e}", file.name);
		failed()
	})?;
	let status = match found.status().as_u16() {
		200 => StatusCode::OK,
		206 => StatusCode::PARTIAL_CONTENT,
		416 => return Ok(HttpResponse::RangeNotSatisfiable().finish()),
		other => {
			warn!("{} could not be fetched: status {other}", file.name);
			return Err(failed());
		}
	};
	let mut answer = HttpResponse::build(status);
	let is_text = [".txt", ".sig", ".sh"].iter().any(|ending| file.name.ends_with(ending));
	if is_text {
		answer.insert_header((CONTENT_TYPE, "text/plain; charset=utf-8"));
	} else {
		answer
			.insert_header((CONTENT_TYPE, "application/octet-stream"))
			.insert_header((CONTENT_DISPOSITION, format!("attachment; filename=\"{}\"", file.name)));
	}
	let kept = if is_latest {
		"public, max-age=300"
	} else {
		"public, max-age=86400"
	};
	answer
		.insert_header((CACHE_CONTROL, kept))
		.insert_header((X_CONTENT_TYPE_OPTIONS, "nosniff"))
		.insert_header((ACCEPT_RANGES, "bytes"));
	if let Some(range) = found
		.headers()
		.get("Content-Range")
		.and_then(|range| range.to_str().ok())
	{
		answer.insert_header((CONTENT_RANGE, range));
	}
	if let Some(length) = found.content_length() {
		answer.no_chunking(length);
	}
	let content = found.bytes_stream().inspect_err(move |e| {
		// Counts as one download until its last part is sent.
		let _permit = &permit;
		warn!("a download broke off: {e}");
	});
	Ok(answer.streaming(content))
}

pub fn configure(cfg: &mut web::ServiceConfig) {
	cfg.service(list).service(newest).service(download);
}
