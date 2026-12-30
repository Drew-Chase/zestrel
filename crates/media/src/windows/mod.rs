//! Only what Vulkan can't do: reading the screen.

mod capture;
mod desktop;
mod gpu;

pub use capture::{Capture, CapturedPointer, Change, Display, PointerShape, displays};
pub use desktop::{desktop_in_front, follow_desktop, is_ordinary_desktop};
