//! Signs releases, so installed copies know that they are ours.

use std::fs;
use std::path::Path;

use anyhow::{Context, Result, ensure};
use data_encoding::HEXLOWER_PERMISSIVE as HEX;
use iroh_base::SecretKey;
use zestrel_update::{LIST, SIGNATURE};

/// Holds the private key while signing.
const VARIABLE: &str = "UPDATE_SIGNING_KEY";

/// Makes a new pair, the private one as a line that `gh secret set --env-file` reads. The public half belongs into the repository, the private one must never get there.
pub fn new_key(public: &Path, private: &Path) -> Result<()> {
    let current = fs::read_to_string(public).unwrap_or_default();
    ensure!(
        current.trim().is_empty(),
        "{} already holds a key. Installed copies only accept updates signed with it, so it must stay.",
        public.display()
    );
    ensure!(!private.exists(), "{} exists already", private.display());
    let key = SecretKey::generate();
    fs::write(private, format!("{VARIABLE}={}\n", HEX.encode(&key.to_bytes())))?;
    fs::write(public, HEX.encode(key.public().as_bytes()) + "\n")?;
    Ok(())
}

pub fn sign(directory: &Path, public: &Path) -> Result<()> {
    let key = std::env::var(VARIABLE).ok().filter(|key| !key.trim().is_empty());
    let key = key.with_context(|| format!("{VARIABLE} is missing. Run `just update-key` once."))?;
    sign_with(&key, directory, public)
}

fn sign_with(key: &str, directory: &Path, public: &Path) -> Result<()> {
    let key: Option<[u8; 32]> = HEX
        .decode(key.trim().as_bytes())
        .ok()
        .and_then(|key| key.try_into().ok());
    let key = SecretKey::from_bytes(&key.with_context(|| format!("{VARIABLE} is not a key"))?);
    let expected = fs::read_to_string(public)?;
    ensure!(
        HEX.encode(key.public().as_bytes()) == expected.trim(),
        "{VARIABLE} doesn't belong to {}",
        public.display()
    );
    let list = fs::read(directory.join(LIST))?;
    fs::write(
        directory.join(SIGNATURE),
        HEX.encode(&key.sign(&list).to_bytes()) + "\n",
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_right_key_signs() {
        let folder = tempfile::tempdir().unwrap();
        let path = |name| folder.path().join(name);
        new_key(&path("public"), &path("private")).unwrap();
        assert!(
            new_key(&path("public"), &path("other")).is_err(),
            "it would lock everybody out"
        );
        fs::write(path(LIST), "list").unwrap();
        let line = fs::read_to_string(path("private")).unwrap();
        let key = line.trim().strip_prefix("UPDATE_SIGNING_KEY=").unwrap();
        sign_with(key, folder.path(), &path("public")).unwrap();
        assert!(path(SIGNATURE).exists());
        let other = HEX.encode(&SecretKey::generate().to_bytes());
        assert!(sign_with(&other, folder.path(), &path("public")).is_err());
    }
}
