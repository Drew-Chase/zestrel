use std::fs;
use std::path::{Path, PathBuf};
#[cfg(not(target_os = "macos"))]
use std::sync::LazyLock;

use anyhow::{Context, Result};
use directories::ProjectDirs;
use serde::{Deserialize, Serialize};

use crate::identity;

/// What the user chose, kept as JSON. Unknown or damaged files fall back to the defaults.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Use the system's title bar and buttons instead of our own.
    pub system_window_frame: bool,
    /// Lets the user's other computers, and those of chosen friends, control this one.
    pub may_be_controlled: bool,
    /// Starts without a window when the user signs in to this computer.
    pub starts_with_system: bool,
    /// The same for portable copies. They share this file with an installed one, but not this choice.
    pub portable_starts_with_system: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            system_window_frame: false,
            may_be_controlled: true,
            starts_with_system: true,
            portable_starts_with_system: false,
        }
    }
}

impl Settings {
    pub fn load() -> Self {
        let Some(path) = path() else {
            return Self::default();
        };
        Self::read(&path)
    }

    pub fn save(&self) -> Result<()> {
        self.write(&path().context("this user has no folder for settings")?)
    }

    /// Whether this copy starts with the system.
    pub fn starts(&self) -> bool {
        match is_portable() {
            true => self.portable_starts_with_system,
            false => self.starts_with_system,
        }
    }

    pub fn switch_starts(&mut self) {
        match is_portable() {
            true => self.portable_starts_with_system ^= true,
            false => self.starts_with_system ^= true,
        }
    }

    fn read(path: &Path) -> Self {
        let Ok(saved) = fs::read(path) else {
            return Self::default();
        };
        serde_json::from_slice(&saved).unwrap_or_else(|error| {
            tracing::warn!("ignoring the settings, they can't be read: {error}");
            Self::default()
        })
    }

    fn write(&self, path: &Path) -> Result<()> {
        let folder = path.parent().context("the settings need a folder")?;
        fs::create_dir_all(folder)?;
        let new = path.with_extension("new");
        fs::write(&new, serde_json::to_vec_pretty(self)?)?;
        fs::rename(new, path)?;
        Ok(())
    }
}

#[cfg(not(target_os = "macos"))]
fn is_portable() -> bool {
    static ANSWER: LazyLock<bool> = LazyLock::new(zestrel_update::is_portable);
    *ANSWER
}

/// There are no downloads for Macs yet.
#[cfg(target_os = "macos")]
fn is_portable() -> bool {
    false
}

fn folder() -> Option<PathBuf> {
    Some(
        ProjectDirs::from("", "", &identity::program_name())?
            .config_dir()
            .to_owned(),
    )
}

fn path() -> Option<PathBuf> {
    Some(folder()?.join("settings.json"))
}

/// Keeps a word beside the settings.
#[cfg(not(target_os = "macos"))]
pub fn remember(name: &str, word: &str) {
    let written = folder().map(|folder| fs::create_dir_all(&folder).and_then(|()| fs::write(folder.join(name), word)));
    if !matches!(written, Some(Ok(()))) {
        tracing::warn!("{name} wasn't written down");
    }
}

#[cfg(not(target_os = "macos"))]
pub fn recall(name: &str) -> Option<String> {
    fs::read_to_string(folder()?.join(name)).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn come_back_after_saving() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("new folder/settings.json");
        assert_eq!(Settings::read(&path), Settings::default());
        let settings = Settings {
            system_window_frame: true,
            may_be_controlled: false,
            starts_with_system: false,
            portable_starts_with_system: true,
        };
        settings.write(&path).unwrap();
        settings.write(&path).unwrap();
        assert_eq!(Settings::read(&path), settings);
    }

    #[test]
    fn portable_copies_have_to_be_asked() {
        // Version 0.1.0 wrote this without anybody's wish.
        let mut settings: Settings = serde_json::from_str(r#"{"starts_with_system": true}"#).unwrap();
        assert!(settings.starts_with_system);
        // Tests run from a folder that no installer knows.
        assert_eq!(settings.starts(), cfg!(target_os = "macos"));
        settings.switch_starts();
        assert_eq!(settings.starts(), cfg!(not(target_os = "macos")));
    }

    #[test]
    fn damaged_files_are_ignored() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("settings.json");
        fs::write(&path, "{").unwrap();
        assert_eq!(Settings::read(&path), Settings::default());
        fs::write(&path, r#"{"from_a_newer_version": 1}"#).unwrap();
        assert_eq!(Settings::read(&path), Settings::default());
    }
}
