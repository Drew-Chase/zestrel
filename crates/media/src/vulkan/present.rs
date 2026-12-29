//! Draws decoded pictures, and shows them in a window of their own.

use anyhow::{Context, Result, bail};
use ash::{khr, vk};
use raw_window_handle::{RawDisplayHandle, RawWindowHandle};

use super::decode::Picture;
use super::gpu::Gpu;
use super::memory::{Buffer, Commands, change_layout, whole};
use crate::placed;

static SHADER: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/to_rgb.spv"));

/// Turns video into colors a monitor understands.
pub(super) struct Painter {
    gpu: Gpu,
    layout: vk::DescriptorSetLayout,
    pipeline_layout: vk::PipelineLayout,
    pipeline: vk::Pipeline,
    pool: vk::DescriptorPool,
    set: vk::DescriptorSet,
    sampler: vk::Sampler,
    shown: Buffer,
}

impl Painter {
    pub fn new(gpu: &Gpu, format: vk::Format) -> Result<Self> {
        // Shaders want these to be multiples of 16 bytes.
        let shown = Buffer::new(gpu, 16, vk::BufferUsageFlags::UNIFORM_BUFFER, None)?;
        let device = &gpu.device;
        let kinds = [
            vk::DescriptorType::SAMPLED_IMAGE,
            vk::DescriptorType::SAMPLED_IMAGE,
            vk::DescriptorType::SAMPLER,
            vk::DescriptorType::UNIFORM_BUFFER,
        ];
        unsafe {
            let bindings: Vec<_> = (0..)
                .zip(kinds)
                .map(|(binding, kind)| {
                    vk::DescriptorSetLayoutBinding::default()
                        .binding(binding)
                        .descriptor_type(kind)
                        .descriptor_count(1)
                        .stage_flags(vk::ShaderStageFlags::FRAGMENT)
                })
                .collect();
            let settings = vk::DescriptorSetLayoutCreateInfo::default().bindings(&bindings);
            let layout = device.create_descriptor_set_layout(&settings, None)?;
            let layouts = [layout];
            let settings = vk::PipelineLayoutCreateInfo::default().set_layouts(&layouts);
            let pipeline_layout = device.create_pipeline_layout(&settings, None)?;
            let pipeline = pipeline(device, pipeline_layout, format)?;
            let sizes = kinds.map(|kind| vk::DescriptorPoolSize::default().ty(kind).descriptor_count(1));
            let settings = vk::DescriptorPoolCreateInfo::default().max_sets(1).pool_sizes(&sizes);
            let pool = device.create_descriptor_pool(&settings, None)?;
            let settings = vk::DescriptorSetAllocateInfo::default()
                .descriptor_pool(pool)
                .set_layouts(&layouts);
            let set = device.allocate_descriptor_sets(&settings)?[0];
            let settings = vk::SamplerCreateInfo::default()
                .mag_filter(vk::Filter::LINEAR)
                .min_filter(vk::Filter::LINEAR)
                .address_mode_u(vk::SamplerAddressMode::CLAMP_TO_EDGE)
                .address_mode_v(vk::SamplerAddressMode::CLAMP_TO_EDGE);
            let sampler = device.create_sampler(&settings, None)?;
            let samplers = [vk::DescriptorImageInfo::default().sampler(sampler)];
            let numbers = [vk::DescriptorBufferInfo::default()
                .buffer(shown.handle)
                .range(vk::WHOLE_SIZE)];
            let write = |binding: u32| {
                vk::WriteDescriptorSet::default()
                    .dst_set(set)
                    .dst_binding(binding)
                    .descriptor_type(kinds[binding as usize])
            };
            device.update_descriptor_sets(&[write(2).image_info(&samplers), write(3).buffer_info(&numbers)], &[]);
            Ok(Self {
                gpu: gpu.clone(),
                layout,
                pipeline_layout,
                pipeline,
                pool,
                set,
                sampler,
                shown,
            })
        }
    }

