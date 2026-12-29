// A signed-in computer holds a random token. The database only has its hash, so a copy of the database signs nobody in.

use std::future::Future;
use std::pin::Pin;

use actix_web::{FromRequest, HttpRequest, dev::Payload, web};
use color_eyre::eyre::eyre;
use data_encoding::HEXLOWER;
use sha2::{Digest, Sha256};
use sqlx::MySqlPool;
use uuid::Uuid;

use crate::util::http_error::{Error, Result};

pub struct Token {
	pub text: String,
	pub hash: Vec<u8>,
}

impl Token {
	pub fn new() -> Self {
		let text = HEXLOWER.encode(&rand::random::<[u8; 32]>());
		let hash = hash(&text);
		Self { text, hash }
	}
}

fn hash(token: &str) -> Vec<u8> {
	Sha256::digest(token).to_vec()
}

/// The computer making a request. Routes that take this answer 401 without a working token.
#[derive(sqlx::FromRow)]
pub struct SignedIn {
	pub device_id: Uuid,
	pub user_id: Uuid,
	pub email: String,
}

impl SignedIn {
	async fn find(pool: &MySqlPool, token: &str) -> Result<Self> {
		sqlx::query_as(
			"SELECT d.id AS device_id, d.user_id, u.email FROM devices d JOIN users u ON u.id = d.user_id
			 WHERE d.token_hash = ?",
		)
		.bind(hash(token))
		.fetch_optional(pool)
		.await?
		.ok_or_else(|| Error::Unauthorized("Please sign in again.".to_string()))
	}
}

impl FromRequest for SignedIn {
	type Error = Error;
	type Future = Pin<Box<dyn Future<Output = Result<Self>>>>;

	fn from_request(req: &HttpRequest, _: &mut Payload) -> Self::Future {
		let pool = req.app_data::<web::Data<MySqlPool>>().cloned();
		let token = req
			.headers()
			.get("Authorization")
			.and_then(|value| value.to_str().ok()?.strip_prefix("Bearer "))
			.map(str::to_string);
		Box::pin(async move {
			let pool = pool.ok_or_else(|| Error::Internal(eyre!("no database in the app data")))?;
			let token = token.ok_or_else(|| Error::Unauthorized("Please sign in.".to_string()))?;
			Self::find(&pool, &token).await
		})
	}
}
