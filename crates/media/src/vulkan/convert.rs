//! Scales a picture and turns it into what the encoder needs, with a shader.

use anyhow::Result;
use ash::vk;

use super::gpu::Gpu;
use super::memory::{Buffer, Image, change_layout, layers, whole};
use super::program::Program;
use crate::{Area, Changes};

/// How many pixels one group of the shader covers.
const GROUP: (u32, u32) = (32, 16);

static SHADER: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/to_nv12.spv"));

pub struct Converter {
    gpu: Gpu,
    /// In whole blocks.
    size: vk::Extent2D,
    /// The part of it that people get to see.
    shown: vk::Extent2D,
    program: Program,
    sampler: vk::Sampler,
    planes: Buffer,
    numbers: Buffer,
}

impl Converter {
    pub fn new(gpu: &Gpu, size: vk::Extent2D, shown: vk::Extent2D) -> Result<Self> {
        let pixels = u64::from(size.width) * u64::from(size.height);
        let planes = Buffer::on_card(
            gpu,
            pixels * 3 / 2,
            vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::TRANSFER_SRC,
        )?;
        // Shaders want these to be multiples of 16 bytes.
        let numbers = Buffer::new(gpu, 32, vk::BufferUsageFlags::UNIFORM_BUFFER, None)?;
        let kinds = [
            vk::DescriptorType::SAMPLED_IMAGE,
            vk::DescriptorType::SAMPLER,
            vk::DescriptorType::STORAGE_BUFFER,
            vk::DescriptorType::UNIFORM_BUFFER,
        ];
        let program = Program::new(gpu, SHADER, &kinds)?;
        let settings = vk::SamplerCreateInfo::default()
            .mag_filter(vk::Filter::LINEAR)
            .min_filter(vk::Filter::LINEAR)
            .address_mode_u(vk::SamplerAddressMode::CLAMP_TO_EDGE)
            .address_mode_v(vk::SamplerAddressMode::CLAMP_TO_EDGE);
        let sampler = unsafe { gpu.device.create_sampler(&settings, None)? };
        program.use_sampler(1, sampler);
        program.use_buffer(2, &planes);
        program.use_buffer(3, &numbers);
        Ok(Self {
            gpu: gpu.clone(),
            size,
            shown,
            program,
            sampler,
            planes,
            numbers,
        })
    }

    /// Writes the commands that bring the changed parts of `to` up to date. `is_new` means it holds nothing yet.
    /// `to` ends up in the layout the encoder reads. Earlier work must be finished.
    pub fn record(&self, commands: vk::CommandBuffer, from: &Image, to: &Image, changes: &Changes, is_new: bool) {
        let vk::Extent2D { width, height } = self.size;
        let parts = match is_new {
            true => vec![Area::whole(width, height)],
            false => self.parts(from, changes),
        };
        self.draw(commands, from, &parts);
        self.copy(commands, to, &parts, is_new);
    }

    /// Fills `planes`.
    fn draw(&self, commands: vk::CommandBuffer, from: &Image, parts: &[Area]) {
        let device = &self.gpu.device;
        let vk::Extent2D { width, height } = self.size;
        let white = from.white.unwrap_or(0.).to_bits();
        let numbers = [width, height, from.turns, self.shown.width, self.shown.height, white];
        self.numbers.write(&numbers.map(u32::to_ne_bytes).concat());
        self.program.use_picture(0, from);
        self.program.start(commands);
        unsafe {
            for Area {
                left,
                top,
                right,
                bottom,
            } in parts
            {
                let (x, y) = (left / GROUP.0, top / GROUP.1);
                let (across, down) = (right.div_ceil(GROUP.0) - x, bottom.div_ceil(GROUP.1) - y);
                device.cmd_dispatch_base(commands, x, y, 0, across, down, 1);
            }
            let written = [vk::MemoryBarrier2::default()
                .src_stage_mask(vk::PipelineStageFlags2::COMPUTE_SHADER)
                .src_access_mask(vk::AccessFlags2::SHADER_STORAGE_WRITE)
                .dst_stage_mask(vk::PipelineStageFlags2::COPY)
                .dst_access_mask(vk::AccessFlags2::TRANSFER_READ)];
            device.cmd_pipeline_barrier2(commands, &vk::DependencyInfo::default().memory_barriers(&written));
        }
    }