    /// Writes the commands that draw a picture on black. `target` holds nothing before, and ends up in `layout`.
    /// Earlier work must be finished.
    pub fn record(
        &self,
        commands: vk::CommandBuffer,
        picture: &Picture,
        (target, view, size): (vk::Image, vk::ImageView, vk::Extent2D),
        layout: vk::ImageLayout,
    ) {
        let device = &self.gpu.device;
        let shown = [picture.shown.width as f32, picture.shown.height as f32, 0., 0.];
        self.shown.write(&shown.map(f32::to_ne_bytes).concat());
        let readable = vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL;
        let info = picture.image.planes[picture.layer as usize].map(|view| {
            [vk::DescriptorImageInfo::default()
                .image_view(view)
                .image_layout(readable)]
        });
        let writes = [0, 1].map(|binding| {
            vk::WriteDescriptorSet::default()
                .dst_set(self.set)
                .dst_binding(binding as u32)
                .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                .image_info(&info[binding])
        });
        let (left, top, width, height) = placed((picture.shown.width, picture.shown.height), (size.width, size.height));
        let viewport = vk::Viewport {
            x: left as f32,
            y: top as f32,
            width: width as f32,
            height: height as f32,
            min_depth: 0.,
            max_depth: 1.,
        };
        let scissor = vk::Rect2D {
            offset: vk::Offset2D {
                x: left as i32,
                y: top as i32,
            },
            extent: vk::Extent2D { width, height },
        };
        let drawing = vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL;
        let colors = [vk::RenderingAttachmentInfo::default()
            .image_view(view)
            .image_layout(drawing)
            .load_op(vk::AttachmentLoadOp::CLEAR)
            .store_op(vk::AttachmentStoreOp::STORE)
            .clear_value(vk::ClearValue {
                color: vk::ClearColorValue {
                    float32: [0., 0., 0., 1.],
                },
            })];
        let rendering = vk::RenderingInfo::default()
            .render_area(size.into())
            .layer_count(1)
            .color_attachments(&colors);
        let video = |from, to| unsafe {
            change_layout(
                device,
                commands,
                picture.image.handle,
                whole(picture.layer, 1),
                from,
                to,
            );
        };
        unsafe {
            device.update_descriptor_sets(&writes, &[]);
            video(picture.layout, readable);
            let undefined = vk::ImageLayout::UNDEFINED;
            change_layout(device, commands, target, whole(0, 1), undefined, drawing);
            device.cmd_begin_rendering(commands, &rendering);
            let graphics = vk::PipelineBindPoint::GRAPHICS;
            device.cmd_bind_pipeline(commands, graphics, self.pipeline);
            device.cmd_bind_descriptor_sets(commands, graphics, self.pipeline_layout, 0, &[self.set], &[]);
            device.cmd_set_viewport(commands, 0, &[viewport]);
            device.cmd_set_scissor(commands, 0, &[scissor]);
            device.cmd_draw(commands, 3, 1, 0, 0);
            device.cmd_end_rendering(commands);
            change_layout(device, commands, target, whole(0, 1), drawing, layout);
            video(readable, picture.layout);
        }
    }
}

unsafe fn pipeline(device: &ash::Device, layout: vk::PipelineLayout, format: vk::Format) -> Result<vk::Pipeline> {
    let code = ash::util::read_spv(&mut std::io::Cursor::new(SHADER))?;
    unsafe {
        let module = device.create_shader_module(&vk::ShaderModuleCreateInfo::default().code(&code), None)?;
        let stage = |stage, name| {
            vk::PipelineShaderStageCreateInfo::default()
                .stage(stage)
                .module(module)
                .name(name)
        };
        let stages = [
            stage(vk::ShaderStageFlags::VERTEX, c"corner"),
            stage(vk::ShaderStageFlags::FRAGMENT, c"pixel"),
        ];
        let input = vk::PipelineVertexInputStateCreateInfo::default();
        let triangles =
            vk::PipelineInputAssemblyStateCreateInfo::default().topology(vk::PrimitiveTopology::TRIANGLE_LIST);
        let viewport = vk::PipelineViewportStateCreateInfo::default()
            .viewport_count(1)
            .scissor_count(1);
        let raster = vk::PipelineRasterizationStateCreateInfo::default().line_width(1.);
        let samples =
            vk::PipelineMultisampleStateCreateInfo::default().rasterization_samples(vk::SampleCountFlags::TYPE_1);
        let all = [vk::PipelineColorBlendAttachmentState::default().color_write_mask(vk::ColorComponentFlags::RGBA)];
        let blend = vk::PipelineColorBlendStateCreateInfo::default().attachments(&all);
        let later = [vk::DynamicState::VIEWPORT, vk::DynamicState::SCISSOR];
        let later = vk::PipelineDynamicStateCreateInfo::default().dynamic_states(&later);
        let formats = [format];
        let mut rendering = vk::PipelineRenderingCreateInfo::default().color_attachment_formats(&formats);
        let settings = vk::GraphicsPipelineCreateInfo::default()
            .stages(&stages)
            .vertex_input_state(&input)
            .input_assembly_state(&triangles)
            .viewport_state(&viewport)
            .rasterization_state(&raster)
            .multisample_state(&samples)
            .color_blend_state(&blend)
            .dynamic_state(&later)
            .layout(layout)
            .push_next(&mut rendering);
        let pipelines = device.create_graphics_pipelines(vk::PipelineCache::null(), &[settings], None);
        device.destroy_shader_module(module, None);
        Ok(pipelines.map_err(|(_, error)| error)?[0])
    }
}

