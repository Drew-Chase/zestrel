//! Finds out what changed between two pictures, with a shader.

use anyhow::{Context, Result};
use ash::vk;

use super::gpu::Gpu;
use super::memory::{Buffer, Commands, Image, whole};
use super::program::Program;
use crate::Changes;

/// How many pixels one group of the shader covers in both directions.
const GROUP: u32 = 8;
/// Must be the same as in the shader.
const TILE: u32 = 32;

static SHADER: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/differences.spv"));

pub(crate) struct Differences {
    gpu: Gpu,
    size: vk::Extent2D,
    program: Program,
    commands: Commands,
    /// One number for each tile, which isn't 0 if something in it changed.
    tiles: Buffer,
    /// A copy that the program can read. Shaders are slow at writing there.
    answer: Buffer,
}

impl Differences {
    pub fn new(gpu: &Gpu, (width, height): (u32, u32)) -> Result<Self> {
        let count = u64::from(width.div_ceil(TILE)) * u64::from(height.div_ceil(TILE));
        let usage = vk::BufferUsageFlags::STORAGE_BUFFER
            | vk::BufferUsageFlags::TRANSFER_DST
            | vk::BufferUsageFlags::TRANSFER_SRC;
        let tiles = Buffer::on_card(gpu, count * 4, usage)?;
        let kinds = [
            vk::DescriptorType::SAMPLED_IMAGE,
            vk::DescriptorType::SAMPLED_IMAGE,
            vk::DescriptorType::STORAGE_BUFFER,
        ];
        let program = Program::new(gpu, SHADER, &kinds)?;
        program.use_buffer(2, &tiles);
        Ok(Self {
            gpu: gpu.clone(),
            size: vk::Extent2D { width, height },
            program,
            commands: Commands::new(gpu, gpu.compute.family)?,
            tiles,
            answer: Buffer::new(gpu, count * 4, vk::BufferUsageFlags::TRANSFER_DST, None)?,
        })
    }

    /// Waits for the answer. Another program may have drawn `now`, and may draw into `before` afterwards.
    pub fn between(&mut self, before: &Image, now: &Image) -> Result<Changes> {
        let vk::Extent2D { width, height } = self.size;
        self.program.use_picture(0, before);
        self.program.use_picture(1, now);
        self.commands.record(|device, commands| unsafe {
            let compute = vk::PipelineStageFlags2::COMPUTE_SHADER;
            let copy = vk::PipelineStageFlags2::ALL_TRANSFER;
            let barrier = |from, wrote, to, reads| {
                let barrier = [vk::MemoryBarrier2::default()
                    .src_stage_mask(from)
                    .src_access_mask(wrote)
                    .dst_stage_mask(to)
                    .dst_access_mask(reads)];
                device.cmd_pipeline_barrier2(commands, &vk::DependencyInfo::default().memory_barriers(&barrier));
            };
            let shader_writes = vk::AccessFlags2::SHADER_STORAGE_READ | vk::AccessFlags2::SHADER_STORAGE_WRITE;
            hand_over(device, commands, now, now.owner, vk::QUEUE_FAMILY_IGNORED);
            device.cmd_fill_buffer(commands, self.tiles.handle, 0, vk::WHOLE_SIZE, 0);
            barrier(copy, vk::AccessFlags2::TRANSFER_WRITE, compute, shader_writes);
            self.program.start(commands);
            device.cmd_dispatch(commands, width.div_ceil(GROUP), height.div_ceil(GROUP), 1);
            barrier(compute, shader_writes, copy, vk::AccessFlags2::TRANSFER_READ);
            let all = [vk::BufferCopy::default().size(self.tiles.size)];
            device.cmd_copy_buffer(commands, self.tiles.handle, self.answer.handle, &all);
            let (host, reads) = (vk::PipelineStageFlags2::HOST, vk::AccessFlags2::HOST_READ);
            barrier(copy, vk::AccessFlags2::TRANSFER_WRITE, host, reads);
            hand_over(device, commands, before, vk::QUEUE_FAMILY_IGNORED, before.owner);
        })?;
        let list = [vk::CommandBufferSubmitInfo::default().command_buffer(self.commands.buffer)];
        let work = vk::SubmitInfo2::default().command_buffer_infos(&list);
        self.gpu.submit(&self.gpu.compute, &work, self.commands.done)?;
        self.commands.wait()?;
        let answer = self.answer.read(0, self.answer.size as usize).context("no answer")?;
        let tiles: Vec<bool> = answer.as_chunks::<4>().0.iter().map(|tile| *tile != [0; 4]).collect();
        Ok(Changes::from_tiles(&tiles, TILE, width, height))
    }
}

/// Takes a picture from another program, or gives it back.
unsafe fn hand_over(device: &ash::Device, commands: vk::CommandBuffer, image: &Image, from: u32, to: u32) {
    if from == to {
        return;
    }
    let all = vk::PipelineStageFlags2::ALL_COMMANDS;
    let access = vk::AccessFlags2::MEMORY_READ | vk::AccessFlags2::MEMORY_WRITE;
    let barrier = [vk::ImageMemoryBarrier2::default()
        .src_stage_mask(all)
        .src_access_mask(access)
        .dst_stage_mask(all)
        .dst_access_mask(access)
        .src_queue_family_index(from)
        .dst_queue_family_index(to)
        .image(image.handle)
        .subresource_range(whole(0, 1))
        .old_layout(vk::ImageLayout::GENERAL)
        .new_layout(vk::ImageLayout::GENERAL)];
    unsafe { device.cmd_pipeline_barrier2(commands, &vk::DependencyInfo::default().image_memory_barriers(&barrier)) };
}
