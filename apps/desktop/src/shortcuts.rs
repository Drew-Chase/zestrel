//! The few keys that a session keeps for itself. The user can choose others.

use gpui_kit::Modifiers;
use serde::{Deserialize, Serialize};
use zestrel_session::keys;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shortcut {
    /// Gives mouse and keyboard back to this computer.
    Free,
    /// Locks the pointer for games, or lets it go.
    Lock,
    /// Shows how the session is going.
    Info,
}

impl Shortcut {
    pub const ALL: [Self; 3] = [Self::Free, Self::Lock, Self::Info];

    pub fn title(self) -> &'static str {
        match self {
            Self::Free => "Get mouse and keyboard back",
            Self::Lock => "Lock the mouse for games",
            Self::Info => "Show how the session is going",
        }
    }
}

/// Keys that are pressed together.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Keys {
    pub control: bool,
    pub alt: bool,
    pub shift: bool,
    pub system: bool,
    /// Its place on the keyboard, as USB numbers it.
    pub key: u16,
}

/// Which keys do what.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Shortcuts {
    free: Keys,
    lock: Keys,
    info: Keys,
}

const DELETE: u16 = 0x4C;

impl Default for Shortcuts {
    fn default() -> Self {
        let with = |key| Keys {
            control: true,
            alt: true,
            shift: true,
            system: false,
            key,
        };
        Self {
            free: with(0x0E),
            lock: with(0x10),
            info: with(0x0C),
        }
    }
}

impl Shortcuts {
    pub fn keys(&self, shortcut: Shortcut) -> Keys {
        match shortcut {
            Shortcut::Free => self.free,
            Shortcut::Lock => self.lock,
            Shortcut::Info => self.info,
        }
    }

    /// Fails with a reason for the user.
    pub fn set(&mut self, shortcut: Shortcut, keys: Keys) -> Result<(), &'static str> {
        if !keys.is_usable() {
            return Err("Hold Ctrl, Alt or the system key together with another key");
        }
        if self.find(keys).is_some_and(|other| other != shortcut) {
            return Err("Another one of these uses that already");
        }
        *match shortcut {
            Shortcut::Free => &mut self.free,
            Shortcut::Lock => &mut self.lock,
            Shortcut::Info => &mut self.info,
        } = keys;
        Ok(())
    }

    pub fn find(&self, keys: Keys) -> Option<Shortcut> {
        Shortcut::ALL.into_iter().find(|shortcut| self.keys(*shortcut) == keys)
    }
}

impl Keys {
    /// From what the app hears, which is a name and not a place.
    pub fn from_name(name: &str, held: Modifiers) -> Option<Self> {
        Some(Self {
            control: held.control,
            alt: held.alt,
            shift: held.shift,
            system: held.platform,
            key: keys::from_name(name)?,
        })
    }

    /// Typing must still work, and Windows keeps Ctrl+Alt+Del for itself.
    fn is_usable(self) -> bool {
        let is_for_the_system = self.control && self.alt && self.key == DELETE;
        // F1 to F12, scroll lock and pause, F13 to F24.
        let works_alone = matches!(self.key, 0x3A..=0x45 | 0x47 | 0x48 | 0x68..=0x73);
        !is_for_the_system && (works_alone || self.control || self.alt || self.system)
    }

    pub fn is_escape(self) -> bool {
        self.key == 0x29 && !(self.control || self.alt || self.shift || self.system)
    }

    /// The way it is written, for example Ctrl+Alt+Shift+K.
    pub fn label(self) -> String {
        let system = match cfg!(windows) {
            true => "Win",
            false => "Super",
        };
        let held = [
            (self.control, "Ctrl"),
            (self.alt, "Alt"),
            (self.shift, "Shift"),
            (self.system, system),
        ];
        let mut names: Vec<_> = held
            .into_iter()
            .filter(|(is_held, _)| *is_held)
            .map(|(_, name)| name.to_owned())
            .collect();
        names.push(name(self.key));
        names.join("+")
    }
}

/// What is printed on the key, as far as that is known.
fn name(key: u16) -> String {
    #[cfg(windows)]
    if let Some(letter) = crate::keyboard::letter(key) {
        return letter.to_string();
    }
    let name = keys::name(key).unwrap_or_default();
    let mut letters = name.chars();
    match letters.next() {
        Some(first) => first.to_uppercase().chain(letters).collect(),
        None => format!("Key {key}"),
    }
}

