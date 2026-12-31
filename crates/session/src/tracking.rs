//! Tells the mouse of this computer from a viewer's, where the desktop doesn't: the pointer is somewhere the viewer didn't
//! put it.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// The desktop may take this long to show where the pointer was put.
const DELAY: Duration = Duration::from_millis(300);
/// Rounding, on the way to the desktop and back.
const NEAR: f64 = 3.;

type Place = (f64, f64);

#[derive(Default)]
pub struct Tracking {
    /// Where the viewer put it lately.
    put: VecDeque<(Instant, Place)>,
    seen: Option<Place>,
    /// The viewer moved it by a distance, so nobody knows where it should be.
    is_adrift: Option<Instant>,
    used: Option<Instant>,
}

impl Tracking {
    pub fn put(&mut self, place: Place, now: Instant) {
        self.put.push_back((now, place));
        self.forget(now);
    }

    pub fn moved(&mut self, now: Instant) {
        self.is_adrift = Some(now);
    }

    /// Called again and again with where the pointer is.
    pub fn see(&mut self, place: Place, now: Instant) {
        self.forget(now);
        let is_near = |other: Place| (place.0 - other.0).abs() <= NEAR && (place.1 - other.1).abs() <= NEAR;
        let is_expected = self.is_adrift.is_some()
            || self.seen.is_none_or(is_near)
            || self.put.iter().any(|(_, place)| is_near(*place));
        if !is_expected {
            self.used = Some(now);
        }
        self.seen = Some(place);
    }

    pub fn last_used(&self) -> Option<Instant> {
        self.used
    }

    fn forget(&mut self, now: Instant) {
        self.is_adrift.take_if(|at| now.duration_since(*at) > DELAY);
        while (self.put.front()).is_some_and(|(at, _)| now.duration_since(*at) > DELAY) {
            self.put.pop_front();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_unexpected_places_count() {
        let start = Instant::now();
        let at = |milliseconds| start + Duration::from_millis(milliseconds);
        let mut tracking = Tracking::default();
        tracking.see((10., 10.), at(0));
        // The viewer moves, and the desktop is a little behind.
        for step in 1..10 {
            tracking.put((step as f64 * 50., 0.), at(step * 20));
        }
        tracking.see((350., 1.), at(190));
        tracking.see((450., 0.), at(290));
        tracking.see((450., 0.), at(5000));
        assert_eq!(tracking.last_used(), None);
        // Now somebody at the computer does.
        tracking.see((470., 0.), at(5100));
        assert_eq!(tracking.last_used(), Some(at(5100)));
        // Also while the viewer moves.
        tracking.put((0., 0.), at(6000));
        tracking.see((900., 900.), at(6100));
        assert_eq!(tracking.last_used(), Some(at(6100)));
        // Distances leave it open where the pointer ends.
        tracking.moved(at(7000));
        tracking.see((5., 5.), at(7100));
        assert_eq!(tracking.last_used(), Some(at(6100)));
    }
}
