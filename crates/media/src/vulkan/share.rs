//! Pictures that another program may draw into, such as the one that puts the windows on the screen.

use std::os::fd::{AsRawFd, FromRawFd, IntoRawFd, OwnedFd};

use anyhow::{Context, Result, ensure};
use ash::{ext, khr, vk};

use super::gpu::Gpu;
use super::memory::{Image, allocate_with};

const KIND: vk::ExternalMemoryHandleTypeFlags = vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT;

/// How a picture lies in memory, as Linux describes it to other programs.
pub(crate) struct SharedImage {
    pub image: Image,
    pub file: OwnedFd,
    pub modifier: u64,
    pub offset: u32,
    pub stride: u32,
}

/// Vulkan's name for one of Linux's picture formats, given by its four letters.
pub(crate) fn format_of(letters: u32) -> Option<vk::Format> {
    match &letters.to_le_bytes() {
        b"XR24" | b"AR24" => Some(vk::Format::B8G8R8A8_UNORM),
        b"XB24" | b"AB24" => Some(vk::Format::R8G8B8A8_UNORM),
        b"XR30" | b"AR30" => Some(vk::Format::A2R10G10B10_UNORM_PACK32),
        b"XB30" | b"AB30" => Some(vk::Format::A2B10G10R10_UNORM_PACK32),
        _ => None,
    }
}

impl SharedImage {
    /// `modifiers` are the ways to arrange pixels that the other program understands.
    pub fn new(gpu: &Gpu, format: vk::Format, (width, height): (u32, u32), modifiers: &[u64]) -> Result<Self> {
        let ours = vk::ExternalMemoryFeatureFlags::EXPORTABLE;
        let modifiers: Vec<_> = usable(gpu, format, (width, height), ours)
            .into_iter()
            .filter(|modifier| modifiers.contains(modifier))
            .collect();
        ensure!(
            !modifiers.is_empty(),
            "the graphics card and the desktop can't agree on how pictures lie in memory"
        );
        let mut arrangement = vk::ImageDrmFormatModifierListCreateInfoEXT::default().drm_format_modifiers(&modifiers);
        let mut shared = vk::ExternalMemoryImageCreateInfo::default().handle_types(KIND);
        let settings = vk::ImageCreateInfo::default()
            .format(format)
            .extent(vk::Extent3D {
                width,
                height,
                depth: 1,
            })
            .array_layers(1)
            .usage(vk::ImageUsageFlags::SAMPLED)
            .tiling(vk::ImageTiling::DRM_FORMAT_MODIFIER_EXT)
            .push_next(&mut arrangement)
            .push_next(&mut shared);
        let mut image = Image::with_memory(gpu, settings, |needs, image| {
            let mut export = vk::ExportMemoryAllocateInfo::default().handle_types(KIND);
            let mut only = vk::MemoryDedicatedAllocateInfo::default().image(image);
            let request = vk::MemoryAllocateInfo::default()
                .push_next(&mut export)
                .push_next(&mut only);
            unsafe { allocate_with(gpu, needs, vk::MemoryPropertyFlags::DEVICE_LOCAL, request) }
        })?;
        image.prepare(|_, _| {})?;
        image.owner = vk::QUEUE_FAMILY_FOREIGN_EXT;

        let mut chosen = vk::ImageDrmFormatModifierPropertiesEXT::default();
        unsafe {
            ext::image_drm_format_modifier::Device::new(&gpu.instance, &gpu.device)
                .get_image_drm_format_modifier_properties(image.handle, &mut chosen)?;
            let part = vk::ImageSubresource::default().aspect_mask(vk::ImageAspectFlags::MEMORY_PLANE_0_EXT);
            let place = gpu.device.get_image_subresource_layout(image.handle, part);
            let ask = vk::MemoryGetFdInfoKHR::default().memory(image.memory).handle_type(KIND);
            let file = khr::external_memory_fd::Device::new(&gpu.instance, &gpu.device).get_memory_fd(&ask)?;
            Ok(Self {
                image,
                file: OwnedFd::from_raw_fd(file),
                modifier: chosen.drm_format_modifier,
                offset: u32::try_from(place.offset).context("the picture is too large")?,
                stride: u32::try_from(place.row_pitch).context("the picture is too large")?,
            })
        }
    }
}

/// A picture that another program made, and how it lies in memory.
pub(crate) struct Outside {
    pub file: OwnedFd,
    pub format: vk::Format,
    pub size: (u32, u32),
    pub modifier: u64,
    pub offset: u32,
    pub stride: u32,
}

