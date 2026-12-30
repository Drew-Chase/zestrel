use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use data_encoding::HEXLOWER_PERMISSIVE as HEX;
use iroh_base::{PublicKey, Signature};
use semver::Version;
use sha2::{Digest, Sha256};

/// The files of a release and their checksums, as `sha256sum` writes them.
pub const LIST: &str = "SHA256SUMS.txt";
/// The signature of that list.
pub const SIGNATURE: &str = "SHA256SUMS.txt.sig";

/// Leads to the newest release that isn't marked as a preview.
const NEWEST: &str = "https://github.com/Drew-Chase/zestrel/releases/latest/download";
/// `just update-key` writes it. Copies without a key never update.
const KEY: &str = include_str!("../key.pub");

const LONGEST_LIST: u64 = 1 << 20;
const LONGEST_FILE: u64 = 1 << 30;
const ANSWER_WITHIN: Duration = Duration::from_secs(30);
const DOWNLOAD_WITHIN: Duration = Duration::from_secs(30 * 60);

/// Where releases come from, and who has to have signed them.
#[derive(Clone)]
pub struct Source {
    address: String,
    key: PublicKey,
}

/// A signed release.
#[derive(Clone, Debug)]
pub struct Release {
    pub version: Version,
    files: Vec<(String, String)>,
}

/// A file whose checksum was right.
#[derive(Debug)]
pub struct Download {
    pub path: PathBuf,
}

impl Source {
    /// `None` while there is no key.
    pub fn official() -> Option<Self> {
        // Only development builds can be pointed elsewhere.
        let other = |name| std::env::var(name).ok().filter(|_| cfg!(debug_assertions));
        let key = other("ZESTREL_UPDATE_KEY").unwrap_or_else(|| KEY.to_owned());
        let address = match other("ZESTREL_UPDATES") {
            Some(address) => address,
            // Development builds would replace themselves.
            None if cfg!(debug_assertions) => return None,
            None => NEWEST.to_owned(),
        };
        Self::new(&address, &key)
    }

    pub fn new(address: &str, key: &str) -> Option<Self> {
        let key: [u8; 32] = HEX.decode(key.trim().as_bytes()).ok()?.try_into().ok()?;
        Some(Self {
            address: address.trim_end_matches('/').to_owned(),
            key: PublicKey::from_bytes(&key).ok()?,
        })
    }

    /// The newest release, if it is newer than this version. Blocks.
    pub fn newer_than(&self, current: &Version) -> Result<Option<Release>> {
        let web = self.web(ANSWER_WITHIN)?;
        let list = self.read(&web, LIST)?;
        let signature = self.read(&web, SIGNATURE)?;
        // When a release comes out between the two, they don't match. It works the next time.
        let release = Release::check(&list, &signature, &self.key)?;
        Ok(Some(release).filter(|release| release.version > *current))
    }

    /// Fetches one file of a release into a folder that only the right people may write to. Blocks.
    pub fn download(&self, release: &Release, name: &str, folder: &Path) -> Result<Download> {
        let expected = release.checksum(name).context("the release has no such file")?;
        let web = self.web(DOWNLOAD_WITHIN)?;
        let answer = web.get(format!("{}/{name}", self.address)).send()?.error_for_status()?;
        let path = folder.join(name);
        let mut file = File::create(&path).with_context(|| format!("{} can't be written", path.display()))?;
        let mut answer = answer.take(LONGEST_FILE);
        let (mut digest, mut part) = (Sha256::new(), vec![0; 1 << 16]);
        loop {
            let length = answer.read(&mut part)?;
            if length == 0 {
                break;
            }
            digest.update(&part[..length]);
            file.write_all(&part[..length])?;
        }
        file.sync_all()?;
        drop(file);
        if HEX.encode(&digest.finalize()) != expected {
            let _ = std::fs::remove_file(&path);
            anyhow::bail!("the download is damaged");
        }
        Ok(Download { path })
    }

    fn web(&self, limit: Duration) -> Result<reqwest::blocking::Client> {
        // Fails when there already is one, which is just as good.
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        Ok(reqwest::blocking::Client::builder()
            .https_only(!cfg!(debug_assertions))
            .connect_timeout(ANSWER_WITHIN)
            .timeout(limit)
            .user_agent("zestrel")
            .build()?)
    }

    fn read(&self, web: &reqwest::blocking::Client, name: &str) -> Result<Vec<u8>> {
        let answer = web.get(format!("{}/{name}", self.address)).send()?.error_for_status()?;
        let mut content = Vec::new();
        answer.take(LONGEST_LIST).read_to_end(&mut content)?;
        Ok(content)
    }
}

impl Release {
    fn check(list: &[u8], signature: &[u8], key: &PublicKey) -> Result<Self> {
        let signature = HEX
            .decode(signature.trim_ascii())
            .ok()
            .and_then(|bytes| bytes.try_into().ok());
        let signature = Signature::from_bytes(&signature.context("the signature can't be read")?);
        key.verify(list, &signature)
            .ok()
            .context("the release isn't signed by us")?;
        let list = std::str::from_utf8(list)?;
        let files: Vec<(String, String)> = list
            .lines()
            .filter_map(|line| line.split_once("  "))
            .map(|(checksum, name)| (name.to_owned(), checksum.to_ascii_lowercase()))
            .collect();
        // The version is taken from what was signed, so nobody can pass an old release off as a new one.
        let versions: Vec<_> = files.iter().filter_map(|(name, _)| version_in(name)).collect();
        let version = versions.first().context("the release is empty")?.clone();
        ensure!(
            versions.iter().all(|other| *other == version),
            "the release mixes versions"
        );
        Ok(Self { version, files })
    }

