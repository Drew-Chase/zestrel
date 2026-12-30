// A signed-in computer holds a random token. The database only has its hash, so a copy of the database signs nobody in.

use std::future::Future;
use std::pin::Pin;

use actix_web::{FromRequest, HttpRequest, dev::Payload, web};
use color_eyre::eyre::eyre;
use data_encoding::HEXLOWER;
use sha2::{Digest, Sha256};
use sqlx::MySqlPool;
use uuid::Uuid;

use crate::util::hosts;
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

pub fn hash(token: &str) -> Vec<u8> {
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

type Extracted<T> = Pin<Box<dyn Future<Output = Result<T>>>>;

fn token_of(req: &HttpRequest) -> Result<(web::Data<MySqlPool>, String)> {
	let pool = req.app_data::<web::Data<MySqlPool>>().cloned();
	let pool = pool.ok_or_else(|| Error::Internal(eyre!("no database in the app data")))?;
	let token = (req.headers().get("Authorization"))
		.and_then(|value| value.to_str().ok()?.strip_prefix("Bearer "))
		.ok_or_else(|| Error::Unauthorized("Please sign in.".to_string()))?;
	Ok((pool, token.to_string()))
}

impl FromRequest for SignedIn {
	type Error = Error;
	type Future = Extracted<Self>;

	fn from_request(req: &HttpRequest, _: &mut Payload) -> Self::Future {
		let found = token_of(req);
		Box::pin(async move {
			let (pool, token) = found?;
			Self::find(&pool, &token).await
		})
	}
}

/// The system host of a computer. Its token works for nothing but the routes that take this.
pub struct SystemHost {
	pub computer: SignedIn,
	pub token: String,
}

impl FromRequest for SystemHost {
	type Error = Error;
	type Future = Extracted<Self>;

	fn from_request(req: &HttpRequest, _: &mut Payload) -> Self::Future {
		let found = token_of(req);
		Box::pin(async move {
			let (pool, token) = found?;
			let computer = hosts::find(&pool, &token).await?;
			let computer = computer.ok_or_else(|| Error::Unauthorized("This host was turned off.".to_string()))?;
			Ok(Self { computer, token })
		})
	}
}
