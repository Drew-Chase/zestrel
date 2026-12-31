//! Which keys and buttons a viewer holds, also while the network stands still.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use zestrel_net::MouseButton;

use crate::keys;

/// How long the network has to work again before keys are pressed that it kept waiting. The news that they were let go
/// may be on the way.
const SETTLING: Duration = Duration::from_millis(80);

#[derive(Default)]
pub struct Held {
    keys: BTreeSet<u16>,
    pub buttons: Vec<MouseButton>,
    /// The viewer says so while keys are held, so its silence means something.
    is_told: bool,
    /// Keys that were let go because the viewer was silent, while it still seems to hold them.
    paused: BTreeSet<u16>,
    /// When the viewer was heard again.
    resumed: Option<Instant>,
}

impl Held {
    /// For everything that the viewer sends.
    pub fn hear(&mut self, now: Instant) {
        if !self.paused.is_empty() {
            self.resumed.get_or_insert(now);
        }
    }

    /// Returns whether this only repeats what is known. `None` means that there is nothing to do.
    pub fn key(&mut self, key: u16, is_down: bool) -> Option<bool> {
        if self.paused.contains(&key) {
            // It is up already, and repetitions are old news.
            if !is_down {
                self.paused.remove(&key);
            }
            return None;
        }
        let is_new = match is_down {
            true => self.keys.insert(key),
            false => self.keys.remove(&key),
        };
        Some(!is_new)
    }

    /// The viewer is silent. Returns the keys to let go, because programs would repeat them.
    pub fn miss_viewer(&mut self) -> Vec<u16> {
        self.resumed = None;
        if !self.is_told {
            return Vec::new();
        }
        let repeating: Vec<_> = self
            .keys
            .iter()
            .copied()
            .filter(|key| keys::repeats(*key) && !is_function_key(*key))
            .collect();
        for key in &repeating {
            self.keys.remove(key);
            self.paused.insert(*key);
        }
        repeating
    }

    /// The viewer still holds its keys. Returns those to press again.
    pub fn still(&mut self, now: Instant) -> Vec<u16> {
        self.is_told = true;
        if self.resumed.is_none_or(|at| now.duration_since(at) < SETTLING) {
            return Vec::new();
        }
        self.resumed = None;
        let again: Vec<_> = std::mem::take(&mut self.paused).into_iter().collect();
        self.keys.extend(&again);
        again
    }

    /// Returns what to let go.
    pub fn release_keys(&mut self) -> BTreeSet<u16> {
        self.paused.clear();
        std::mem::take(&mut self.keys)
    }

    pub fn release_buttons(&mut self) -> Vec<MouseButton> {
        std::mem::take(&mut self.buttons)
    }

    /// The next viewer may be an older one.
    pub fn forget_viewer(&mut self) {
        self.is_told = false;
    }
}

/// F1 to F24 type nothing, and programs use them together with other keys.
fn is_function_key(key: u16) -> bool {
    matches!(key, 0x3A..=0x45 | 0x68..=0x73)
}

#[cfg(test)]
mod tests {
    use super::*;

    const EQUALS: u16 = 0x2E;

    fn at(start: Instant, milliseconds: u64) -> Instant {
        start + Duration::from_millis(milliseconds)
    }

    #[test]
    fn a_key_let_go_during_a_pause_is_typed_once() {
        let (mut held, start) = (Held::default(), Instant::now());
        held.still(start);
        assert_eq!(held.key(EQUALS, true), Some(false));
        assert_eq!(held.key(keys::LEFT_SHIFT, true), Some(false));
        // Shift doesn't repeat, and letting it go would change what comes next.
        assert_eq!(held.miss_viewer(), [EQUALS]);
        // Then everything arrives at once.
        for _ in 0..5 {
            held.hear(at(start, 1500));
            assert!(held.still(at(start, 1500)).is_empty());
        }
        assert_eq!(held.key(EQUALS, true), None);
        assert_eq!(held.key(EQUALS, false), None);
        assert!(held.still(at(start, 1700)).is_empty());
        // The next time it's an ordinary key again.
        assert_eq!(held.key(EQUALS, true), Some(false));
        assert_eq!(held.key(EQUALS, false), Some(false));
        assert_eq!(held.key(keys::LEFT_SHIFT, false), Some(false));
    }

    #[test]
    fn a_key_that_stays_held_comes_back() {
        let (mut held, start) = (Held::default(), Instant::now());
        held.still(start);
        held.key(EQUALS, true);
        assert_eq!(held.miss_viewer(), [EQUALS]);
        held.hear(at(start, 1000));
        assert!(held.still(at(start, 1000)).is_empty());
        held.hear(at(start, 1100));
        assert_eq!(held.still(at(start, 1100)), [EQUALS]);
        assert_eq!(held.release_keys(), BTreeSet::from([EQUALS]));
    }

    /// F3+F4 in Minecraft, with a pause of the network in between.
    #[test]
    fn keys_stay_together_during_a_pause() {
        let (f3, f4) = (0x3C, 0x3D);
        let (mut held, start) = (Held::default(), Instant::now());
        held.still(start);
        assert_eq!(held.key(f3, true), Some(false));
        assert!(held.miss_viewer().is_empty());
        held.hear(at(start, 300));
        assert_eq!(held.key(f4, true), Some(false));
        assert_eq!(held.release_keys(), BTreeSet::from([f3, f4]));
    }

    #[test]
    fn older_viewers_may_be_silent() {
        let mut held = Held::default();
        held.key(EQUALS, true);
        assert!(held.miss_viewer().is_empty());
    }
}
