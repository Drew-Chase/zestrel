// Settings read once at startup. Release builds refuse to start when one that
// matters is missing.

use color_eyre::Result;
use color_eyre::eyre::{bail, eyre};

use lettre::message::Mailbox;
use zestrel_hosting::RelayPasses;

use crate::DEBUG;

const DEFAULT_PORT: u16 = 8090;
const DEFAULT_SMTP_PORT: u16 = 587;
/// The `.docker/mysql.compose.yaml` database.
const DEV_DATABASE_URL: &str = "mysql://root:root@127.0.0.1:13106/zestrel";

pub struct Settings {
	pub database_url: String,
	/// Loopback in release: only the reverse proxy should reach the API.
	pub bind_address: String,
	pub port: u16,
	pub mail: Option<MailSettings>,
	pub relay: RelaySettings,
}

/// The relay reads the same two settings.
#[derive(Clone)]
pub struct RelaySettings {
	pub url: String,
	pub passes: RelayPasses,
}

pub struct MailSettings {
	pub host: String,
	pub port: u16,
	pub username: String,
	pub password: String,
	pub from: Mailbox,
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
		let port = |name: &str, default: u16| match var(name) {
			None => Ok(default),
			Some(raw) => raw
				.parse()
				.ok()
				.filter(|port| *port != 0)
				.ok_or_else(|| eyre!("{name} must be a number from 1 to 65535, not '{raw}'")),
		};
		let mail = match var("SMTP_HOST") {
			None => None,
			Some(host) => {
				let needed = |name: &str| var(name).ok_or_else(|| eyre!("SMTP_HOST is set, so {name} is needed too"));
				let from = needed("MAIL_FROM")?;
				Some(MailSettings {
					host,
					port: port("SMTP_PORT", DEFAULT_SMTP_PORT)?,
					username: needed("SMTP_USERNAME")?,
					password: needed("SMTP_PASSWORD")?,
					from: from
						.parse()
						.map_err(|e| eyre!("MAIL_FROM is not valid, '{from}': {e}"))?,
				})
			}
		};
		let relay = RelaySettings {
			url: match var("RELAY_URL") {
				Some(url) => url,
				None if debug => "http://localhost:8091".to_string(),
				None => "https://relay.zestrel.app".to_string(),
			},
			passes: RelayPasses::new(var("RELAY_ACCESS_TOKEN"), debug).map_err(|e| eyre!("{e}"))?,
		};
		let bind_address = var("BIND_ADDRESS").unwrap_or_else(|| "127.0.0.1".to_string());
		Ok(Self {
			database_url,
			bind_address,
			port: port("API_PORT", DEFAULT_PORT)?,
			mail,
			relay,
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
		let with = |token: &'static str| {
			Settings::load(
				|name| match name {
					"DATABASE_URL" => Some("mysql://localhost/zestrel".into()),
					"RELAY_ACCESS_TOKEN" => Some(token.into()),
					_ => None,
				},
				false,
			)
		};
		assert!(with("short").is_err());
		assert!(with("0123456789abcdef0123456789abcdef").is_ok());
	}

	#[test]
	fn listens_on_loopback_unless_told_otherwise() {
		let settings = Settings::load(|_| None, true).unwrap();
		assert_eq!(settings.bind_address, "127.0.0.1");
		assert_eq!(settings.port, 8090);
	}

	#[test]
	fn mail_needs_all_its_settings() {
		let load = |count: usize| {
			let set = [
				("SMTP_HOST", "mail.example.com"),
				("SMTP_USERNAME", "zestrel"),
				("SMTP_PASSWORD", "secret"),
				("MAIL_FROM", "Zestrel <hello@example.com>"),
			];
			let var = move |name: &str| {
				set[..count]
					.iter()
					.find(|(n, _)| *n == name)
					.map(|(_, v)| v.to_string())
			};
			Settings::load(var, true).map(|settings| settings.mail)
		};
		assert!(load(0).unwrap().is_none());
		assert!((1..4).all(|count| load(count).is_err()));
		assert_eq!(load(4).unwrap().unwrap().port, 587);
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
