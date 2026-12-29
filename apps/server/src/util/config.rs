// Settings read once at startup. Release builds refuse to start when one that
// matters is missing.

use color_eyre::Result;
use color_eyre::eyre::{bail, eyre};

use crate::DEBUG;

const DEFAULT_PORT: u16 = 8090;
/// The `.docker/mysql.compose.yaml` database.
const DEV_DATABASE_URL: &str = "mysql://root:root@127.0.0.1:13106/zestrel";

pub struct Settings {
	pub database_url: String,
	/// Loopback in release: only the reverse proxy should reach the API.
	pub bind_address: String,
	pub port: u16,
}

impl Settings {
	pub fn from_env() -> Result<Self> {
		Self::load(|name| std::env::var(name).ok(), DEBUG)
	}

	fn load(var: impl Fn(&str) -> Option<String>, debug: bool) -> Result<Self> {
		let var = |name: &str| var(name).map(|v| v.trim().to_string()).filter(|v| !v.is_empty());

		let database_url = match var("DATABASE_URL") {
			Some(url) => url,
			None if debug => DEV_DATABASE_URL.to_string(),
			None => bail!("Can't start, DATABASE_URL is not set"),
		};
		let port = match var("API_PORT") {
			None => DEFAULT_PORT,
			Some(raw) => raw
				.parse()
				.ok()
				.filter(|port| *port != 0)
				.ok_or_else(|| eyre!("API_PORT must be a number from 1 to 65535, not '{raw}'"))?,
		};
		let bind_address = var("BIND_ADDRESS").unwrap_or_else(|| "127.0.0.1".to_string());
		Ok(Self {
			database_url,
			bind_address,
			port,
		})
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn release_needs_a_database_url() {
		assert!(Settings::load(|_| None, false).is_err());
		assert!(Settings::load(|_| None, true).is_ok());
	}

	#[test]
	fn listens_on_loopback_unless_told_otherwise() {
		let settings = Settings::load(|_| None, true).unwrap();
		assert_eq!(settings.bind_address, "127.0.0.1");
		assert_eq!(settings.port, 8090);
	}

	#[test]
	fn port_is_checked() {
		let port = |value: &'static str| {
			Settings::load(|name| (name == "API_PORT").then(|| value.into()), true).map(|s| s.port)
		};
		assert_eq!(port("41873").unwrap(), 41873);
		for bad in ["0", "65536", "-1", "http"] {
			assert!(port(bad).is_err(), "{bad} was accepted");
		}
	}
}