impl Outside {
    /// Uses it without copying it. Shows whatever the other program last drew there.
    pub fn open(self, gpu: &Gpu) -> Result<Image> {
        let layout = [vk::SubresourceLayout::default()
            .offset(self.offset.into())
            .row_pitch(self.stride.into())];
        let mut arrangement = vk::ImageDrmFormatModifierExplicitCreateInfoEXT::default()
            .drm_format_modifier(self.modifier)
            .plane_layouts(&layout);
        let mut shared = vk::ExternalMemoryImageCreateInfo::default().handle_types(KIND);
        let settings = vk::ImageCreateInfo::default()
            .format(self.format)
            .extent(vk::Extent3D {
                width: self.size.0,
                height: self.size.1,
                depth: 1,
            })
            .array_layers(1)
            .usage(vk::ImageUsageFlags::SAMPLED)
            .tiling(vk::ImageTiling::DRM_FORMAT_MODIFIER_EXT)
            .push_next(&mut arrangement)
            .push_next(&mut shared);
        let file = self.file;
        let mut image = Image::with_memory(gpu, settings, |mut needs, image| unsafe {
            let files = khr::external_memory_fd::Device::new(&gpu.instance, &gpu.device);
            let mut about = vk::MemoryFdPropertiesKHR::default();
            files.get_memory_fd_properties(KIND, file.as_raw_fd(), &mut about)?;
            needs.memory_type_bits &= about.memory_type_bits;
            let mut import = vk::ImportMemoryFdInfoKHR::default()
                .handle_type(KIND)
                .fd(file.as_raw_fd());
            let mut only = vk::MemoryDedicatedAllocateInfo::default().image(image);
            let request = vk::MemoryAllocateInfo::default()
                .push_next(&mut import)
                .push_next(&mut only);
            let memory = allocate_with(gpu, needs, vk::MemoryPropertyFlags::empty(), request)?;
            // Now it belongs to Vulkan.
            let _ = file.into_raw_fd();
            Ok(memory)
        })?;
        // Its contents are there already, so nothing may prepare it.
        image.owner = vk::QUEUE_FAMILY_FOREIGN_EXT;
        Ok(image)
    }
}

/// How other programs may arrange pictures for this card.
pub(crate) fn readable(gpu: &Gpu, format: vk::Format, size: (u32, u32)) -> Vec<u64> {
    usable(gpu, format, size, vk::ExternalMemoryFeatureFlags::IMPORTABLE)
}

/// The arrangements that shaders can read from, and other programs can share with us.
fn usable(
    gpu: &Gpu,
    format: vk::Format,
    (width, height): (u32, u32),
    sharing: vk::ExternalMemoryFeatureFlags,
) -> Vec<u64> {
    let (instance, physical) = (&gpu.instance, gpu.physical);
    let wanted = vk::FormatFeatureFlags::SAMPLED_IMAGE | vk::FormatFeatureFlags::SAMPLED_IMAGE_FILTER_LINEAR;
    let families = gpu.families();
    unsafe {
        let mut list = vk::DrmFormatModifierPropertiesListEXT::default();
        let mut about = vk::FormatProperties2::default().push_next(&mut list);
        instance.get_physical_device_format_properties2(physical, format, &mut about);
        let mut all = vec![vk::DrmFormatModifierPropertiesEXT::default(); list.drm_format_modifier_count as usize];
        let mut list = vk::DrmFormatModifierPropertiesListEXT::default().drm_format_modifier_properties(&mut all);
        let mut about = vk::FormatProperties2::default().push_next(&mut list);
        instance.get_physical_device_format_properties2(physical, format, &mut about);
        all.into_iter()
            .filter(|found| {
                // More planes hold compression data, which other programs would need to know about.
                found.drm_format_modifier_plane_count == 1 && found.drm_format_modifier_tiling_features.contains(wanted)
            })
            .map(|found| found.drm_format_modifier)
            .filter(|modifier| {
                let mut arrangement = vk::PhysicalDeviceImageDrmFormatModifierInfoEXT::default()
                    .drm_format_modifier(*modifier)
                    .sharing_mode(match families.len() {
                        1 => vk::SharingMode::EXCLUSIVE,
                        _ => vk::SharingMode::CONCURRENT,
                    })
                    .queue_family_indices(&families);
                let mut outside = vk::PhysicalDeviceExternalImageFormatInfo::default().handle_type(KIND);
                let question = vk::PhysicalDeviceImageFormatInfo2::default()
                    .format(format)
                    .ty(vk::ImageType::TYPE_2D)
                    .tiling(vk::ImageTiling::DRM_FORMAT_MODIFIER_EXT)
                    .usage(vk::ImageUsageFlags::SAMPLED)
                    .push_next(&mut arrangement)
                    .push_next(&mut outside);
                let mut can_share = vk::ExternalImageFormatProperties::default();
                let mut answer = vk::ImageFormatProperties2::default().push_next(&mut can_share);
                let result = instance.get_physical_device_image_format_properties2(physical, &question, &mut answer);
                let largest = answer.image_format_properties.max_extent;
                let features = can_share.external_memory_properties.external_memory_features;
                result.is_ok() && largest.width >= width && largest.height >= height && features.contains(sharing)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vulkan::Differences;

    /// Needs a graphics card, so it's run by hand.
    #[test]
    #[ignore = "needs a graphics card"]
    fn pictures_of_others_can_be_read() {
        let gpu = Gpu::new().unwrap();
        let (format, size) = (vk::Format::B8G8R8A8_UNORM, (640, 480));
        let modifiers = readable(&gpu, format, size);
        let shared = SharedImage::new(&gpu, format, size, &modifiers).unwrap();
        let outside = Outside {
            file: shared.file.try_clone().unwrap(),
            format,
            size,
            modifier: shared.modifier,
            offset: shared.offset,
            stride: shared.stride,
        };
        let picture = outside.open(&gpu).unwrap();
        let mut differences = Differences::new(&gpu, size).unwrap();
        // Both are the same memory.
        assert!(differences.between(&shared.image, &picture).unwrap().is_empty());
    }
}
