//! Being there without a window, so others can connect: one running copy, an icon beside the clock, and starting
//! when the user signs in to the computer. Macs can't be controlled yet, so there the app ends with its windows.

#[cfg_attr(windows, path = "windows.rs")]
#[cfg_attr(target_os = "linux", path = "linux.rs")]
mod system;

pub use system::{Claim, Presence, claim, start_with_system};

/// Tells a start by the system from one by the user.
const QUIETLY: &str = "--background";

/// From the icon, or from a copy that was started later.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Request {
    Open,
    Quit,
}

pub fn was_started_quietly() -> bool {
    std::env::args().any(|argument| argument == QUIETLY)
}
