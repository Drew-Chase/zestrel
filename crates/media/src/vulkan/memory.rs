//! Pictures and buffers on the graphics card, each with memory of its own.

use anyhow::{Context, Result};
use ash::vk;

use super::NV12;
use super::gpu::{Gpu, check};

pub struct Image {
    gpu: Gpu,
    pub(super) handle: vk::Image,
    pub(super) memory: vk::DeviceMemory,
    /// One for each layer.
    pub(super) views: Vec<vk::ImageView>,
    /// Brightness and color of each layer, if shaders may read this video.
    pub(super) planes: Vec<[vk::ImageView; 2]>,
    pub(super) size: vk::Extent2D,
    /// How many quarters it has to be turned clockwise.
    pub(super) turns: u32,
    /// How bright ordinary white is, if this picture counts light like HDR monitors do.
    pub(super) white: Option<f32>,
    /// Who draws into it, if that is another program.
    #[cfg(any(target_os = "linux", test))]
    pub(super) owner: u32,
}

// Only a handle. Whoever records work with it keeps the order.
unsafe impl Send for Image {}

unsafe fn allocate(
    gpu: &Gpu,
    needs: vk::MemoryRequirements,
    wanted: vk::MemoryPropertyFlags,
) -> Result<vk::DeviceMemory> {
    unsafe { allocate_with(gpu, needs, wanted, vk::MemoryAllocateInfo::default()) }
}

/// `request` says what else is special about this memory.
pub(super) unsafe fn allocate_with(
    gpu: &Gpu,
    needs: vk::MemoryRequirements,
    wanted: vk::MemoryPropertyFlags,
    request: vk::MemoryAllocateInfo,
) -> Result<vk::DeviceMemory> {
    let kinds = gpu.memory.memory_types_as_slice();
    let kind = (0..kinds.len())
        .find(|index| needs.memory_type_bits & 1 << index != 0 && kinds[*index].property_flags.contains(wanted))
        .context("the graphics card has no fitting memory")?;
    let request = request.allocation_size(needs.size).memory_type_index(kind as u32);
    Ok(unsafe { gpu.device.allocate_memory(&request, None)? })
}

/// Gives a video session the memory it asks for. Whoever destroys the session has to free it.
pub(super) unsafe fn bind_session_memory(gpu: &Gpu, session: vk::VideoSessionKHR) -> Result<Vec<vk::DeviceMemory>> {
    let (device, video) = (gpu.device.handle(), gpu.video.fp());
    unsafe {
        let mut count = 0;
        let ask = video.get_video_session_memory_requirements_khr;
        check(ask(device, session, &mut count, std::ptr::null_mut()))?;
        let mut needs = vec![vk::VideoSessionMemoryRequirementsKHR::default(); count as usize];
        check(ask(device, session, &mut count, needs.as_mut_ptr()))?;
        let mut memories = Vec::new();
        let mut binds = Vec::new();
        for need in &needs {
            let memory = allocate(gpu, need.memory_requirements, vk::MemoryPropertyFlags::empty())?;
            memories.push(memory);
            binds.push(
                vk::BindVideoSessionMemoryInfoKHR::default()
                    .memory_bind_index(need.memory_bind_index)
                    .memory(memory)
                    .memory_size(need.memory_requirements.size),
            );
        }
        check((video.bind_video_session_memory_khr)(
            device,
            session,
            binds.len() as u32,
            binds.as_ptr(),
        ))?;
        Ok(memories)
    }
}

impl Image {
    pub(super) fn new(gpu: &Gpu, settings: vk::ImageCreateInfo) -> Result<Self> {
        Self::with_memory(gpu, settings, |needs, _| unsafe {
            allocate(gpu, needs, vk::MemoryPropertyFlags::DEVICE_LOCAL)
        })
    }

