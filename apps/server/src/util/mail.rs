use color_eyre::Result;
use color_eyre::eyre::WrapErr;
use lettre::message::header::ContentType;
use lettre::message::{Attachment, Mailbox, MultiPart, SinglePart};
use lettre::transport::smtp::authentication::Credentials;
use lettre::{Address, AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor};
use tracing::*;

use zestrel_protocol::normalize_email;

use crate::util::config::MailSettings;
use crate::util::http_error::Error;

/// Drawn by `just artwork`. Sent along, because mail programs block pictures from the web.
const BANNER: &[u8] = include_bytes!("../../assets/mail.jpg");

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mail {
	pub to: String,
	pub subject: &'static str,
	pub text: String,
	pub html: String,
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
				server
					.send(message(from, mail)?)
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

fn message(from: &Mailbox, mail: Mail) -> Result<Message> {
	let banner = Attachment::new_inline("banner".to_string()).body(BANNER.to_vec(), ContentType::parse("image/jpeg")?);
	let html = MultiPart::related()
		.singlepart(SinglePart::html(mail.html))
		.singlepart(banner);
	Ok(Message::builder()
		.from(from.clone())
		.to(Mailbox::new(None, mail.to.parse()?))
		.subject(mail.subject)
		.multipart(
			MultiPart::alternative()
				.singlepart(SinglePart::plain(mail.text))
				.multipart(html),
		)?)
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

/// What stands out between the body and the note.
enum Action<'a> {
	None,
	Code(&'a str),
	Link { label: &'a str, url: &'a str },
}

/// What one message says. The text and the HTML version are both made from it, so they can't disagree.
struct Letter<'a> {
	to: &'a str,
	subject: &'static str,
	heading: &'a str,
	body: &'a str,
	action: Action<'a>,
	note: &'a str,
}

impl Letter<'_> {
	fn mail(self) -> Mail {
		let Self {
			to,
			subject,
			heading,
			body,
			action,
			note,
		} = self;
		let (text, preview, action) = match action {
			Action::None => (format!("{body}\n\n{note}\n"), body.to_string(), String::new()),
			Action::Code(code) => (
				format!("Your code is {code}\n\n{body}\n\n{note}\n"),
				format!("Your code is {code}"),
				format!(
					"<table role=\"presentation\" width=\"100%\" cellpadding=\"0\" cellspacing=\"0\" border=\"0\" style=\"margin-top:28px;\"><tr><td class=\"code\" align=\"center\" bgcolor=\"#ff6a3d\" style=\"padding:20px 8px 20px 18px;background:#ff6a3d;border-radius:20px;font-size:42px;line-height:1.2;font-weight:800;letter-spacing:10px;color:#0e0b24;\">{}</td></tr></table>\n",
					escape(code)
				),
			),
			Action::Link { label, url } => (
				format!("{body}\n\n{label}: {url}\n\n{note}\n"),
				body.to_string(),
				format!(
					"<table role=\"presentation\" cellpadding=\"0\" cellspacing=\"0\" border=\"0\" style=\"margin-top:28px;\"><tr><td bgcolor=\"#ff6a3d\" style=\"background:#ff6a3d;border-radius:999px;\"><a href=\"{}\" style=\"display:inline-block;padding:14px 28px;font-size:16px;font-weight:600;color:#0e0b24;text-decoration:none;\">{}</a></td></tr></table>\n",
					escape(url),
					escape(label)
				),
			),
		};
		let html = format!(
			include_str!("mail.html"),
			subject = escape(subject),
			preview = escape(&preview),
			heading = escape(heading),
			body = escape(body),
			action = action,
			note = escape(note),
		);
		Mail {
			to: to.to_string(),
			subject,
			text,
			html,
		}
	}
}

/// Computer names and addresses come from other people, so nothing in them may become HTML.
fn escape(text: &str) -> String {
	let mut safe = String::with_capacity(text.len());
	for character in text.chars() {
		match character {
			'&' => safe.push_str("&amp;"),
			'<' => safe.push_str("&lt;"),
			'>' => safe.push_str("&gt;"),
			'"' => safe.push_str("&quot;"),
			'\'' => safe.push_str("&#39;"),
			other => safe.push(other),
		}
	}
	safe
}

pub fn register_code(to: &str, code: &str) -> Mail {
	Letter {
		to,
		subject: "Your Zestrel code",
		heading: "Welcome to Zestrel",
		body: "Enter this code in Zestrel within 15 minutes to create your account.",
		action: Action::Code(code),
		note: "If you didn't ask for it, ignore this message. Never give the code to anyone.",
	}
	.mail()
}

pub fn already_registered(to: &str) -> Mail {
	Letter {
		to,
		subject: "You already have a Zestrel account",
		heading: "You're already in",
		body: "Someone tried to create a Zestrel account with this address, but you already have one. If that was you, sign in instead, or choose \"Forgot your password?\".",
		action: Action::None,
		note: "If it wasn't you, ignore this message. Nothing has changed.",
	}
	.mail()
}

