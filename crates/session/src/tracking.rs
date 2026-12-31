//! Finds out what happens to the pointer, where the desktop doesn't tell. If it goes where the viewer didn't put it, it's
//! the mouse of this computer. If it doesn't go where the viewer puts it, a program holds on to it, like games do.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// The desktop may take this long to show where the pointer was put.
const DELAY: Duration = Duration::from_millis(300);
/// Rounding, on the way to the desktop and back.
const NEAR: f64 = 3.;
/// One jump may be a program's doing. A hand goes on moving.
const HAND: Duration = Duration::from_millis(500);
/// How long, and how often, the pointer has to ignore the viewer.
const IGNORES_AFTER: Duration = Duration::from_millis(100);
const IGNORES: u32 = 3;

type Place = (f64, f64);

#[derive(Default)]
pub struct Tracking {
    /// Where the viewer put it lately.
    put: VecDeque<(Instant, Place)>,
    seen: Option<Place>,
    /// The viewer moved it by a distance, so nobody knows where it should be.
    is_adrift: Option<Instant>,
    used: Option<Instant>,
    /// It was somewhere unexpected.
    jumped: Option<Instant>,
    /// Since when it ignores the viewer, and how often it did.
    ignored: Option<(Instant, u32)>,
    is_held: bool,
    /// It moved last time, although a program held on to it.
    is_loose: bool,
}

impl Tracking {
    pub fn put(&mut self, place: Place, now: Instant) {
        // At the edge of a window that keeps the pointer inside, it still follows in one direction.
        let is_elsewhere = |seen: Place| (place.0 - seen.0).abs() > NEAR && (place.1 - seen.1).abs() > NEAR;
        if self.seen.is_none_or(is_elsewhere) {
            self.ignored.get_or_insert((now, 0)).1 += 1;
        }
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
        let stayed = self.seen.is_some_and(is_near);
        let follows = self.put.iter().any(|(_, place)| is_near(*place));
        if self.is_held {
            // Programs may move it a little while they hold on to it.
            let was_loose = std::mem::replace(&mut self.is_loose, !stayed);
            if !stayed && (was_loose || follows || self.seen.is_none()) {
                self.let_go();
            }
        } else if stayed {
            self.check(now);
        } else {
            self.ignored = None;
            if !follows && self.is_adrift.is_none() && self.seen.is_some() {
                let before = self.jumped.replace(now);
                if before.is_some_and(|at| now.duration_since(at) < HAND) {
                    self.used = Some(now);
                }
            }
        }
        self.seen = Some(place);
    }

    /// Called instead while there is no pointer to see. It may be on another monitor, until the viewer puts it here.
    pub fn miss(&mut self, now: Instant) {
        if self.seen.take().is_some() && !self.is_held {
            self.ignored = None;
        }
        self.check(now);
    }

    /// Whether a program holds on to the pointer.
    pub fn is_held(&self) -> bool {
        self.is_held
    }

    fn check(&mut self, now: Instant) {
        self.is_held |=
            (self.ignored).is_some_and(|(since, times)| times >= IGNORES && now.duration_since(since) >= IGNORES_AFTER);
    }

    fn let_go(&mut self) {
        (self.is_held, self.is_loose, self.ignored) = (false, false, None);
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
        assert_eq!(tracking.last_used(), None);
        tracking.see((490., 0.), at(5150));
        assert_eq!(tracking.last_used(), Some(at(5150)));
        // Also while the viewer moves.
        tracking.put((0., 0.), at(6000));
        tracking.see((900., 900.), at(6100));
        tracking.see((910., 910.), at(6150));
        assert_eq!(tracking.last_used(), Some(at(6150)));
        // Distances leave it open where the pointer ends.
        tracking.moved(at(7000));
        tracking.see((5., 5.), at(7100));
        tracking.see((25., 5.), at(7150));
        assert_eq!(tracking.last_used(), Some(at(6150)));
    }

    /// The viewer moves for a while, and the pointer shows up where `seen` says.
    fn play(tracking: &mut Tracking, start: Instant, seen: impl Fn(Place) -> Option<Place>) {
        for step in 0..20 {
            let (place, now) = ((f64::from(step) * 20., f64::from(step) * 9.), start + DELAY * step / 10);
            tracking.put(place, now);
            match seen(place) {
                Some(place) => tracking.see(place, now),
                None => tracking.miss(now),
            }
        }
    }

    #[test]
    fn programs_that_hold_on_are_noticed() {
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs(seconds);
        let mut tracking = Tracking::default();
        play(&mut tracking, at(0), Some);
        assert!(!tracking.is_held());
        // Locked in the middle.
        play(&mut tracking, at(10), |_| Some((500., 500.)));
        assert!(tracking.is_held());
        // The viewer sends distances now, which move nothing until the program lets go.
        tracking.moved(at(20));
        tracking.see((500., 500.), at(20));
        tracking.see((510., 500.), at(21));
        assert!(tracking.is_held());
        tracking.see((520., 500.), at(22));
        assert!(!tracking.is_held());
        // Hidden.
        play(&mut tracking, at(30), |_| None);
        assert!(tracking.is_held());
        tracking.miss(at(40));
        assert!(tracking.is_held());
        tracking.see((300., 300.), at(41));
        assert!(!tracking.is_held());
        assert_eq!(tracking.last_used(), None);
    }

    #[test]
    fn hidden_pointers_that_come_back_are_free() {
        let start = Instant::now();
        let mut tracking = Tracking::default();
        play(&mut tracking, start, Some);
        // Hidden while somebody types, or on another monitor.
        for second in 5..9 {
            tracking.miss(start + Duration::from_secs(second));
        }
        assert!(!tracking.is_held());
        play(&mut tracking, start + Duration::from_secs(10), Some);
        assert!(!tracking.is_held());
        // Kept inside a window whose edge is on the right.
        play(&mut tracking, start + Duration::from_secs(20), |(x, y)| {
            Some((x.min(100.), y))
        });
        assert!(!tracking.is_held());
    }
}