    pub(super) fn with_memory(
        gpu: &Gpu,
        settings: vk::ImageCreateInfo,
        memory: impl FnOnce(vk::MemoryRequirements, vk::Image) -> Result<vk::DeviceMemory>,
    ) -> Result<Self> {
        let families = gpu.families();
        // Used by the shaders and the encoder, without handing it over each time.
        let settings = match families.len() {
            1 => settings,
            _ => settings
                .sharing_mode(vk::SharingMode::CONCURRENT)
                .queue_family_indices(&families),
        };
        let settings = settings
            .image_type(vk::ImageType::TYPE_2D)
            .mip_levels(1)
            .samples(vk::SampleCountFlags::TYPE_1);
        unsafe {
            let mut image = Self {
                handle: gpu.device.create_image(&settings, None)?,
                gpu: gpu.clone(),
                memory: vk::DeviceMemory::null(),
                views: Vec::new(),
                planes: Vec::new(),
                size: vk::Extent2D {
                    width: settings.extent.width,
                    height: settings.extent.height,
                },
                turns: 0,
                white: None,
                #[cfg(any(target_os = "linux", test))]
                owner: vk::QUEUE_FAMILY_IGNORED,
            };
            let needs = gpu.device.get_image_memory_requirements(image.handle);
            image.memory = memory(needs, image.handle)?;
            gpu.device.bind_image_memory(image.handle, image.memory, 0)?;
            let sampled = vk::ImageUsageFlags::SAMPLED;
            let is_video = settings.format == NV12;
            let view = |layer, format, aspect, usage| {
                let mut only = vk::ImageViewUsageCreateInfo::default().usage(usage);
                let view = vk::ImageViewCreateInfo::default()
                    .image(image.handle)
                    .view_type(vk::ImageViewType::TYPE_2D)
                    .format(format)
                    .subresource_range(vk::ImageSubresourceRange {
                        aspect_mask: aspect,
                        ..whole(layer, 1)
                    })
                    .push_next(&mut only);
                gpu.device.create_image_view(&view, None)
            };
            let (mut views, mut planes) = (Vec::new(), Vec::new());
            for layer in 0..settings.array_layers {
                // Shaders read both planes of a video on their own.
                let usage = if is_video {
                    settings.usage & !sampled
                } else {
                    settings.usage
                };
                views.push(view(layer, settings.format, vk::ImageAspectFlags::COLOR, usage)?);
                if is_video && settings.usage.contains(sampled) {
                    let (brightness, color) = (vk::ImageAspectFlags::PLANE_0, vk::ImageAspectFlags::PLANE_1);
                    planes.push([
                        view(layer, vk::Format::R8_UNORM, brightness, sampled)?,
                        view(layer, vk::Format::R8G8_UNORM, color, sampled)?,
                    ]);
                }
            }
            (image.views, image.planes) = (views, planes);
            Ok(image)
        }
    }