impl Drop for Painter {
    fn drop(&mut self) {
        let device = &self.gpu.device;
        unsafe {
            let _ = device.device_wait_idle();
            device.destroy_sampler(self.sampler, None);
            device.destroy_descriptor_pool(self.pool, None);
            device.destroy_pipeline(self.pipeline, None);
            device.destroy_pipeline_layout(self.pipeline_layout, None);
            device.destroy_descriptor_set_layout(self.layout, None);
        }
    }
}

/// Shows pictures in a window, without waiting for the monitor.
pub struct Presenter {
    gpu: Gpu,
    painter: Painter,
    commands: Commands,
    surfaces: khr::surface::Instance,
    surface: vk::SurfaceKHR,
    format: vk::SurfaceFormatKHR,
    mode: vk::PresentModeKHR,
    acquired: vk::Semaphore,
    swapchain: vk::SwapchainKHR,
    /// What the caller wanted. The system may have decided otherwise.
    asked: vk::Extent2D,
    size: vk::Extent2D,
    frames: Vec<Target>,
}

/// One of the pictures that take turns in the window.
struct Target {
    image: vk::Image,
    view: vk::ImageView,
    drawn: vk::Semaphore,
}

const PATIENCE_NANOSECONDS: u64 = 100_000_000;

impl Presenter {
    /// # Safety
    /// The window has to outlive the presenter.
    pub unsafe fn new(gpu: &Gpu, display: RawDisplayHandle, window: RawWindowHandle) -> Result<Self> {
        let surfaces = khr::surface::Instance::new(&gpu.entry, &gpu.instance);
        unsafe {
            let surface = ash_window::create_surface(&gpu.entry, &gpu.instance, display, window, None)?;
            let choice = choose(gpu, &surfaces, surface).inspect_err(|_| surfaces.destroy_surface(surface, None))?;
            let (format, mode) = choice;
            Ok(Self {
                painter: Painter::new(gpu, format.format)?,
                commands: Commands::new(gpu, gpu.compute.family)?,
                acquired: gpu.device.create_semaphore(&vk::SemaphoreCreateInfo::default(), None)?,
                gpu: gpu.clone(),
                surfaces,
                surface,
                format,
                mode,
                swapchain: vk::SwapchainKHR::null(),
                asked: vk::Extent2D::default(),
                size: vk::Extent2D::default(),
                frames: Vec::new(),
            })
        }
    }

    /// `window` is its size in pixels. Black bars fill what the picture leaves free.
    pub fn show(&mut self, picture: &Picture, window: (u32, u32)) -> Result<()> {
        let window = vk::Extent2D {
            width: window.0,
            height: window.1,
        };
        if window != self.asked || self.frames.is_empty() {
            self.resize(window)?;
        }
        if self.frames.is_empty() {
            // Minimized windows have no size.
            return Ok(());
        }
        if !self.try_show(picture)? {
            // The window changed in the meantime. The next picture fits again.
            self.release();
        }
        Ok(())
    }