/// Follows shift and its friends among keys that come straight from the keyboard.
#[cfg(not(target_os = "macos"))]
#[derive(Default)]
pub struct Held(u8);

#[cfg(not(target_os = "macos"))]
impl Held {
    /// Returns what is pressed together, once there is more than these.
    pub fn press(&mut self, key: u16, is_down: bool) -> Option<Keys> {
        if let 0xE0..=0xE7 = key {
            // Control, shift, alt and system, first those on the left.
            let bit = 1 << (key - 0xE0);
            match is_down {
                true => self.0 |= bit,
                false => self.0 &= !bit,
            }
            return None;
        }
        let both_sides = self.0 | self.0 >> 4;
        let has = |place: u8| both_sides >> place & 1 == 1;
        is_down.then(|| Keys {
            control: has(0),
            shift: has(1),
            alt: has(2),
            system: has(3),
            key,
        })
    }
}

/// Finds shortcuts among keys that the app doesn't hear about.
#[cfg(not(target_os = "macos"))]
pub struct Finder {
    shortcuts: Shortcuts,
    held: Held,
    /// The key that was taken, whose end nobody else has to hear of either.
    taken: Option<u16>,
}

#[cfg(not(target_os = "macos"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Found {
    /// For the other computer.
    Nothing,
    /// A part of a shortcut that already did its work.
    Rest,
    Shortcut(Shortcut),
}

#[cfg(not(target_os = "macos"))]
impl Finder {
    pub fn new(shortcuts: Shortcuts) -> Self {
        Self {
            shortcuts,
            held: Held::default(),
            taken: None,
        }
    }

    pub fn look(&mut self, key: u16, is_down: bool) -> Found {
        let pressed = self.held.press(key, is_down);
        if self.taken == Some(key) {
            if !is_down {
                self.taken = None;
            }
            return Found::Rest;
        }
        match pressed.and_then(|keys| self.shortcuts.find(keys)) {
            Some(shortcut) => {
                self.taken = Some(key);
                Found::Shortcut(shortcut)
            }
            None => Found::Nothing,
        }
    }
}

#[cfg(all(test, not(target_os = "macos")))]
mod tests {
    use super::*;

    #[test]
    fn found_only_with_all_keys_and_only_once() {
        let mut finder = Finder::new(Shortcuts::default());
        assert_eq!(finder.look(0x0E, true), Found::Nothing);
        assert_eq!(finder.look(0x0E, false), Found::Nothing);
        for key in [0xE0, 0xE5] {
            assert_eq!(finder.look(key, true), Found::Nothing);
        }
        assert_eq!(finder.look(0x0E, true), Found::Nothing);
        assert_eq!(finder.look(0xE2, true), Found::Nothing);
        assert_eq!(finder.look(0x0E, true), Found::Shortcut(Shortcut::Free));
        // It repeats while it is held.
        assert_eq!(finder.look(0x0E, true), Found::Rest);
        assert_eq!(finder.look(0xE2, false), Found::Nothing);
        assert_eq!(finder.look(0x0E, false), Found::Rest);
        assert_eq!(finder.look(0x0E, true), Found::Nothing);
    }

    #[test]
    fn others_can_be_chosen_if_they_leave_typing_alone() {
        let mut shortcuts = Shortcuts::default();
        let keys = |name: &str, held: Modifiers| Keys::from_name(name, held).unwrap();
        let control = Modifiers {
            control: true,
            ..Modifiers::default()
        };
        assert!(shortcuts.set(Shortcut::Free, keys("a", Modifiers::default())).is_err());
        assert!(shortcuts.set(Shortcut::Free, shortcuts.lock).is_err());
        assert!(shortcuts.set(Shortcut::Free, shortcuts.free).is_ok());
        assert_eq!(shortcuts.set(Shortcut::Free, keys("f9", Modifiers::default())), Ok(()));
        assert_eq!(shortcuts.free.label(), "F9");
        assert_eq!(shortcuts.set(Shortcut::Free, keys("enter", control)), Ok(()));
        assert_eq!(shortcuts.free.label(), "Ctrl+Enter");
        let mut finder = Finder::new(shortcuts);
        finder.look(0xE4, true);
        assert_eq!(finder.look(0x28, true), Found::Shortcut(Shortcut::Free));
        let saved = serde_json::to_string(&shortcuts).unwrap();
        assert_eq!(serde_json::from_str::<Shortcuts>(&saved).unwrap(), shortcuts);
        assert_eq!(serde_json::from_str::<Shortcuts>("{}").unwrap(), Shortcuts::default());
    }
}
