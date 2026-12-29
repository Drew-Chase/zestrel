//! Talks to NVIDIA, AMD and Intel graphics cards directly, with the same code on Windows and Linux.

mod convert;
mod decode;
mod encode;
mod gpu;
mod h264;
mod memory;
mod present;
#[cfg(test)]
mod tests;
mod to_memory;

pub use decode::{Decoder, Picture};
pub use encode::Encoder;
pub use gpu::Gpu;
pub use memory::Image;
pub use present::Presenter;
pub use to_memory::ToMemory;

use ash::vk;

/// What encoders and decoders work with: brightness, then color at half the size.
const NV12: vk::Format = vk::Format::G8_B8R8_2PLANE_420_UNORM;
