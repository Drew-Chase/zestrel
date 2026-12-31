//! Talks to NVIDIA, AMD and Intel graphics cards directly, with the same code on Windows and Linux.

mod convert;
mod decode;
#[cfg(any(target_os = "linux", test))]
mod differences;
mod encode;
mod gpu;
mod h264;
mod memory;
mod present;
mod program;
#[cfg(target_os = "linux")]
mod share;
#[cfg(test)]
mod tests;
mod to_memory;

pub use decode::{Decoder, Picture};
#[cfg(target_os = "linux")]
pub(crate) use differences::Differences;
pub use encode::Encoder;
pub(crate) use gpu::Card;
pub use gpu::Gpu;
pub use memory::Image;
pub use present::Presenter;
#[cfg(target_os = "linux")]
pub(crate) use share::{Outside, SharedImage, format_of, readable};
pub use to_memory::ToMemory;

use ash::vk;

/// What encoders and decoders work with: brightness, then color at half the size.
const NV12: vk::Format = vk::Format::G8_B8R8_2PLANE_420_UNORM;
