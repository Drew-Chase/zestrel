use actix_web::http::StatusCode;
use actix_web::{HttpResponse, ResponseError};
use tracing::error;
use zestrel_protocol::{CodeNeeded, Failure, SecondStep};

#[derive(thiserror::Error, Debug)]
pub enum Error {
	#[error("an internal error occurred: {0}")]
	Internal(#[from] color_eyre::eyre::Error),
	#[error("{0}")]
	Unauthorized(String),
	/// The password was right, but a code is needed too. Only apps that don't know about codes show the text.
	#[error("This sign-in needs a code. Update Zestrel to enter it.")]
	CodeNeeded(CodeNeeded),
	#[error("{0}")]
	NotFound(String),
	#[error("{0}")]
	BadRequest(String),
	#[error("{0}")]
	TooManyRequests(String),
	#[error("{0}")]
	Unavailable(String),
}

impl From<sqlx::Error> for Error {
	fn from(error: sqlx::Error) -> Self {
		Self::Internal(error.into())
	}
}

impl ResponseError for Error {
	fn status_code(&self) -> StatusCode {
		match self {
			Self::Internal(_) => StatusCode::INTERNAL_SERVER_ERROR,
			Self::Unauthorized(_) => StatusCode::UNAUTHORIZED,
			Self::CodeNeeded(_) => StatusCode::FORBIDDEN,
			Self::NotFound(_) => StatusCode::NOT_FOUND,
			Self::BadRequest(_) => StatusCode::BAD_REQUEST,
			Self::TooManyRequests(_) => StatusCode::TOO_MANY_REQUESTS,
			Self::Unavailable(_) => StatusCode::SERVICE_UNAVAILABLE,
		}
	}

	fn error_response(&self) -> HttpResponse {
		// Database and mail errors can name tables, hosts and addresses. They belong in the log only.
		let error = match self {
			Self::Internal(cause) => {
				error!("request failed: {cause:#}");
				"Something went wrong on our side. Please try again.".to_string()
			}
			Self::CodeNeeded(needed) => {
				return HttpResponse::build(self.status_code()).json(SecondStep {
					error: self.to_string(),
					code_needed: *needed,
				});
			}
			other => other.to_string(),
		};
		HttpResponse::build(self.status_code()).json(Failure { error })
	}
}

pub type Result<T> = std::result::Result<T, Error>;
