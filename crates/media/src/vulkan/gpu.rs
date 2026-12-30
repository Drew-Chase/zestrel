use std::ffi::CStr;
use std::sync::{Arc, Mutex, PoisonError};

use anyhow::{Context, Result, bail};
#[cfg(target_os = "linux")]
use ash::ext;
use ash::{khr, vk};

pub struct Queue {
    pub(super) family: u32,
    handle: Mutex<vk::Queue>,
}

/// A graphics card with video hardware. Clones share it.
#[derive(Clone)]
pub struct Gpu(Arc<Inner>);

pub struct Inner {
    pub(super) device: ash::Device,
    pub(super) video: khr::video_queue::Device,
    pub(super) encoding: khr::video_encode_queue::Device,
    pub(super) decoding: khr::video_decode_queue::Device,
    pub(super) swapchain: khr::swapchain::Device,
    pub(super) video_instance: khr::video_queue::Instance,
    pub(super) physical: vk::PhysicalDevice,
    pub(super) memory: vk::PhysicalDeviceMemoryProperties,
    /// For shaders, and for drawing.
    pub(super) compute: Queue,
    encode: Option<Queue>,
    decode: Option<Queue>,
    pub(super) name: String,
    pub(super) instance: ash::Instance,
    pub(super) entry: ash::Entry,
}

impl std::ops::Deref for Gpu {
    type Target = Inner;

    fn deref(&self) -> &Inner {
        &self.0
    }
}

const NEEDED: &[&CStr] = &[
    khr::video_queue::NAME,
    khr::swapchain::NAME,
    #[cfg(windows)]
    khr::external_memory_win32::NAME,
];

const ENCODING: &[&CStr] = &[khr::video_encode_queue::NAME, khr::video_encode_h264::NAME];
const DECODING: &[&CStr] = &[khr::video_decode_queue::NAME, khr::video_decode_h264::NAME];
/// For pictures that the desktop draws into.
#[cfg(target_os = "linux")]
const SHARING: &[&CStr] = &[
    khr::external_memory_fd::NAME,
    ext::external_memory_dma_buf::NAME,
    ext::image_drm_format_modifier::NAME,
    ext::physical_device_drm::NAME,
    ext::queue_family_foreign::NAME,
];
#[cfg(not(target_os = "linux"))]
const SHARING: &[&CStr] = &[];

/// For showing pictures in windows. Each system has some of these.
const WINDOWS: &[&CStr] = &[
    khr::surface::NAME,
    khr::win32_surface::NAME,
    khr::xlib_surface::NAME,
    khr::xcb_surface::NAME,
    khr::wayland_surface::NAME,
];

/// What a graphics card has to be able to do.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Task {
    Encode,
    Decode,
}

/// How a system names the card that shows a monitor.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Card {
    #[cfg(windows)]
    Number([u8; 8]),
    /// The major and minor number of its file in `/dev/dri`.
    #[cfg(target_os = "linux")]
    File(i64, i64),
}

impl Gpu {
    /// The first graphics card that can encode H.264.
    pub fn new() -> Result<Self> {
        Self::with(Task::Encode, None)
    }

    /// The first graphics card that can decode H.264.
    pub fn for_showing() -> Result<Self> {
        Self::with(Task::Decode, None)
    }

    /// The card that shows a monitor.
    pub(crate) fn find(card: Card) -> Result<Self> {
        Self::with(Task::Encode, Some(card))
    }

    fn with(task: Task, card: Option<Card>) -> Result<Self> {
        unsafe {
            let entry = ash::Entry::load().context("this computer has no Vulkan driver")?;
            let about = vk::ApplicationInfo::default().api_version(vk::API_VERSION_1_3);
            let extensions = entry.enumerate_instance_extension_properties(None)?;
            let windows = names(&extensions, WINDOWS);
            let settings = vk::InstanceCreateInfo::default()
                .application_info(&about)
                .enabled_extension_names(&windows);
            let instance = entry.create_instance(&settings, None)?;
            match Self::open(&entry, &instance, task, card) {
                Ok(inner) => Ok(Self(Arc::new(inner))),
                Err(error) => {
                    instance.destroy_instance(None);
                    Err(error)
                }
            }
        }
    }

