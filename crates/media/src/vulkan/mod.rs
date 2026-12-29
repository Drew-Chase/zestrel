//! Talks to NVIDIA, AMD and Intel graphics cards directly, with the same code on Windows and Linux.

mod convert;
mod encode;
mod gpu;
mod memory;
#[cfg(test)]
mod tests;

pub use encode::Encoder;
pub use gpu::Gpu;
pub use memory::Image;

use ash::vk;

/// What encoders and decoders work with: brightness, then color at half the size.
const NV12: vk::Format = vk::Format::G8_B8R8_2PLANE_420_UNORM;