    fn try_show(&self, picture: &Picture) -> Result<bool> {
        let swapchains = &self.gpu.swapchain;
        let none = vk::Fence::null();
        let next = unsafe { swapchains.acquire_next_image(self.swapchain, PATIENCE_NANOSECONDS, self.acquired, none) };
        let index = match next {
            Ok((index, _)) => index,
            Err(vk::Result::ERROR_OUT_OF_DATE_KHR) => return Ok(false),
            // The monitor may be off. This picture is late anyway.
            Err(vk::Result::TIMEOUT | vk::Result::NOT_READY) => return Ok(true),
            Err(error) => return Err(error.into()),
        };
        let frame = &self.frames[index as usize];
        self.commands.record(|_, commands| {
            let target = (frame.image, frame.view, self.size);
            self.painter
                .record(commands, picture, target, vk::ImageLayout::PRESENT_SRC_KHR);
        })?;
        let semaphore = |semaphore| {
            [vk::SemaphoreSubmitInfo::default()
                .semaphore(semaphore)
                .stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)]
        };
        let (acquired, drawn) = (semaphore(self.acquired), semaphore(frame.drawn));
        let list = [vk::CommandBufferSubmitInfo::default().command_buffer(self.commands.buffer)];
        let work = vk::SubmitInfo2::default()
            .wait_semaphore_infos(&acquired)
            .command_buffer_infos(&list)
            .signal_semaphore_infos(&drawn);
        self.gpu.submit(&self.gpu.compute, &work, self.commands.done)?;
        let shown = self.gpu.present(self.swapchain, index, frame.drawn);
        // The decoder writes the next picture over this one.
        self.commands.wait()?;
        match shown {
            // A window that only fits badly is resized with the next picture.
            Ok(_) => Ok(true),
            Err(vk::Result::ERROR_OUT_OF_DATE_KHR) => Ok(false),
            Err(error) => Err(error.into()),
        }
    }

    fn resize(&mut self, window: vk::Extent2D) -> Result<()> {
        self.asked = window;
        unsafe {
            let can = self
                .surfaces
                .get_physical_device_surface_capabilities(self.gpu.physical, self.surface)?;
            let (least, most) = (can.min_image_extent, can.max_image_extent);
            // Most systems dictate the size.
            let size = match can.current_extent.width {
                u32::MAX => vk::Extent2D {
                    width: window.width.clamp(least.width, most.width.max(least.width)),
                    height: window.height.clamp(least.height, most.height.max(least.height)),
                },
                _ => can.current_extent,
            };
            self.release();
            if size.width == 0 || size.height == 0 {
                return Ok(());
            }
            let most = if can.max_image_count == 0 {
                u32::MAX
            } else {
                can.max_image_count
            };
            let opacity = [vk::CompositeAlphaFlagsKHR::OPAQUE, vk::CompositeAlphaFlagsKHR::INHERIT];
            let opacity = opacity
                .into_iter()
                .find(|kind| can.supported_composite_alpha.contains(*kind))
                .context("the window has to be transparent")?;
            let settings = vk::SwapchainCreateInfoKHR::default()
                .surface(self.surface)
                .min_image_count((can.min_image_count + 1).min(most))
                .image_format(self.format.format)
                .image_color_space(self.format.color_space)
                .image_extent(size)
                .image_array_layers(1)
                .image_usage(vk::ImageUsageFlags::COLOR_ATTACHMENT)
                .pre_transform(can.current_transform)
                .composite_alpha(opacity)
                .present_mode(self.mode)
                .clipped(true);
            self.swapchain = self.gpu.swapchain.create_swapchain(&settings, None)?;
            self.size = size;
            for image in self.gpu.swapchain.get_swapchain_images(self.swapchain)? {
                let view = vk::ImageViewCreateInfo::default()
                    .image(image)
                    .view_type(vk::ImageViewType::TYPE_2D)
                    .format(self.format.format)
                    .subresource_range(whole(0, 1));
                let view = self.gpu.device.create_image_view(&view, None)?;
                let drawn = self
                    .gpu
                    .device
                    .create_semaphore(&vk::SemaphoreCreateInfo::default(), None)?;
                self.frames.push(Target { image, view, drawn });
            }
        }
        Ok(())
    }

    fn release(&mut self) {
        unsafe {
            let _ = self.gpu.device.device_wait_idle();
            for frame in self.frames.drain(..) {
                self.gpu.device.destroy_image_view(frame.view, None);
                self.gpu.device.destroy_semaphore(frame.drawn, None);
            }
            self.gpu.swapchain.destroy_swapchain(self.swapchain, None);
        }
        self.swapchain = vk::SwapchainKHR::null();
    }
}

impl Drop for Presenter {
    fn drop(&mut self) {
        self.release();
        unsafe {
            self.gpu.device.destroy_semaphore(self.acquired, None);
            self.surfaces.destroy_surface(self.surface, None);
        }
    }
}

unsafe fn choose(
    gpu: &Gpu,
    surfaces: &khr::surface::Instance,
    surface: vk::SurfaceKHR,
) -> Result<(vk::SurfaceFormatKHR, vk::PresentModeKHR)> {
    unsafe {
        let card = gpu.physical;
        if !surfaces.get_physical_device_surface_support(card, gpu.compute.family, surface)? {
            bail!("the graphics card that decodes can't show pictures in this window");
        }
        let formats = surfaces.get_physical_device_surface_formats(card, surface)?;
        let format = formats
            .into_iter()
            .find(|format| {
                [vk::Format::B8G8R8A8_UNORM, vk::Format::R8G8B8A8_UNORM].contains(&format.format)
                    && format.color_space == vk::ColorSpaceKHR::SRGB_NONLINEAR
            })
            .context("the window shows no ordinary colors")?;
        let modes = surfaces.get_physical_device_surface_present_modes(card, surface)?;
        // At once, or replacing a picture that still waits. The last one always works, but waits for the monitor.
        let mode = [vk::PresentModeKHR::IMMEDIATE, vk::PresentModeKHR::MAILBOX]
            .into_iter()
            .find(|mode| modes.contains(mode))
            .unwrap_or(vk::PresentModeKHR::FIFO);
        Ok((format, mode))
    }
}
