//! Only what Vulkan can't do: reading the screen.

mod capture;
mod gpu;

pub use capture::{Capture, CapturedPointer, Change, Display, PointerShape, displays};