pub fn reset_code(to: &str, code: &str) -> Mail {
	Letter {
		to,
		subject: "Reset your Zestrel password",
		heading: "Choose a new password",
		body: "Enter this code in Zestrel within 15 minutes to choose a new password. That signs out all your computers.",
		action: Action::Code(code),
		note: "If you didn't ask for it, ignore this message. Never give the code to anyone.",
	}
	.mail()
}

pub fn login_code(to: &str, code: &str, address: &str) -> Mail {
	Letter {
		to,
		subject: "Your Zestrel sign-in code",
		heading: "Is this you?",
		body: &format!(
			"Someone is signing in from {address} with your password. Enter this code within 15 minutes to allow it."
		),
		action: Action::Code(code),
		note: "If it isn't you, someone knows your password. Choose a new one in Zestrel, and never give the code to anyone.",
	}
	.mail()
}

pub fn authenticator_on(to: &str) -> Mail {
	Letter {
		to,
		subject: "You turned on your authenticator app",
		heading: "Authenticator app on",
		body: "New places now need a code from your authenticator app instead of one by email. Keep your recovery codes somewhere safe, because they're the only way in without your phone.",
		action: Action::None,
		note: "If that wasn't you, someone is using your account on one of your computers. Reset your password right away.",
	}
	.mail()
}

pub fn authenticator_off(to: &str) -> Mail {
	Letter {
		to,
		subject: "You turned off your authenticator app",
		heading: "Authenticator app off",
		body: "New places now need a code by email again.",
		action: Action::None,
		note: "If that wasn't you, reset your password right away.",
	}
	.mail()
}

pub fn password_changed(to: &str) -> Mail {
	Letter {
		to,
		subject: "Your Zestrel password was changed",
		heading: "Password changed",
		body: "Your password was changed and all your computers were signed out.",
		action: Action::None,
		note: "If that wasn't you, someone can read your email. Secure your mailbox first, then reset your Zestrel password.",
	}
	.mail()
}

pub fn new_device(to: &str, name: &str) -> Mail {
	Letter {
		to,
		subject: "New computer on your Zestrel account",
		heading: "New computer",
		body: &format!("\"{name}\" just signed in to your account."),
		action: Action::None,
		note: "If that wasn't you, remove it in Zestrel and reset your password right away.",
	}
	.mail()
}

/// Goes to people without an account too, so it says what Zestrel is.
pub fn invitation(to: &str, from: &str) -> Mail {
	Letter {
		to,
		subject: "Someone wants to share computers with you",
		heading: "You're invited",
		body: &format!(
			"{from} wants to be your friend on Zestrel, an app for using your computers, and those friends share with you, from anywhere. To answer, sign in to the app with this address."
		),
		action: Action::Link {
			label: "Get Zestrel",
			url: "https://zestrel.app",
		},
		note: "Friends can't see or use your computers unless you share one. If you don't know the sender, ignore this message.",
	}
	.mail()
}

#[cfg(test)]
mod tests {
	use super::*;

	fn every_mail() -> [(&'static str, Mail); 9] {
		let to = "ada@example.com";
		[
			("register", register_code(to, "123456")),
			("registered", already_registered(to)),
			("reset", reset_code(to, "123456")),
			("login", login_code(to, "123456", "203.0.113.9")),
			("app-on", authenticator_on(to)),
			("app-off", authenticator_off(to)),
			("changed", password_changed(to)),
			("device", new_device(to, "Ada's <b>Laptop</b>")),
			("invitation", invitation(to, "grace@example.com")),
		]
	}

	#[test]
	fn names_cannot_become_html() {
		let mail = new_device("ada@example.com", "<img src=x> & \"PC\"");
		assert!(mail.text.contains("<img src=x> & \"PC\""));
		assert!(!mail.html.contains("<img src=x>"));
		assert!(mail.html.contains("&lt;img src=x&gt; &amp; &quot;PC&quot;"));
	}

	#[test]
	fn sends_text_html_and_the_banner() {
		let from: Mailbox = "Zestrel <noreply@example.com>".parse().unwrap();
		for (_, mail) in every_mail() {
			let sent = String::from_utf8(message(&from, mail).unwrap().formatted()).unwrap();
			let at = |part: &str| sent.find(part).unwrap_or_else(|| panic!("no {part}"));
			// Mail programs show the last version they understand.
			assert!(at("multipart/alternative") < at("text/plain"));
			assert!(at("text/plain") < at("multipart/related"));
			assert!(at("multipart/related") < at("text/html"));
			assert!(at("text/html") < at("image/jpeg"));
			assert!(sent.contains("Content-ID: <banner>"));
		}
	}

	/// Writes every message to target/mail, to look at them in a browser: just mail-preview
	#[test]
	#[ignore = "only writes files to look at"]
	fn preview() {
		let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/../../target/mail");
		std::fs::create_dir_all(folder).unwrap();
		std::fs::write(format!("{folder}/banner.jpg"), BANNER).unwrap();
		for (name, mail) in every_mail() {
			let html = mail.html.replace("cid:banner", "banner.jpg");
			std::fs::write(format!("{folder}/{name}.html"), html).unwrap();
		}
	}
}
