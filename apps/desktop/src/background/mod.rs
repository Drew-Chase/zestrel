//! Being there without a window, so others can connect: one running copy, an icon beside the clock, and starting
//! when the user signs in to the computer. Macs can't be controlled yet, so there the app ends with its windows.

#[cfg_attr(windows, path = "windows.rs")]
#[cfg_attr(target_os = "linux", path = "linux.rs")]
mod system;

pub use system::{Claim, Presence, claim, may_start, restart_service, start_with_system};

/// Tells a start by the system from one by the user.
pub const QUIETLY: &str = "--background";
/// Followed by the process that has to end first, because only one copy may run.
pub const AFTER: &str = "--after";

/// From the icon, or from a copy that was started later.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Request {
    Open,
    /// Ends the sessions of others with this computer.
    Dismiss,
    Quit,
}

pub fn wait_for_predecessor() {
    let mut arguments = std::env::args().skip_while(|argument| argument != AFTER).skip(1);
    if let Some(process) = arguments.next().and_then(|process| process.parse().ok()) {
        system::wait_for(process);
    }
}

pub fn was_started_quietly() -> bool {
    std::env::args().any(|argument| argument == QUIETLY)
}
