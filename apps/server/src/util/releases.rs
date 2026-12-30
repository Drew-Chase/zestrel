// The versions of the app. They live on GitHub, but visitors of the website get
// their notes and files from here, so nobody is sent there.

use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use color_eyre::Result;
use color_eyre::eyre::ensure;
use serde::{Deserialize, Serialize};
use tokio::sync::{Mutex, Semaphore};
use tracing::warn;

use crate::util::http_error::Error;

const GITHUB: &str = "https://api.github.com/repos/Drew-Chase/zestrel/releases";
/// GitHub answers strangers 60 times per hour.
const FRESH: Duration = Duration::from_secs(600);
const RETRY: Duration = Duration::from_secs(60);
const PER_PAGE: usize = 100;
/// Downloads at the same time. They share the server's bandwidth with relayed sessions.
const DOWNLOADS: usize = 64;

#[derive(Clone, Debug, Serialize)]
pub struct Release {
	pub version: String,
	pub published: DateTime<Utc>,
	/// Nobody is updated to these.
	pub is_preview: bool,
	/// Markdown, empty when nobody wrote any.
	pub notes: String,
	pub files: Vec<File>,
}

#[derive(Clone, Debug, Serialize)]
pub struct File {
	pub name: String,
	pub size: u64,
	#[serde(skip)]
	pub address: String,
}

#[derive(Clone)]
pub struct Releases {
	source: Arc<str>,
	pub web: reqwest::Client,
	pub downloads: Arc<Semaphore>,
	known: Arc<Mutex<Known>>,
}

#[derive(Default)]
struct Known {
	releases: Option<Arc<Vec<Release>>>,
	ask_again: Option<Instant>,
}

/// A release as GitHub describes it.
#[derive(Deserialize)]
struct Described {
	tag_name: String,
	body: Option<String>,
	published_at: Option<DateTime<Utc>>,
	#[serde(default)]
	prerelease: bool,
	#[serde(default)]
	draft: bool,
	assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
	name: String,
	size: u64,
	browser_download_url: String,
}

impl Releases {
	pub fn official() -> Self {
		Self::new(GITHUB)
	}

	#[expect(
		deprecated,
		reason = "aws-lc-rs is written in C, and would need its own setup in the static build"
	)]
	pub fn new(source: &str) -> Self {
		// Fails when there already is one, which is just as good.
		let _ = rustls::crypto::ring::default_provider().install_default();
		let web = reqwest::Client::builder()
			.connect_timeout(Duration::from_secs(5))
			// For each part of an answer, because whole downloads may take long.
			.read_timeout(Duration::from_secs(20))
			.user_agent("zestrel.app")
			.build()
			.expect("these settings are valid");
		Self {
			source: source.into(),
			web,
			downloads: Arc::new(Semaphore::new(DOWNLOADS)),
			known: Arc::default(),
		}
	}

	/// Every release, newest first. Old news is better than none while GitHub doesn't answer.
	pub async fn all(&self) -> Result<Arc<Vec<Release>>, Error> {
		// Held while asking, so many visitors at once cause one question.
		let mut known = self.known.lock().await;
		if known.ask_again.is_none_or(|time| time <= Instant::now()) {
			let wait = match self.ask().await {
				Ok(releases) => {
					known.releases = Some(Arc::new(releases));
					FRESH
				}
				Err(e) => {
					warn!("the releases could not be looked up: {e:#}");
					RETRY
				}
			};
			known.ask_again = Some(Instant::now() + wait);
		}
		known
			.releases
			.clone()
			.ok_or_else(|| Error::Unavailable("The versions can't be looked up right now".to_string()))
	}

	async fn ask(&self) -> Result<Vec<Release>> {
		let mut releases = Vec::new();
		for page in 1.. {
			let address = format!("{}?per_page={PER_PAGE}&page={page}", self.source);
			let answer = self.web.get(address).header("Accept", "application/vnd.github+json");
			let answer = answer.timeout(Duration::from_secs(15)).send().await?;
			ensure!(answer.status().is_success(), "GitHub answered {}", answer.status());
			let described: Vec<Described> = answer.json().await?;
			let is_last = described.len() < PER_PAGE;
			releases.extend(described.into_iter().filter_map(Release::from_github));
			if is_last {
				break;
			}
		}
		releases.sort_by_key(|release| std::cmp::Reverse(release.published));
		Ok(releases)
	}
}

impl Release {
	fn from_github(described: Described) -> Option<Self> {
		let version = described.tag_name.strip_prefix('v')?.to_owned();
		let files = described.assets.into_iter().map(|asset| File {
			name: asset.name,
			size: asset.size,
			address: asset.browser_download_url,
		});
		(!described.draft).then_some(())?;
		Some(Self {
			published: described.published_at?,
			is_preview: described.prerelease,
			notes: described.body.unwrap_or_default().trim().to_owned(),
			files: files.collect(),
			version,
		})
	}

	/// Finds a file by its name, or by the part after the version, so that links to the newest one never change.
	pub fn file(&self, name: &str) -> Option<&File> {
		let full = format!("zestrel-v{}-{name}", self.version);
		self.files.iter().find(|file| file.name == name || file.name == full)
	}
}

/// The newest release for everyone.
pub fn latest(releases: &[Release]) -> Option<&Release> {
	releases.iter().find(|release| !release.is_preview)
}
