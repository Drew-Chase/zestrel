//! A session between two computers: one shows its screen and takes input, the other watches and controls it.

#[cfg(windows)]
mod computer;
mod guests;
mod host;
pub mod keys;
mod viewer;

#[cfg(windows)]
pub use computer::{INJECTED, ThisComputer};
pub use guests::Guest;
pub use host::{Desk, Host, Stage, Wish};
pub use viewer::{Ended, Event, Hands, Show, Visit};
