use color_eyre::Result;
use color_eyre::eyre::WrapErr;
use lettre::message::Mailbox;
use lettre::transport::smtp::authentication::Credentials;
use lettre::{Address, AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor};
use tracing::*;

use zestrel_protocol::normalize_email;

use crate::util::config::MailSettings;
use crate::util::http_error::Error;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mail {
	pub to: String,
	pub subject: &'static str,
	pub text: String,
}

#[derive(Clone)]
pub enum Mailer {
	Smtp {
		server: Box<AsyncSmtpTransport<Tokio1Executor>>,
		from: Mailbox,
	},
	/// Development: mail is written to the log instead.
	Log,
	/// Release builds without SMTP settings can't create accounts, but keep the rest running.
	Missing,
	#[cfg(test)]
	Outbox(std::sync::Arc<std::sync::Mutex<Vec<Mail>>>),
}

impl Mailer {
	pub fn new(settings: Option<MailSettings>, debug: bool) -> Result<Self> {
		let Some(settings) = settings else {
			if debug {
				return Ok(Self::Log);
			}
			error!("SMTP_HOST is not set, so nobody can create an account or reset a password");
			return Ok(Self::Missing);
		};
		// Port 465 is encrypted from the start. Others have to switch to encryption before anything is sent.
		let server = match settings.port {
			465 => AsyncSmtpTransport::<Tokio1Executor>::relay(&settings.host)?,
			_ => AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(&settings.host)?,
		};
		Ok(Self::Smtp {
			server: Box::new(
				server
					.port(settings.port)
					.credentials(Credentials::new(settings.username, settings.password))
					.build(),
			),
			from: settings.from,
		})
	}

	pub async fn send(&self, mail: Mail) -> Result<()> {
		match self {
			Self::Smtp { server, from } => {
				let message = Message::builder()
					.from(from.clone())
					.to(Mailbox::new(None, mail.to.parse()?))
					.subject(mail.subject)
					.body(mail.text)?;
				server
					.send(message)
					.await
					.wrap_err("the mail server refused a message")?;
			}
			Self::Log => info!("mail to {}: {}\n{}", mail.to, mail.subject, mail.text),
			Self::Missing => color_eyre::eyre::bail!("SMTP is not set up"),
			#[cfg(test)]
			Self::Outbox(sent) => sent.lock().unwrap().push(mail),
		}
		Ok(())
	}

	/// For mail nobody waits for. How long it takes must not show whether there is an account.
	pub fn send_later(&self, mail: Mail) {
		let mailer = self.clone();
		actix_web::rt::spawn(async move {
			if let Err(e) = mailer.send(mail).await {
				error!("mail not sent: {e:#}");
			}
		});
	}
}

/// Checks an address and brings it into the form that is stored.
pub fn address(email: &str) -> Result<String, Error> {
	let email = normalize_email(email);
	if !is_address(&email) {
		return Err(Error::BadRequest(
			"That doesn't look like an email address.".to_string(),
		));
	}
	Ok(email)
}

fn is_address(email: &str) -> bool {
	email.len() <= 254
		&& email
			.parse::<Address>()
			.is_ok_and(|address| address.domain().contains('.'))
}

pub fn register_code(to: &str, code: &str) -> Mail {
	Mail {
		to: to.to_string(),
		subject: "Your Zestrel code",
		text: format!(
			"Your code is {code}\n\nEnter it in Zestrel within 15 minutes to create your account.\nIf you didn't ask for it, ignore this message. Never give the code to anyone.\n"
		),
	}
}

pub fn already_registered(to: &str) -> Mail {
	Mail {
		to: to.to_string(),
		subject: "You already have a Zestrel account",
		text: "Someone tried to create a Zestrel account with this address, but you already have one.\n\nIf that was you, sign in instead, or choose \"Forgot your password?\". Otherwise, ignore this message.\n".to_string(),
	}
}

pub fn reset_code(to: &str, code: &str) -> Mail {
	Mail {
		to: to.to_string(),
		subject: "Reset your Zestrel password",
		text: format!(
			"Your code is {code}\n\nEnter it in Zestrel within 15 minutes to choose a new password. That signs out all your computers.\nIf you didn't ask for it, ignore this message. Never give the code to anyone.\n"
		),
	}
}

pub fn password_changed(to: &str) -> Mail {
	Mail {
		to: to.to_string(),
		subject: "Your Zestrel password was changed",
		text: "Your password was changed and all your computers were signed out.\n\nIf that wasn't you, someone can read your email. Secure your mailbox first, then reset your Zestrel password.\n".to_string(),
	}
}

pub fn new_device(to: &str, name: &str) -> Mail {
	Mail {
		to: to.to_string(),
		subject: "New computer on your Zestrel account",
		text: format!(
			"\"{name}\" just signed in to your account.\n\nIf that wasn't you, remove it in Zestrel and reset your password right away.\n"
		),
	}
}

/// Goes to people without an account too, so it says what Zestrel is.
pub fn invitation(to: &str, from: &str) -> Mail {
	Mail {
		to: to.to_string(),
		subject: "Someone wants to share computers with you",
		text: format!(
			"{from} wants to be your friend on Zestrel, an app for using your computers, and those friends share with you, from anywhere.\n\nTo answer, sign in with this address in the app, or get it at https://zestrel.app.\n\nFriends can't see or use your computers unless you share one. If you don't know the sender, ignore this message.\n"
		),
	}
}
