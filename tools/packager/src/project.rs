use std::fs;
use std::path::PathBuf;

use anyhow::{Context, Result, ensure};

pub struct Project {
    pub root: PathBuf,
    pub version: String,
}

impl Project {
    /// `just` runs everything from the root of the repository.
    pub fn load() -> Result<Self> {
        let root = std::path::absolute(".")?;
        let text = fs::read_to_string(root.join("Cargo.toml")).context("run this from the root of the repository")?;
        let version = version_in(&text).context("Cargo.toml has no version")?.to_owned();
        Ok(Self { root, version })
    }

    pub fn changelog(&self) -> Result<String> {
        fs::read_to_string(self.root.join("CHANGELOG.md")).context("CHANGELOG.md can't be read")
    }

    pub fn check_tag(&self, tag: &str) -> Result<()> {
        ensure!(
            tag == format!("v{}", self.version),
            "the tag {tag} does not match version {} in Cargo.toml",
            self.version
        );
        let key = fs::read_to_string(self.root.join("crates/update/key.pub")).unwrap_or_default();
        ensure!(
            !key.trim().is_empty(),
            "there is no key for signing updates. Run `just update-key` and commit it."
        );
        Ok(())
    }

    /// Without what comes after a hyphen, because Windows installers only know numbers.
    pub fn numeric_version(&self) -> &str {
        self.version.split(['-', '+']).next().unwrap_or(&self.version)
    }

    pub fn program(&self, name: &str) -> Result<PathBuf> {
        let path = self
            .root
            .join("target/release")
            .join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
        ensure!(path.is_file(), "{} is missing. Run `just build` first.", path.display());
        Ok(path)
    }

    pub fn file_name(&self, ending: &str) -> String {
        format!(
            "zestrel-v{}-{}-{}-{ending}",
            self.version,
            std::env::consts::OS,
            std::env::consts::ARCH
        )
    }

    pub fn staging(&self) -> PathBuf {
        self.root.join("target/package")
    }

    pub fn icon(&self) -> PathBuf {
        self.root.join("website/public/icon.svg")
    }

    pub fn fonts(&self) -> [PathBuf; 2] {
        ["Figtree-OFL.txt", "Unbounded-OFL.txt"].map(|name| self.root.join("apps/desktop/assets/fonts").join(name))
    }
}

pub fn version_in(manifest: &str) -> Option<&str> {
    let package = manifest.split_once("[workspace.package]")?.1;
    package
        .split_once("version = \"")?
        .1
        .split_once('"')
        .map(|(version, _)| version)
}

/// Returns the manifest with another version.
pub fn with_version(manifest: &str, new: &str) -> Option<String> {
    let old = version_in(manifest)?;
    let (before, package) = manifest.split_once("[workspace.package]")?;
    let package = package.replacen(&format!("version = \"{old}\""), &format!("version = \"{new}\""), 1);
    Some(format!("{before}[workspace.package]{package}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_found_and_changed() {
        let manifest = "[a]\nversion = \"9.9.9\"\n[workspace.package]\nversion = \"0.1.0\"\n[b]\nversion = \"0.1.0\"\n";
        assert_eq!(version_in(manifest), Some("0.1.0"));
        let new = with_version(manifest, "0.2.0-beta.1").unwrap();
        assert_eq!(new, manifest.replacen("0.1.0", "0.2.0-beta.1", 1));
        let project = Project {
            root: PathBuf::new(),
            version: "0.2.0-beta.1".into(),
        };
        assert_eq!(project.numeric_version(), "0.2.0");
        assert!(project.check_tag("v0.2.0").is_err());
        let error = project.check_tag("v0.2.0-beta.1").unwrap_err().to_string();
        assert!(
            error.contains("update-key"),
            "a release without a key would never update: {error}"
        );
    }
}