    /// Uses a texture that Direct3D shares, without copying it. The picture shows whatever Direct3D last drew there.
    /// It has 16 bits per color if `white` is set.
    #[cfg(windows)]
    pub(crate) fn from_direct3d(
        gpu: &Gpu,
        handle: isize,
        (width, height): (u32, u32),
        turns: u32,
        white: Option<f32>,
    ) -> Result<Self> {
        let format = match white {
            Some(_) => vk::Format::R16G16B16A16_SFLOAT,
            None => vk::Format::B8G8R8A8_UNORM,
        };
        let kind = vk::ExternalMemoryHandleTypeFlags::D3D11_TEXTURE_KMT;
        let mut shared = vk::ExternalMemoryImageCreateInfo::default().handle_types(kind);
        let settings = vk::ImageCreateInfo::default()
            .format(format)
            .extent(vk::Extent3D {
                width,
                height,
                depth: 1,
            })
            .array_layers(1)
            .usage(vk::ImageUsageFlags::SAMPLED)
            .push_next(&mut shared);
        let mut image = Self::with_memory(gpu, settings, |needs, image| unsafe {
            let mut import = vk::ImportMemoryWin32HandleInfoKHR::default()
                .handle_type(kind)
                .handle(handle);
            let mut only = vk::MemoryDedicatedAllocateInfo::default().image(image);
            let request = vk::MemoryAllocateInfo::default()
                .push_next(&mut import)
                .push_next(&mut only);
            allocate_with(gpu, needs, vk::MemoryPropertyFlags::DEVICE_LOCAL, request)
        })?;
        (image.turns, image.white) = (turns, white);
        // Before anything is drawn, because this may forget the contents.
        image.prepare(|_, _| {})?;
        Ok(image)
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn turn(&mut self, turns: u32) {
        self.turns = turns;
    }

    /// Makes the picture readable for shaders, and does some first work.
    pub(super) fn prepare(&self, work: impl FnOnce(&ash::Device, vk::CommandBuffer)) -> Result<()> {
        let commands = Commands::new(&self.gpu, self.gpu.compute.family)?;
        commands.record(|device, commands| unsafe {
            let (from, to) = (vk::ImageLayout::UNDEFINED, vk::ImageLayout::GENERAL);
            change_layout(device, commands, self.handle, whole(0, 1), from, to);
            work(device, commands);
        })?;
        let list = [vk::CommandBufferSubmitInfo::default().command_buffer(commands.buffer)];
        let work = vk::SubmitInfo2::default().command_buffer_infos(&list);
        self.gpu.submit(&self.gpu.compute, &work, commands.done)?;
        commands.wait()
    }

    /// A picture to encode, in blue, green, red and opacity.
    pub fn from_pixels(gpu: &Gpu, width: u32, height: u32, pixels: &[u8]) -> Result<Self> {
        anyhow::ensure!(
            pixels.len() == width as usize * height as usize * 4,
            "the picture has the wrong size"
        );
        let image = Self::new(
            gpu,
            vk::ImageCreateInfo::default()
                .format(vk::Format::B8G8R8A8_UNORM)
                .extent(vk::Extent3D {
                    width,
                    height,
                    depth: 1,
                })
                .array_layers(1)
                .usage(vk::ImageUsageFlags::SAMPLED | vk::ImageUsageFlags::TRANSFER_DST),
        )?;
        let source = Buffer::new(gpu, pixels.len() as u64, vk::BufferUsageFlags::TRANSFER_SRC, None)?;
        source.write(pixels);
        image.prepare(|device, commands| unsafe {
            let copy = vk::BufferImageCopy::default()
                .image_subresource(layers(vk::ImageAspectFlags::COLOR))
                .image_extent(vk::Extent3D {
                    width,
                    height,
                    depth: 1,
                });
            device.cmd_copy_buffer_to_image(commands, source.handle, image.handle, vk::ImageLayout::GENERAL, &[copy]);
        })?;
        Ok(image)
    }
}

impl Drop for Image {
    fn drop(&mut self) {
        unsafe {
            for view in self.views.iter().chain(self.planes.iter().flatten()) {
                self.gpu.device.destroy_image_view(*view, None);
            }
            self.gpu.device.destroy_image(self.handle, None);
            self.gpu.device.free_memory(self.memory, None);
        }
    }
}

/// The program can read and write its contents too, unless it's only on the card.
pub(super) struct Buffer {
    gpu: Gpu,
    pub handle: vk::Buffer,
    memory: vk::DeviceMemory,
    start: *mut u8,
    pub size: u64,
}

// The pointer stays valid as long as the buffer, on every thread.
unsafe impl Send for Buffer {}

impl Buffer {
    pub fn new(
        gpu: &Gpu,
        size: u64,
        usage: vk::BufferUsageFlags,
        profiles: Option<&mut vk::VideoProfileListInfoKHR>,
    ) -> Result<Self> {
        let mut settings = vk::BufferCreateInfo::default().size(size).usage(usage);
        if let Some(profiles) = profiles {
            settings = settings.push_next(profiles);
        }
        unsafe {
            let mut buffer = Self {
                handle: gpu.device.create_buffer(&settings, None)?,
                gpu: gpu.clone(),
                memory: vk::DeviceMemory::null(),
                start: std::ptr::null_mut(),
                size,
            };
            let needs = gpu.device.get_buffer_memory_requirements(buffer.handle);
            let visible = vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT;
            // Reading from other kinds of memory is very slow.
            buffer.memory = allocate(gpu, needs, visible | vk::MemoryPropertyFlags::HOST_CACHED)
                .or_else(|_| allocate(gpu, needs, visible))?;
            gpu.device.bind_buffer_memory(buffer.handle, buffer.memory, 0)?;
            buffer.start = gpu
                .device
                .map_memory(buffer.memory, 0, size, vk::MemoryMapFlags::empty())?
                .cast();
            Ok(buffer)
        }
    }

    /// Faster for shaders, but the program can't reach it.
    pub fn on_card(gpu: &Gpu, size: u64, usage: vk::BufferUsageFlags) -> Result<Self> {
        let settings = vk::BufferCreateInfo::default().size(size).usage(usage);
        unsafe {
            let mut buffer = Self {
                handle: gpu.device.create_buffer(&settings, None)?,
                gpu: gpu.clone(),
                memory: vk::DeviceMemory::null(),
                start: std::ptr::null_mut(),
                size,
            };
            let needs = gpu.device.get_buffer_memory_requirements(buffer.handle);
            buffer.memory = allocate(gpu, needs, vk::MemoryPropertyFlags::DEVICE_LOCAL)?;
            gpu.device.bind_buffer_memory(buffer.handle, buffer.memory, 0)?;
            Ok(buffer)
        }
    }

    pub fn write(&self, data: &[u8]) {
        assert!(data.len() as u64 <= self.size && !self.start.is_null());
        unsafe { std::ptr::copy_nonoverlapping(data.as_ptr(), self.start, data.len()) };
    }

    pub fn write_at(&self, at: usize, data: &[u8]) -> Result<()> {
        let end = at.checked_add(data.len()).context("too much data")?;
        anyhow::ensure!(end as u64 <= self.size && !self.start.is_null(), "too much data");
        unsafe { std::ptr::copy_nonoverlapping(data.as_ptr(), self.start.add(at), data.len()) };
        Ok(())
    }

