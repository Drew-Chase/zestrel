//! What a viewer may do right now: only what the owner allows, the viewer itself wants, and whoever sits at the host
//! leaves to it.

use std::time::{Duration, Instant};

use tokio::sync::watch;
use zestrel_net::Input;
use zestrel_protocol::Control;

/// How long the mouse of the host has to rest before the viewer's works again.
const REST: Duration = Duration::from_secs(1);

/// How a computer treats its viewers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rules {
    /// The viewer's mouse waits while somebody uses the one of this computer.
    pub is_host_first: bool,
    /// Then the viewer's keyboard waits too.
    pub pauses_keyboard: bool,
    pub shares_sound: bool,
}

impl Default for Rules {
    fn default() -> Self {
        Self {
            is_host_first: true,
            pauses_keyboard: false,
            shares_sound: true,
        }
    }
}

pub(crate) struct Gate {
    limit: watch::Receiver<Control>,
    rules: watch::Receiver<Rules>,
    /// What the viewer wants to use.
    mode: Control,
}

impl Gate {
    pub fn new(limit: watch::Receiver<Control>, rules: watch::Receiver<Rules>) -> Self {
        Self {
            limit,
            rules,
            mode: Control::ALL,
        }
    }

    pub fn set_mode(&mut self, mode: Control) {
        self.mode = mode;
    }

    /// What the owner allows.
    pub fn limit(&self) -> Control {
        *self.limit.borrow()
    }

    pub fn shares_sound(&self) -> bool {
        self.rules.borrow().shares_sound
    }

    pub fn wanted(&self) -> Control {
        self.limit().and(self.mode)
    }

    /// What nobody at the host needs. `used` is when the mouse there was last moved.
    pub fn left_over(&self, used: Option<Instant>, now: Instant) -> Control {
        let rules = *self.rules.borrow();
        let is_used = used.is_some_and(|used| now.saturating_duration_since(used) < REST);
        match rules.is_host_first && is_used {
            true => Control {
                mouse: false,
                keyboard: !rules.pauses_keyboard,
            },
            false => Control::ALL,
        }
    }

    pub fn open(&self, used: Option<Instant>, now: Instant) -> Control {
        self.wanted().and(self.left_over(used, now))
    }
}

/// Whether this input needs no more than what is open.
pub(crate) fn lets_through(open: Control, input: &Input) -> bool {
    match input {
        Input::Move { .. } | Input::MoveBy { .. } | Input::Button { .. } | Input::Scroll { .. } => open.mouse,
        Input::Key { .. } => open.keyboard,
        // These press nothing that wasn't let through before.
        Input::ReleaseAll | Input::StillHeld | Input::Unknown => true,
    }
}

/// What was open and isn't any more.
pub(crate) fn closed(before: Control, now: Control) -> Control {
    Control {
        mouse: before.mouse && !now.mouse,
        keyboard: before.keyboard && !now.keyboard,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everybody_has_a_say() {
        let mouse = Control {
            mouse: true,
            keyboard: false,
        };
        let (limiting, limit) = watch::channel(Control::ALL);
        let (ruling, rules) = watch::channel(Rules::default());
        let mut gate = Gate::new(limit, rules);
        let now = Instant::now();
        assert_eq!(gate.open(None, now), Control::ALL);
        gate.set_mode(mouse);
        assert_eq!(gate.open(None, now), mouse);
        limiting.send_replace(Control::NOTHING);
        assert_eq!(gate.open(None, now), Control::NOTHING);
        // Wanting more doesn't help.
        gate.set_mode(Control::ALL);
        assert_eq!(gate.open(None, now), Control::NOTHING);

        limiting.send_replace(Control::ALL);
        let keyboard = Control {
            mouse: false,
            keyboard: true,
        };
        assert_eq!(gate.open(Some(now), now), keyboard);
        assert_eq!(gate.open(Some(now), now + REST), Control::ALL);
        ruling.send_modify(|rules| rules.pauses_keyboard = true);
        assert_eq!(gate.open(Some(now), now), Control::NOTHING);
        ruling.send_modify(|rules| rules.is_host_first = false);
        assert_eq!(gate.open(Some(now), now), Control::ALL);
    }
}
