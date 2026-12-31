use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use zestrel_protocol::Control;
use zestrel_session::Rules;

use crate::identity;
use crate::shortcuts::Shortcuts;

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
    /// Goes on beside the clock when the last window is closed.
    pub stays_in_background: bool,
    /// The mouse of this computer stops those of visitors.
    pub is_host_first: bool,
    /// And also their keyboards.
    pub pauses_keyboard: bool,
    pub shares_sound: bool,
    /// What to use of other computers, where that isn't everything.
    pub modes: BTreeMap<Uuid, Control>,
    /// Shows how a session is going.
    pub shows_info: bool,
    /// How loud other computers are here, in percent.
    pub volume: u8,
    pub is_muted: bool,
    pub shortcuts: Shortcuts,
}

impl Default for Settings {
    fn default() -> Self {
        let rules = Rules::default();
        Self {
            system_window_frame: false,
            may_be_controlled: true,
            // Who only tries a portable copy doesn't expect it to come back.
            starts_with_system: portable_folder().is_none(),
            stays_in_background: true,
            is_host_first: rules.is_host_first,
            pauses_keyboard: rules.pauses_keyboard,
            shares_sound: rules.shares_sound,
            modes: BTreeMap::new(),
            shows_info: false,
            volume: 100,
            is_muted: false,
            shortcuts: Shortcuts::default(),
        }
    }
}

impl Settings {
    /// What to use of another computer.
    pub fn mode(&self, device: Uuid) -> Control {
        self.modes.get(&device).copied().unwrap_or_default()
    }

    pub fn set_mode(&mut self, device: Uuid, mode: Control) {
        match mode == Control::ALL {
            true => self.modes.remove(&device),
            false => self.modes.insert(device, mode),
        };
    }

    /// How visitors are treated.
    pub fn rules(&self) -> Rules {
        Rules {
            is_host_first: self.is_host_first,
            pauses_keyboard: self.pauses_keyboard,
            shares_sound: self.shares_sound,
        }
    }

    pub fn load() -> Self {
        let Some(path) = path() else {
            return Self::default();
        };
        Self::read(&path)
    }

    pub fn save(&self) -> Result<()> {
        self.write(&path().context("this user has no folder for settings")?)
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

/// Portable copies keep everything beside the program, so that nothing is left when their folder is deleted.
/// Development builds don't, and there are no downloads for Macs yet.
pub fn portable_folder() -> Option<PathBuf> {
    #[cfg(not(any(target_os = "macos", debug_assertions)))]
    return Some(zestrel_update::portable_folder()?.join("data"));
    #[cfg(any(target_os = "macos", debug_assertions))]
    None
}

fn folder() -> Option<PathBuf> {
    if let Some(folder) = portable_folder() {
        return Some(folder);
    }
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
            modes: BTreeMap::from([(Uuid::nil(), Control::NOTHING)]),
            ..Settings::default()
        };
        settings.write(&path).unwrap();
        settings.write(&path).unwrap();
        assert_eq!(Settings::read(&path), settings);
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
