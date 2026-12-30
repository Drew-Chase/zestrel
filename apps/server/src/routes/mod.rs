#[cfg(test)]
mod account_tests;
pub(crate) mod auth;
pub(crate) mod devices;
pub(crate) mod friends;
#[cfg(test)]
mod friends_tests;
pub(crate) mod health;
pub(crate) mod hosts;
#[cfg(test)]
mod hosts_tests;
pub(crate) mod releases;
#[cfg(test)]
mod releases_tests;
pub(crate) mod security;
#[cfg(test)]
mod security_tests;
pub(crate) mod sessions;
#[cfg(test)]
mod sessions_tests;
#[cfg(test)]
mod tests;
pub(crate) mod ws;

/// Mounts every API domain.
pub fn configure(cfg: &mut actix_web::web::ServiceConfig) {
	auth::configure(cfg);
	devices::configure(cfg);
	friends::configure(cfg);
	health::configure(cfg);
	hosts::configure(cfg);
	releases::configure(cfg);
	security::configure(cfg);
	sessions::configure(cfg);
	ws::configure(cfg);
}
