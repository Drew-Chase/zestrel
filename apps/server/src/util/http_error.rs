use actix_web::http::StatusCode;
use actix_web::{HttpResponse, ResponseError};
use serde_json::json;

#[derive(thiserror::Error, Debug)]
pub enum Error {
	#[error("{0}")]
	Unavailable(String),
}

impl ResponseError for Error {
	fn status_code(&self) -> StatusCode {
		match self {
			Self::Unavailable(_) => StatusCode::SERVICE_UNAVAILABLE,
		}
	}

	fn error_response(&self) -> HttpResponse {
		HttpResponse::build(self.status_code()).json(json!({ "error": self.to_string() }))
	}
}

pub type Result<T> = std::result::Result<T, Error>;
