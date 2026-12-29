#[cfg(test)]
mod account_tests;
pub(crate) mod auth;
pub(crate) mod devices;
pub(crate) mod friends;
#[cfg(test)]
mod friends_tests;
pub(crate) mod health;
#[cfg(test)]
mod tests;
pub(crate) mod ws;

/// Mounts every API domain under `/api`.
pub fn configure(cfg: &mut actix_web::web::ServiceConfig) {
	auth::configure(cfg);
	devices::configure(cfg);
	friends::configure(cfg);
	health::configure(cfg);
	ws::configure(cfg);
}