    unsafe fn open(entry: &ash::Entry, instance: &ash::Instance, task: Task, card: Option<Card>) -> Result<Inner> {
        unsafe {
            for physical in instance.enumerate_physical_devices()? {
                let properties = instance.get_physical_device_properties(physical);
                let extensions = instance.enumerate_device_extension_properties(physical)?;
                let has = |wanted: &[&CStr]| names(&extensions, wanted).len() == wanted.len();
                if properties.api_version < vk::API_VERSION_1_3 || !has(NEEDED) {
                    continue;
                }
                if card.is_some_and(|card| !has(SHARING) || !is_card(instance, physical, card)) {
                    continue;
                }
                let families = queue_families(instance, physical);
                let find = |wanted: &dyn Fn(vk::QueueFlags, vk::VideoCodecOperationFlagsKHR) -> bool| {
                    let place = families.iter().position(|(flags, codecs)| wanted(*flags, *codecs));
                    place.map(|place| place as u32)
                };
                let drawing = vk::QueueFlags::COMPUTE | vk::QueueFlags::GRAPHICS;
                let Some(compute) = find(&|flags, _| flags.contains(drawing)) else {
                    continue;
                };
                let video = |codec| find(&move |_, codecs| codecs.contains(codec));
                let encode = video(vk::VideoCodecOperationFlagsKHR::ENCODE_H264).filter(|_| has(ENCODING));
                let decode = video(vk::VideoCodecOperationFlagsKHR::DECODE_H264).filter(|_| has(DECODING));
                let needed = match task {
                    Task::Encode => encode,
                    Task::Decode => decode,
                };
                if needed.is_none() {
                    continue;
                }
                let priorities = [1.];
                let queues: Vec<_> = different([Some(compute), encode, decode])
                    .into_iter()
                    .map(|family| {
                        vk::DeviceQueueCreateInfo::default()
                            .queue_family_index(family)
                            .queue_priorities(&priorities)
                    })
                    .collect();
                let names = [NEEDED, ENCODING, DECODING, SHARING]
                    .map(|wanted| {
                        if has(wanted) {
                            names(&extensions, wanted)
                        } else {
                            Vec::new()
                        }
                    })
                    .concat();
                let mut features = vk::PhysicalDeviceVulkan13Features::default()
                    .synchronization2(true)
                    .dynamic_rendering(true);
                let settings = vk::DeviceCreateInfo::default()
                    .queue_create_infos(&queues)
                    .enabled_extension_names(&names)
                    .push_next(&mut features);
                let device = instance.create_device(physical, &settings, None)?;
                let queue = |family| Queue {
                    family,
                    handle: Mutex::new(device.get_device_queue(family, 0)),
                };
                return Ok(Inner {
                    video: khr::video_queue::Device::new(instance, &device),
                    encoding: khr::video_encode_queue::Device::new(instance, &device),
                    decoding: khr::video_decode_queue::Device::new(instance, &device),
                    swapchain: khr::swapchain::Device::new(instance, &device),
                    video_instance: khr::video_queue::Instance::new(entry, instance),
                    physical,
                    memory: instance.get_physical_device_memory_properties(physical),
                    compute: queue(compute),
                    encode: encode.map(queue),
                    decode: decode.map(queue),
                    name: properties.device_name_as_c_str()?.to_string_lossy().into_owned(),
                    device,
                    instance: instance.clone(),
                    entry: entry.clone(),
                });
            }
        }
        match task {
            Task::Encode => bail!("no graphics card here can encode video through Vulkan"),
            Task::Decode => bail!("no graphics card here can decode video through Vulkan"),
        }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub(super) fn encode(&self) -> Result<&Queue> {
        self.encode.as_ref().context("this graphics card can't encode video")
    }

    pub(super) fn decode(&self) -> Result<&Queue> {
        self.decode.as_ref().context("this graphics card can't decode video")
    }

    /// All queues, for pictures that go from one to the other.
    pub(super) fn families(&self) -> Vec<u32> {
        let family = |queue: &Option<Queue>| queue.as_ref().map(|queue| queue.family);
        different([Some(self.compute.family), family(&self.encode), family(&self.decode)])
    }

    pub(super) fn submit(&self, queue: &Queue, work: &vk::SubmitInfo2, done: vk::Fence) -> Result<()> {
        // Only one thread may use a queue at a time.
        let handle = queue.handle.lock().unwrap_or_else(PoisonError::into_inner);
        unsafe { self.device.queue_submit2(*handle, std::slice::from_ref(work), done)? };
        Ok(())
    }

    pub(super) fn present(
        &self,
        swapchain: vk::SwapchainKHR,
        index: u32,
        drawn: vk::Semaphore,
    ) -> ash::prelude::VkResult<bool> {
        let (swapchains, indices, drawn) = ([swapchain], [index], [drawn]);
        let settings = vk::PresentInfoKHR::default()
            .wait_semaphores(&drawn)
            .swapchains(&swapchains)
            .image_indices(&indices);
        let handle = self.compute.handle.lock().unwrap_or_else(PoisonError::into_inner);
        unsafe { self.swapchain.queue_present(*handle, &settings) }
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        unsafe {
            let _ = self.device.device_wait_idle();
            self.device.destroy_device(None);
            self.instance.destroy_instance(None);
        }
    }
}

#[cfg(windows)]
unsafe fn is_card(instance: &ash::Instance, physical: vk::PhysicalDevice, card: Card) -> bool {
    let mut identity = vk::PhysicalDeviceIDProperties::default();
    let mut details = vk::PhysicalDeviceProperties2::default().push_next(&mut identity);
    unsafe { instance.get_physical_device_properties2(physical, &mut details) };
    let Card::Number(number) = card;
    identity.device_luid_valid != 0 && identity.device_luid == number
}

/// Only for cards that have the extension.
#[cfg(target_os = "linux")]
unsafe fn is_card(instance: &ash::Instance, physical: vk::PhysicalDevice, card: Card) -> bool {
    let mut files = vk::PhysicalDeviceDrmPropertiesEXT::default();
    let mut details = vk::PhysicalDeviceProperties2::default().push_next(&mut files);
    unsafe { instance.get_physical_device_properties2(physical, &mut details) };
    let Card::File(major, minor) = card;
    (files.has_primary != 0 && (files.primary_major, files.primary_minor) == (major, minor))
        || (files.has_render != 0 && (files.render_major, files.render_minor) == (major, minor))
}

/// Those of the wanted extensions that exist.
fn names(existing: &[vk::ExtensionProperties], wanted: &[&CStr]) -> Vec<*const std::ffi::c_char> {
    let exists = |name: &&&CStr| {
        existing
            .iter()
            .any(|extension| extension.extension_name_as_c_str() == Ok(**name))
    };
    wanted.iter().filter(exists).map(|name| name.as_ptr()).collect()
}

/// One queue may do several jobs.
fn different(families: [Option<u32>; 3]) -> Vec<u32> {
    let mut families: Vec<_> = families.into_iter().flatten().collect();
    families.sort_unstable();
    families.dedup();
    families
}

unsafe fn queue_families(
    instance: &ash::Instance,
    physical: vk::PhysicalDevice,
) -> Vec<(vk::QueueFlags, vk::VideoCodecOperationFlagsKHR)> {
    unsafe {
        let count = instance.get_physical_device_queue_family_properties2_len(physical);
        let mut codecs = vec![vk::QueueFamilyVideoPropertiesKHR::default(); count];
        let mut families: Vec<_> = codecs
            .iter_mut()
            .map(|codec| vk::QueueFamilyProperties2::default().push_next(codec))
            .collect();
        instance.get_physical_device_queue_family_properties2(physical, &mut families);
        let flags: Vec<_> = families
            .iter()
            .map(|family| family.queue_family_properties.queue_flags)
            .collect();
        flags
            .into_iter()
            .zip(codecs.iter().map(|codec| codec.video_codec_operations))
            .collect()
    }
}

/// Turns the result of a function that `ash` doesn't wrap into ours.
pub(super) fn check(result: vk::Result) -> Result<()> {
    Ok(result.result()?)
}
