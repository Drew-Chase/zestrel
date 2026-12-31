//! One number for each key, no matter which system or language: its place on the keyboard, as USB numbers it.

/// A key's USB number, Windows' scan code, and GPUI's name if it has one. Scan codes above 0xE000 are the extended
/// ones.
type Key = (u16, u16, &'static str);

pub const LEFT_CONTROL: u16 = 0xE0;
pub const LEFT_SHIFT: u16 = 0xE1;
pub const LEFT_ALT: u16 = 0xE2;
pub const LEFT_SYSTEM: u16 = 0xE3;
pub const CAPS_LOCK: u16 = 0x39;
/// Has no scan code that Windows accepts.
pub const PAUSE: u16 = 0x48;
const RIGHT_SHIFT_SCAN: u16 = 0x36;

#[rustfmt::skip]
const KEYS: &[Key] = &[
    (0x04, 0x1E, "a"), (0x05, 0x30, "b"), (0x06, 0x2E, "c"), (0x07, 0x20, "d"), (0x08, 0x12, "e"), (0x09, 0x21, "f"),
    (0x0A, 0x22, "g"), (0x0B, 0x23, "h"), (0x0C, 0x17, "i"), (0x0D, 0x24, "j"), (0x0E, 0x25, "k"), (0x0F, 0x26, "l"),
    (0x10, 0x32, "m"), (0x11, 0x31, "n"), (0x12, 0x18, "o"), (0x13, 0x19, "p"), (0x14, 0x10, "q"), (0x15, 0x13, "r"),
    (0x16, 0x1F, "s"), (0x17, 0x14, "t"), (0x18, 0x16, "u"), (0x19, 0x2F, "v"), (0x1A, 0x11, "w"), (0x1B, 0x2D, "x"),
    (0x1C, 0x15, "y"), (0x1D, 0x2C, "z"),
    (0x1E, 0x02, "1"), (0x1F, 0x03, "2"), (0x20, 0x04, "3"), (0x21, 0x05, "4"), (0x22, 0x06, "5"), (0x23, 0x07, "6"),
    (0x24, 0x08, "7"), (0x25, 0x09, "8"), (0x26, 0x0A, "9"), (0x27, 0x0B, "0"),
    (0x28, 0x1C, "enter"), (0x29, 0x01, "escape"), (0x2A, 0x0E, "backspace"), (0x2B, 0x0F, "tab"),
    (0x2C, 0x39, "space"), (0x2D, 0x0C, "-"), (0x2E, 0x0D, "="), (0x2F, 0x1A, "["), (0x30, 0x1B, "]"),
    (0x31, 0x2B, "\\"), (0x33, 0x27, ";"), (0x34, 0x28, "'"), (0x35, 0x29, "`"), (0x36, 0x33, ","), (0x37, 0x34, "."),
    (0x38, 0x35, "/"), (CAPS_LOCK, 0x3A, "capslock"),
    (0x3A, 0x3B, "f1"), (0x3B, 0x3C, "f2"), (0x3C, 0x3D, "f3"), (0x3D, 0x3E, "f4"), (0x3E, 0x3F, "f5"),
    (0x3F, 0x40, "f6"), (0x40, 0x41, "f7"), (0x41, 0x42, "f8"), (0x42, 0x43, "f9"), (0x43, 0x44, "f10"),
    (0x44, 0x57, "f11"), (0x45, 0x58, "f12"),
    (0x46, 0xE037, "printscreen"), (0x47, 0x46, "scrolllock"), (PAUSE, 0x45, "pause"), (0x49, 0xE052, "insert"),
    (0x4A, 0xE047, "home"), (0x4B, 0xE049, "pageup"), (0x4C, 0xE053, "delete"), (0x4D, 0xE04F, "end"),
    (0x4E, 0xE051, "pagedown"), (0x4F, 0xE04D, "right"), (0x50, 0xE04B, "left"), (0x51, 0xE050, "down"),
    (0x52, 0xE048, "up"),
    // The number block.
    (0x53, 0xE045, "numlock"), (0x54, 0xE035, ""), (0x55, 0x37, ""), (0x56, 0x4A, ""), (0x57, 0x4E, ""),
    (0x58, 0xE01C, ""), (0x59, 0x4F, ""), (0x5A, 0x50, ""), (0x5B, 0x51, ""), (0x5C, 0x4B, ""), (0x5D, 0x4C, ""),
    (0x5E, 0x4D, ""), (0x5F, 0x47, ""), (0x60, 0x48, ""), (0x61, 0x49, ""), (0x62, 0x52, ""), (0x63, 0x53, ""),
    // Beside the left shift key, outside of America.
    (0x64, 0x56, "<"), (0x65, 0xE05D, "menu"),
    (0x68, 0x64, "f13"), (0x69, 0x65, "f14"), (0x6A, 0x66, "f15"), (0x6B, 0x67, "f16"), (0x6C, 0x68, "f17"),
    (0x6D, 0x69, "f18"), (0x6E, 0x6A, "f19"), (0x6F, 0x6B, "f20"), (0x70, 0x6C, "f21"), (0x71, 0x6D, "f22"),
    (0x72, 0x6E, "f23"), (0x73, 0x76, "f24"),
    (0x7F, 0xE020, ""), (0x80, 0xE030, ""), (0x81, 0xE02E, ""),
    // Japanese keyboards.
    (0x87, 0x73, ""), (0x88, 0x70, ""), (0x89, 0x7D, ""), (0x8A, 0x79, ""), (0x8B, 0x7B, ""),
    (LEFT_CONTROL, 0x1D, ""), (LEFT_SHIFT, 0x2A, ""), (LEFT_ALT, 0x38, ""), (LEFT_SYSTEM, 0xE05B, ""),
    (0xE4, 0xE01D, ""), (0xE5, RIGHT_SHIFT_SCAN, ""), (0xE6, 0xE038, ""), (0xE7, 0xE05C, ""),
];

/// What shift makes of a key on an American keyboard, for systems that only report that.
const SHIFTED: &str = "!1@2#3$4%5^6&7*8(9)0_-+={[}]|\\:;\"'~`<,>.?/";

/// Louder, softer and mute belong to the speakers in front of the user.
pub fn is_volume(key: u16) -> bool {
    (0x7F..=0x81).contains(&key)
}

/// From what Windows reports about a pressed key. `None` for keys that don't exist, such as the control key that
/// Windows makes up for AltGr.
pub fn from_windows(scan: u32, is_extended: bool) -> Option<u16> {
    let scan = match (u16::try_from(scan).ok()?, is_extended) {
        (0x54, false) => 0xE037, // Print screen while alt is held.
        (RIGHT_SHIFT_SCAN, _) => RIGHT_SHIFT_SCAN,
        (scan, false) => scan,
        (scan, true) => 0xE000 | scan,
    };
    KEYS.iter().find(|key| key.1 == scan).map(|key| key.0)
}

/// From GPUI's name of a key. It names letters by what they type, so on other keyboard layouts the place is that of
/// the same letter in America.
pub fn from_name(name: &str) -> Option<u16> {
    let mut characters = SHIFTED.chars();
    let mut plain = String::new();
    while let (Some(shifted), Some(key)) = (characters.next(), characters.next()) {
        // "<" is a key of its own too, but more often a comma.
        if name.chars().eq([shifted]) {
            plain.push(key);
        }
    }
    let name = if plain.is_empty() { name } else { &plain };
    KEYS.iter()
        .find(|key| !key.2.is_empty() && key.2.eq_ignore_ascii_case(name))
        .map(|key| key.0)
}

/// The name of a key in America, if it has one.
pub fn name(key: u16) -> Option<&'static str> {
    let name = KEYS.iter().find(|known| known.0 == key)?.2;
    (!name.is_empty()).then_some(name)
}

