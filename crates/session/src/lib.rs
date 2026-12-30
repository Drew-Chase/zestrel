//! A session between two computers: one shows its screen and takes input, the other watches and controls it.

#[cfg(any(windows, target_os = "linux"))]
mod computer;
mod guests;
#[cfg(any(windows, target_os = "linux"))]
mod held;
mod host;
pub mod keys;
mod viewer;

#[cfg(windows)]
pub use computer::INJECTED;
#[cfg(any(windows, target_os = "linux"))]
pub use computer::ThisComputer;
pub use guests::Guest;
pub use host::{Desk, Host, Stage, Wish};
pub use viewer::{Ended, Event, Hands, Show, Visit};