    fn checksum(&self, name: &str) -> Option<&str> {
        self.files
            .iter()
            .find(|(file, _)| file == name)
            .map(|(_, checksum)| checksum.as_str())
    }
}

/// From names like `zestrel-v1.2.3-windows-x86_64-setup.exe`.
fn version_in(name: &str) -> Option<Version> {
    let rest = name.strip_prefix("zestrel-v")?;
    let end = rest.find("-windows-").or_else(|| rest.find("-linux-"))?;
    Version::parse(&rest[..end]).ok()
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;

    use iroh_base::SecretKey;

    use super::*;

    const NAME: &str = "zestrel-v1.2.0-linux-x86_64-portable.tar.gz";

    fn signed(list: &str, key: &SecretKey) -> String {
        HEX.encode(&key.sign(list.as_bytes()).to_bytes())
    }

    fn list(content: &str) -> String {
        format!("{}  {NAME}\n", HEX.encode(&Sha256::digest(content)))
    }

    /// Serves these files until the test ends.
    fn serve(files: Vec<(&'static str, String)>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let lines = BufReader::new(stream.try_clone().unwrap()).lines();
                let lines: Vec<_> = lines.map(Result::unwrap).take_while(|line| !line.is_empty()).collect();
                let name = lines[0].split(' ').nth(1).unwrap().trim_start_matches('/');
                let found = files.iter().find(|(file, _)| *file == name);
                let (state, content) = found.map_or(("404 Not Found", ""), |(_, content)| ("200 OK", content));
                let length = content.len();
                write!(
                    stream,
                    "HTTP/1.1 {state}\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n{content}"
                )
                .unwrap();
            }
        });
        address
    }

    fn source(address: &str, key: &SecretKey) -> Source {
        Source::new(address, &HEX.encode(key.public().as_bytes())).unwrap()
    }

    #[test]
    fn newer_releases_are_found_and_fetched() {
        let key = SecretKey::generate();
        let list = list("program");
        let signature = signed(&list, &key);
        let address = serve(vec![(LIST, list), (SIGNATURE, signature), (NAME, "program".into())]);
        let source = source(&address, &key);
        assert!(source.newer_than(&Version::new(1, 2, 0)).unwrap().is_none());
        assert!(source.newer_than(&Version::new(2, 0, 0)).unwrap().is_none());
        let release = source.newer_than(&Version::new(1, 1, 9)).unwrap().unwrap();
        assert_eq!(release.version, Version::new(1, 2, 0));
        let folder = tempfile::tempdir().unwrap();
        let download = source.download(&release, NAME, folder.path()).unwrap();
        assert_eq!(std::fs::read_to_string(download.path).unwrap(), "program");
        assert!(source.download(&release, "other", folder.path()).is_err());
    }

    #[test]
    fn damaged_files_are_thrown_away() {
        let key = SecretKey::generate();
        let list = list("program");
        let signature = signed(&list, &key);
        let address = serve(vec![
            (LIST, list),
            (SIGNATURE, signature),
            (NAME, "something else".into()),
        ]);
        let source = source(&address, &key);
        let release = source.newer_than(&Version::new(1, 0, 0)).unwrap().unwrap();
        let folder = tempfile::tempdir().unwrap();
        assert!(source.download(&release, NAME, folder.path()).is_err());
        assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 0);
    }

    #[test]
    fn only_our_signature_counts() {
        let (key, other) = (SecretKey::generate(), SecretKey::generate());
        let text = list("program");
        let good = signed(&text, &key);
        let check = |list: &str, signature: &str| Release::check(list.as_bytes(), signature.as_bytes(), &key.public());
        assert!(check(&text, &good).is_ok());
        assert!(check(&text, &format!("{good}\n")).is_ok());
        assert!(check(&text, &signed(&text, &other)).is_err());
        assert!(check(&text.replace("1.2.0", "9.9.9"), &good).is_err());
        assert!(check(&text, "").is_err());
    }

    #[test]
    fn a_release_has_one_version() {
        let key = SecretKey::generate();
        let mixed = list("a") + &list("b").replace("1.2.0", "1.3.0");
        for text in [mixed, String::new()] {
            assert!(Release::check(text.as_bytes(), signed(&text, &key).as_bytes(), &key.public()).is_err());
        }
        assert_eq!(
            version_in("zestrel-v1.0.0-beta.2-windows-x86_64-setup.exe"),
            Some(Version::parse("1.0.0-beta.2").unwrap())
        );
        assert_eq!(version_in("installer.sh"), None);
    }

    #[test]
    fn without_a_key_there_are_no_updates() {
        assert!(Source::new(NEWEST, "").is_none());
        assert!(Source::new(NEWEST, "zz").is_none());
    }
}
