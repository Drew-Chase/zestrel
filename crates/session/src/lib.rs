//! A session between two computers: one shows its screen and takes input, the other watches and controls it.

#[cfg(any(windows, target_os = "linux"))]
mod computer;
mod gate;
mod guests;
#[cfg(any(windows, target_os = "linux"))]
mod held;
mod host;
pub mod keys;
#[cfg(windows)]
mod raw_mouse;
#[cfg(target_os = "linux")]
mod tracking;
mod viewer;

#[cfg(windows)]
pub use computer::INJECTED;
#[cfg(any(windows, target_os = "linux"))]
pub use computer::ThisComputer;
#[cfg(target_os = "linux")]
pub use computer::{NeedsPermission, Permission, ask_permission, forget_permission};
pub use gate::Rules;
pub use guests::Guest;
pub use host::{Desk, Ears, Host, Stage, Wish};
#[cfg(windows)]
pub use raw_mouse::{Motion, RawMouse};
pub use viewer::{Ended, Event, Hands, Info, Show, Visit};
