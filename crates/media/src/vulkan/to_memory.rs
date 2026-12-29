//! Draws decoded pictures into ordinary memory, for windows that only take those.

use anyhow::{Context, Result};
use ash::vk;

use super::decode::Picture;
use super::gpu::Gpu;
use super::memory::{Buffer, Commands, Image, layers};
use super::present::Painter;

const FORMAT: vk::Format = vk::Format::B8G8R8A8_UNORM;

/// Slower than a [`Presenter`](super::Presenter), because each picture leaves the graphics card.
pub struct ToMemory {
    gpu: Gpu,
    painter: Painter,
    commands: Commands,
    /// Made anew when the video's size changes.
    target: Option<(Image, Buffer)>,
}

impl ToMemory {
    pub fn new(gpu: &Gpu) -> Result<Self> {
        Ok(Self {
            painter: Painter::new(gpu, FORMAT)?,
            commands: Commands::new(gpu, gpu.compute.family)?,
            gpu: gpu.clone(),
            target: None,
        })
    }

    /// Returns blue, green, red and opacity of each pixel.
    pub fn paint(&mut self, picture: &Picture) -> Result<&[u8]> {
        let size = picture.shown;
        let length = size.width as usize * size.height as usize * 4;
        if self.target.as_ref().is_none_or(|(image, _)| image.size != size) {
            let settings = vk::ImageCreateInfo::default()
                .format(FORMAT)
                .extent(size.into())
                .array_layers(1)
                .usage(vk::ImageUsageFlags::COLOR_ATTACHMENT | vk::ImageUsageFlags::TRANSFER_SRC);
            let image = Image::new(&self.gpu, settings)?;
            let pixels = Buffer::new(&self.gpu, length as u64, vk::BufferUsageFlags::TRANSFER_DST, None)?;
            self.target = Some((image, pixels));
        }
        let (image, pixels) = self.target.as_ref().context("there is nothing to draw on")?;
        self.commands.record(|device, commands| {
            let source = vk::ImageLayout::TRANSFER_SRC_OPTIMAL;
            let target = (image.handle, image.views[0], size);
            self.painter.record(commands, picture, target, source);
            let copy = [vk::BufferImageCopy::default()
                .image_subresource(layers(vk::ImageAspectFlags::COLOR))
                .image_extent(size.into())];
            unsafe { device.cmd_copy_image_to_buffer(commands, image.handle, source, pixels.handle, &copy) };
        })?;
        let list = [vk::CommandBufferSubmitInfo::default().command_buffer(self.commands.buffer)];
        let work = vk::SubmitInfo2::default().command_buffer_infos(&list);
        self.gpu.submit(&self.gpu.compute, &work, self.commands.done)?;
        self.commands.wait()?;
        pixels.read(0, length).context("the picture can't be read")
    }
}
