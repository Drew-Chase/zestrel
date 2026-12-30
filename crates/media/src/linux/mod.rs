//! Only what Vulkan can't do: reading the screen, here from a Wayland desktop.

mod capture;
mod outputs;

pub use capture::{CAPTURE_PROTOCOL, Capture, Change};
pub use outputs::{Display, displays};