    fn copy(&self, commands: vk::CommandBuffer, to: &Image, parts: &[Area], is_new: bool) {
        let device = &self.gpu.device;
        let vk::Extent2D { width, height } = self.size;
        unsafe {
            let target = vk::ImageLayout::TRANSFER_DST_OPTIMAL;
            let encoder = vk::ImageLayout::VIDEO_ENCODE_SRC_KHR;
            // An undefined layout would forget the parts that stay the same.
            let before = if is_new { vk::ImageLayout::UNDEFINED } else { encoder };
            change_layout(device, commands, to.handle, whole(0, 1), before, target);
            let pixels = u64::from(width) * u64::from(height);
            let copies: Vec<_> = parts
                .iter()
                .flat_map(|part| {
                    let plane = |start, aspect, step: u32| {
                        let (x, y) = (part.left / step, part.top / step);
                        vk::BufferImageCopy::default()
                            // Both planes have as many bytes in a row as the picture has pixels.
                            .buffer_offset(start + u64::from(y) * u64::from(width) + u64::from(part.left))
                            .buffer_row_length(width / step)
                            .image_subresource(layers(aspect))
                            .image_offset(vk::Offset3D {
                                x: x as i32,
                                y: y as i32,
                                z: 0,
                            })
                            .image_extent(vk::Extent3D {
                                width: (part.right - part.left) / step,
                                height: (part.bottom - part.top) / step,
                                depth: 1,
                            })
                    };
                    [
                        plane(0, vk::ImageAspectFlags::PLANE_0, 1),
                        plane(pixels, vk::ImageAspectFlags::PLANE_1, 2),
                    ]
                })
                .collect();
            device.cmd_copy_buffer_to_image(commands, self.planes.handle, to.handle, target, &copies);
            change_layout(device, commands, to.handle, whole(0, 1), target, encoder);
        }
    }
}

impl Converter {
    #[cfg(test)]
    pub fn record_planes(&self, commands: vk::CommandBuffer, from: &Image, to: &Buffer) {
        self.draw(commands, from, &[Area::whole(self.size.width, self.size.height)]);
        let copy = [vk::BufferCopy::default().size(to.size)];
        unsafe {
            self.gpu
                .device
                .cmd_copy_buffer(commands, self.planes.handle, to.handle, &copy);
        }
    }

    /// The changed areas in the target, widened to whole groups.
    fn parts(&self, from: &Image, changes: &Changes) -> Vec<Area> {
        let vk::Extent2D { width, height } = self.size;
        if from.turns != 0 {
            return vec![Area::whole(width, height)];
        }
        let is_scaled = from.size != self.shown;
        let mut parts = Changes::default();
        for area in changes.areas() {
            let place = |at: u32, from: u32, to: u32, up: bool| {
                // The filling repeats the edge.
                if up && at >= from {
                    return u32::MAX / 2;
                }
                let at = u64::from(at) * u64::from(to);
                let from = u64::from(from.max(1));
                let at = if up { at.div_ceil(from) } else { at / from } as u32;
                // When scaling, neighbors mix.
                match (is_scaled, up) {
                    (false, _) => at,
                    (true, true) => at + 2,
                    (true, false) => at.saturating_sub(2),
                }
            };
            parts.add(Area {
                left: place(area.left, from.size.width, self.shown.width, false) / GROUP.0 * GROUP.0,
                top: place(area.top, from.size.height, self.shown.height, false) / GROUP.1 * GROUP.1,
                right: place(area.right, from.size.width, self.shown.width, true)
                    .next_multiple_of(GROUP.0)
                    .min(width),
                bottom: place(area.bottom, from.size.height, self.shown.height, true)
                    .next_multiple_of(GROUP.1)
                    .min(height),
            });
        }
        parts.areas().to_vec()
    }
}

impl Drop for Converter {
    fn drop(&mut self) {
        let device = &self.gpu.device;
        unsafe {
            let _ = device.device_wait_idle();
            device.destroy_sampler(self.sampler, None);
        }
    }
}
