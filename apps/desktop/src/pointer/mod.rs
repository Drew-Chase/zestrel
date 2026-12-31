//! Keeps the pointer where it is and reads the mouse instead, for programs on another computer that hold on to theirs.

use std::time::{Duration, Instant};

#[cfg_attr(windows, path = "windows.rs")]
#[cfg_attr(target_os = "linux", path = "linux.rs")]
mod system;

pub use system::Lock;

/// Fast mice report thousands of times a second, which no screen shows.
const PAUSE: Duration = Duration::from_millis(1);

/// Adds up distances and says when to send them.
#[derive(Default)]
struct Distance {
    x: f64,
    y: f64,
    sent: Option<Instant>,
}

impl Distance {
    /// Returns whole units. The rest is kept for the next time.
    fn add(&mut self, x: f64, y: f64, now: Instant) -> Option<(i32, i32)> {
        (self.x, self.y) = (self.x + x, self.y + y);
        if self.sent.is_some_and(|sent| now.duration_since(sent) < PAUSE) {
            return None;
        }
        self.take(now)
    }

    fn take(&mut self, now: Instant) -> Option<(i32, i32)> {
        let whole = (self.x.trunc(), self.y.trunc());
        if whole == (0., 0.) {
            return None;
        }
        (self.x, self.y) = (self.x - whole.0, self.y - whole.1);
        self.sent = Some(now);
        Some((whole.0 as i32, whole.1 as i32))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_and_frequent_movements_add_up() {
        let start = Instant::now();
        let at = |microseconds| start + Duration::from_micros(microseconds);
        let mut distance = Distance::default();
        assert_eq!(distance.add(0.4, 0., at(0)), None);
        assert_eq!(distance.add(0.7, -3., at(100)), Some((1, -3)));
        assert_eq!(distance.add(5., 0., at(200)), None);
        assert_eq!(distance.add(5., 0., at(1200)), Some((10, 0)));
        assert_eq!(distance.add(2., 0., at(1300)), None);
        // Before a click, everything has to be there.
        assert_eq!(distance.take(at(1310)), Some((2, 0)));
        assert_eq!(distance.take(at(1320)), None);
    }
}
