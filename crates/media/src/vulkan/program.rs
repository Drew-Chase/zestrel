//! A shader, and the pictures and buffers that it works with.

use anyhow::Result;
use ash::vk;

use super::gpu::Gpu;
use super::memory::{Buffer, Image};

pub(super) struct Program {
    gpu: Gpu,
    /// What each binding holds.
    kinds: Vec<vk::DescriptorType>,
    layout: vk::DescriptorSetLayout,
    pipeline_layout: vk::PipelineLayout,
    pipeline: vk::Pipeline,
    pool: vk::DescriptorPool,
    set: vk::DescriptorSet,
}

impl Program {
    pub fn new(gpu: &Gpu, code: &[u8], kinds: &[vk::DescriptorType]) -> Result<Self> {
        let device = &gpu.device;
        unsafe {
            let bindings: Vec<_> = (0..)
                .zip(kinds)
                .map(|(binding, kind)| {
                    vk::DescriptorSetLayoutBinding::default()
                        .binding(binding)
                        .descriptor_type(*kind)
                        .descriptor_count(1)
                        .stage_flags(vk::ShaderStageFlags::COMPUTE)
                })
                .collect();
            let layout = device.create_descriptor_set_layout(
                &vk::DescriptorSetLayoutCreateInfo::default().bindings(&bindings),
                None,
            )?;
            let layouts = [layout];
            let pipeline_layout =
                device.create_pipeline_layout(&vk::PipelineLayoutCreateInfo::default().set_layouts(&layouts), None)?;
            let code = ash::util::read_spv(&mut std::io::Cursor::new(code))?;
            let module = device.create_shader_module(&vk::ShaderModuleCreateInfo::default().code(&code), None)?;
            let stage = vk::PipelineShaderStageCreateInfo::default()
                .stage(vk::ShaderStageFlags::COMPUTE)
                .module(module)
                .name(c"main");
            let settings = [vk::ComputePipelineCreateInfo::default()
                // Lets it start anywhere in the picture.
                .flags(vk::PipelineCreateFlags::DISPATCH_BASE)
                .stage(stage)
                .layout(pipeline_layout)];
            let pipeline = device.create_compute_pipelines(vk::PipelineCache::null(), &settings, None);
            device.destroy_shader_module(module, None);
            let pipeline = pipeline.map_err(|(_, error)| error)?[0];
            let sizes: Vec<_> = kinds
                .iter()
                .map(|kind| vk::DescriptorPoolSize::default().ty(*kind).descriptor_count(1))
                .collect();
            let pool = device.create_descriptor_pool(
                &vk::DescriptorPoolCreateInfo::default().max_sets(1).pool_sizes(&sizes),
                None,
            )?;
            let set = device.allocate_descriptor_sets(
                &vk::DescriptorSetAllocateInfo::default()
                    .descriptor_pool(pool)
                    .set_layouts(&layouts),
            )?[0];
            Ok(Self {
                gpu: gpu.clone(),
                kinds: kinds.to_vec(),
                layout,
                pipeline_layout,
                pipeline,
                pool,
                set,
            })
        }
    }

    fn write(&self, binding: u32) -> vk::WriteDescriptorSet<'_> {
        vk::WriteDescriptorSet::default()
            .dst_set(self.set)
            .dst_binding(binding)
            .descriptor_type(self.kinds[binding as usize])
    }

    /// Like the others, only while the shader isn't running.
    pub fn use_picture(&self, binding: u32, picture: &Image) {
        let info = [vk::DescriptorImageInfo::default()
            .image_view(picture.views[0])
            .image_layout(vk::ImageLayout::GENERAL)];
        let write = [self.write(binding).image_info(&info)];
        unsafe { self.gpu.device.update_descriptor_sets(&write, &[]) };
    }

    pub fn use_sampler(&self, binding: u32, sampler: vk::Sampler) {
        let info = [vk::DescriptorImageInfo::default().sampler(sampler)];
        let write = [self.write(binding).image_info(&info)];
        unsafe { self.gpu.device.update_descriptor_sets(&write, &[]) };
    }

    pub fn use_buffer(&self, binding: u32, buffer: &Buffer) {
        let info = [vk::DescriptorBufferInfo::default()
            .buffer(buffer.handle)
            .range(vk::WHOLE_SIZE)];
        let write = [self.write(binding).buffer_info(&info)];
        unsafe { self.gpu.device.update_descriptor_sets(&write, &[]) };
    }

    /// Everything dispatched afterwards runs this shader.
    pub fn start(&self, commands: vk::CommandBuffer) {
        let (device, compute) = (&self.gpu.device, vk::PipelineBindPoint::COMPUTE);
        unsafe {
            device.cmd_bind_pipeline(commands, compute, self.pipeline);
            device.cmd_bind_descriptor_sets(commands, compute, self.pipeline_layout, 0, &[self.set], &[]);
        }
    }
}

impl Drop for Program {
    fn drop(&mut self) {
        let device = &self.gpu.device;
        unsafe {
            let _ = device.device_wait_idle();
            device.destroy_descriptor_pool(self.pool, None);
            device.destroy_pipeline(self.pipeline, None);
            device.destroy_pipeline_layout(self.pipeline_layout, None);
            device.destroy_descriptor_set_layout(self.layout, None);
        }
    }
}