/// The scan code for making Windows believe that a key was pressed, and whether it is an extended one.
pub fn to_windows(key: u16) -> Option<(u16, bool)> {
    let scan = KEYS.iter().find(|known| known.0 == key)?.1;
    match scan {
        0xE045 => Some((0x45, false)),
        _ if key == PAUSE => None,
        _ => Some((scan & 0xFF, scan > 0xE000)),
    }
}

/// The number that Linux gives a key, from its input-event-codes.h. Most are the same as the old scan codes.
pub fn to_linux(key: u16) -> Option<u16> {
    let scan = KEYS.iter().find(|known| known.0 == key)?.1;
    Some(match scan {
        _ if key == PAUSE => 119,
        0x64..=0x6E => 183 + scan - 0x64,
        0x76 => 194,
        0x01..=0x58 => scan,
        0xE01C => 96,
        0xE01D => 97,
        0xE035 => 98,
        0xE037 => 99,
        0xE038 => 100,
        0xE045 => 69,
        0xE047..=0xE049 => 102 + scan - 0xE047,
        0xE04B => 105,
        0xE04D => 106,
        0xE04F..=0xE053 => 107 + scan - 0xE04F,
        0xE020 => 113,
        0xE02E => 114,
        0xE030 => 115,
        0xE05B..=0xE05D => 125 + scan - 0xE05B,
        0x73 => 89,
        0x79 => 92,
        0x70 => 93,
        0x7B => 94,
        0x7D => 124,
        _ => return None,
    })
}

