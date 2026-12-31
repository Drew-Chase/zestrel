//! Sends the keyboard to another computer.

#[cfg_attr(windows, path = "windows.rs")]
#[cfg_attr(target_os = "linux", path = "linux.rs")]
mod system;

pub use system::Grab;
#[cfg(windows)]
pub use system::letter;
