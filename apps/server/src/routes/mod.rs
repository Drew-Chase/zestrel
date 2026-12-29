pub(crate) mod health;
#[cfg(test)]
mod tests;

/// Mounts every API domain under `/api`.
pub fn configure(cfg: &mut actix_web::web::ServiceConfig) {
	health::configure(cfg);
}