/// The other way around, for keyboards that Linux reports.
pub fn from_linux(code: u16) -> Option<u16> {
    KEYS.iter().find(|key| to_linux(key.0) == Some(code)).map(|key| key.0)
}

/// Whether holding a key does the same as pressing it again and again.
pub fn repeats(key: u16) -> bool {
    // Shift and its friends, and the keys that switch something on.
    !matches!(key, LEFT_CONTROL..=0xE7 | CAPS_LOCK | 0x47 | 0x53)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_key_comes_back() {
        for (index, key) in KEYS.iter().enumerate() {
            let twin = KEYS[..index].iter().find(|other| other.0 == key.0 || other.1 == key.1);
            assert_eq!(twin, None, "{key:x?} is there twice");
            assert_eq!(from_windows((key.1 & 0xFF).into(), key.1 > 0xE000), Some(key.0));
        }
    }

    #[test]
    fn unusual_reports_are_understood() {
        assert_eq!(from_windows(0x36, true), Some(0xE5));
        assert_eq!(from_windows(0x54, false), Some(0x46));
        assert_eq!(from_windows(0x21D, false), None);
        assert_eq!(to_windows(PAUSE), None);
        assert_eq!(to_windows(0x53), Some((0x45, false)));
        assert_eq!(to_windows(0x52), Some((0x48, true)));
        assert_eq!(to_windows(0xFFFF), None);
    }

    #[test]
    fn linux_knows_every_key() {
        let codes: Vec<_> = KEYS.iter().map(|key| to_linux(key.0)).collect();
        for (index, code) in codes.iter().enumerate() {
            assert!(code.is_some() && !codes[..index].contains(code), "{:x?}", KEYS[index]);
        }
        let expected = [
            (0x04, 30),
            (0x4F, 106),
            (0x52, 103),
            (0x4C, 111),
            (0x73, 194),
            (LEFT_SYSTEM, 125),
        ];
        assert!(expected.iter().all(|(key, code)| to_linux(*key) == Some(*code)));
        assert!(
            KEYS.iter()
                .all(|key| to_linux(key.0).and_then(from_linux) == Some(key.0))
        );
        assert_eq!(to_linux(0xFFFF), None);
        assert_eq!(from_linux(0), None);
        assert!(repeats(0x04) && !repeats(LEFT_SHIFT) && !repeats(CAPS_LOCK));
    }

    #[test]
    fn names_become_places() {
        assert_eq!(from_name("a"), Some(0x04));
        assert_eq!(from_name("A"), Some(0x04));
        assert_eq!(from_name("!"), Some(0x1E));
        assert_eq!(from_name("?"), Some(0x38));
        assert_eq!(from_name("\\"), Some(0x31));
        assert_eq!(from_name("ö"), None);
        assert_eq!(from_name(""), None);
    }
}
