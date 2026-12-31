//! The few keys that a session keeps for itself, all of them with Ctrl, Alt and Shift.

use gpui_kit::Modifiers;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shortcut {
    /// Gives mouse and keyboard back to this computer.
    Free,
    /// Locks the pointer for games, or lets it go.
    Lock,
    /// Shows how the session is going.
    Info,
}

/// Their names, and where they are on a keyboard, as USB counts.
const ALL: [(&str, u16, Shortcut); 3] = [
    ("k", 0x0E, Shortcut::Free),
    ("m", 0x10, Shortcut::Lock),
    ("i", 0x0C, Shortcut::Info),
];

pub fn from_name(name: &str, held: Modifiers) -> Option<Shortcut> {
    let is_ours = held.control && held.alt && held.shift && !held.platform;
    let found = ALL.iter().find(|(own, ..)| name.eq_ignore_ascii_case(own));
    found.filter(|_| is_ours).map(|(.., shortcut)| *shortcut)
}

/// Finds them among keys that the app doesn't hear about, because they all go to the other computer.
#[cfg(not(target_os = "macos"))]
#[derive(Default)]
pub struct Finder {
    /// Control, shift, alt and system, as USB orders them, first those on the left.
    held: u8,
    /// The letter that was taken, whose end nobody else has to hear of either.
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
    pub fn look(&mut self, key: u16, is_down: bool) -> Found {
        if let 0xE0..=0xE7 = key {
            let bit = 1 << (key - 0xE0);
            match is_down {
                true => self.held |= bit,
                false => self.held &= !bit,
            }
            return Found::Nothing;
        }
        if self.taken == Some(key) {
            if !is_down {
                self.taken = None;
            }
            return Found::Rest;
        }
        let both_sides = self.held | self.held >> 4;
        let found = ALL.iter().find(|(_, own, _)| *own == key);
        match found {
            Some((.., shortcut)) if is_down && both_sides & 0x0F == 0b0111 => {
                self.taken = Some(key);
                Found::Shortcut(*shortcut)
            }
            _ => Found::Nothing,
        }
    }
}

#[cfg(all(test, not(target_os = "macos")))]
mod tests {
    use super::*;

    #[test]
    fn found_only_with_all_three_keys_and_only_once() {
        let mut finder = Finder::default();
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
}