    /// Only after the graphics card finished writing.
    pub fn read(&self, from: usize, length: usize) -> Option<&[u8]> {
        let end = from.checked_add(length)?;
        (end as u64 <= self.size && !self.start.is_null())
            .then(|| unsafe { std::slice::from_raw_parts(self.start.add(from), length) })
    }
}

impl Drop for Buffer {
    fn drop(&mut self) {
        unsafe {
            self.gpu.device.destroy_buffer(self.handle, None);
            self.gpu.device.free_memory(self.memory, None);
        }
    }
}

/// A list of work for the graphics card that is written anew for each picture.
pub(super) struct Commands {
    gpu: Gpu,
    pool: vk::CommandPool,
    pub buffer: vk::CommandBuffer,
    pub done: vk::Fence,
}

const PATIENCE_NANOSECONDS: u64 = 1_000_000_000;

impl Commands {
    pub fn new(gpu: &Gpu, family: u32) -> Result<Self> {
        unsafe {
            let settings = vk::CommandPoolCreateInfo::default().queue_family_index(family);
            let mut commands = Self {
                pool: gpu.device.create_command_pool(&settings, None)?,
                gpu: gpu.clone(),
                buffer: vk::CommandBuffer::null(),
                done: vk::Fence::null(),
            };
            let settings = vk::CommandBufferAllocateInfo::default()
                .command_pool(commands.pool)
                .command_buffer_count(1);
            commands.buffer = gpu.device.allocate_command_buffers(&settings)?[0];
            commands.done = gpu.device.create_fence(&vk::FenceCreateInfo::default(), None)?;
            Ok(commands)
        }
    }

    /// The earlier work must be finished.
    pub fn record(&self, write: impl FnOnce(&ash::Device, vk::CommandBuffer)) -> Result<()> {
        let device = &self.gpu.device;
        unsafe {
            device.reset_command_pool(self.pool, vk::CommandPoolResetFlags::empty())?;
            let once = vk::CommandBufferBeginInfo::default().flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT);
            device.begin_command_buffer(self.buffer, &once)?;
            write(device, self.buffer);
            Ok(device.end_command_buffer(self.buffer)?)
        }
    }

    pub fn wait(&self) -> Result<()> {
        unsafe {
            let fences = [self.done];
            self.gpu
                .device
                .wait_for_fences(&fences, true, PATIENCE_NANOSECONDS)
                .context("the graphics card doesn't answer")?;
            Ok(self.gpu.device.reset_fences(&fences)?)
        }
    }
}

impl Drop for Commands {
    fn drop(&mut self) {
        unsafe {
            // After an error the card may still be busy with this work.
            let _ = self.gpu.device.device_wait_idle();
            self.gpu.device.destroy_fence(self.done, None);
            self.gpu.device.destroy_command_pool(self.pool, None);
        }
    }
}

pub(super) fn whole(first: u32, count: u32) -> vk::ImageSubresourceRange {
    vk::ImageSubresourceRange {
        aspect_mask: vk::ImageAspectFlags::COLOR,
        base_mip_level: 0,
        level_count: 1,
        base_array_layer: first,
        layer_count: count,
    }
}

pub(super) fn layers(aspect: vk::ImageAspectFlags) -> vk::ImageSubresourceLayers {
    vk::ImageSubresourceLayers {
        aspect_mask: aspect,
        mip_level: 0,
        base_array_layer: 0,
        layer_count: 1,
    }
}

/// Waits for everything before, and lets everything after see the result.
pub(super) unsafe fn change_layout(
    device: &ash::Device,
    commands: vk::CommandBuffer,
    image: vk::Image,
    range: vk::ImageSubresourceRange,
    from: vk::ImageLayout,
    to: vk::ImageLayout,
) {
    let all = vk::PipelineStageFlags2::ALL_COMMANDS;
    let access = vk::AccessFlags2::MEMORY_READ | vk::AccessFlags2::MEMORY_WRITE;
    let barrier = [vk::ImageMemoryBarrier2::default()
        .src_stage_mask(all)
        .src_access_mask(vk::AccessFlags2::MEMORY_WRITE)
        .dst_stage_mask(all)
        .dst_access_mask(access)
        .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
        .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
        .image(image)
        .subresource_range(range)
        .old_layout(from)
        .new_layout(to)];
    unsafe { device.cmd_pipeline_barrier2(commands, &vk::DependencyInfo::default().image_memory_barriers(&barrier)) };
}
