use std::ffi::CStr;
use std::sync::{Arc, Mutex, PoisonError};

use anyhow::{Context, Result, bail};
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
    pub(super) video_instance: khr::video_queue::Instance,
    pub(super) physical: vk::PhysicalDevice,
    pub(super) memory: vk::PhysicalDeviceMemoryProperties,
    /// For shaders.
    pub(super) compute: Queue,
    pub(super) encode: Queue,
    pub(super) name: String,
    instance: ash::Instance,
    _entry: ash::Entry,
}

impl std::ops::Deref for Gpu {
    type Target = Inner;

    fn deref(&self) -> &Inner {
        &self.0
    }
}

const EXTENSIONS: &[&CStr] = &[
    khr::video_queue::NAME,
    khr::video_encode_queue::NAME,
    khr::video_encode_h264::NAME,
    #[cfg(windows)]
    khr::external_memory_win32::NAME,
];

impl Gpu {
    /// The first graphics card that can encode H.264.
    pub fn new() -> Result<Self> {
        Self::find(None)
    }

    /// `card` is the number Windows gives the card that shows a monitor.
    pub(crate) fn find(card: Option<[u8; 8]>) -> Result<Self> {
        unsafe {
            let entry = ash::Entry::load().context("this computer has no Vulkan driver")?;
            let about = vk::ApplicationInfo::default().api_version(vk::API_VERSION_1_3);
            let instance = entry.create_instance(&vk::InstanceCreateInfo::default().application_info(&about), None)?;
            match Self::open(&entry, &instance, card) {
                Ok(inner) => Ok(Self(Arc::new(inner))),
                Err(error) => {
                    instance.destroy_instance(None);
                    Err(error)
                }
            }
        }
    }

    unsafe fn open(entry: &ash::Entry, instance: &ash::Instance, card: Option<[u8; 8]>) -> Result<Inner> {
        unsafe {
            for physical in instance.enumerate_physical_devices()? {
                let properties = instance.get_physical_device_properties(physical);
                let mut identity = vk::PhysicalDeviceIDProperties::default();
                let mut details = vk::PhysicalDeviceProperties2::default().push_next(&mut identity);
                instance.get_physical_device_properties2(physical, &mut details);
                let is_wanted = card.is_none_or(|card| identity.device_luid_valid != 0 && identity.device_luid == card);
                let extensions = instance.enumerate_device_extension_properties(physical)?;
                let has = |name| {
                    extensions
                        .iter()
                        .any(|extension| extension.extension_name_as_c_str() == Ok(name))
                };
                if !is_wanted || properties.api_version < vk::API_VERSION_1_3 || !EXTENSIONS.iter().copied().all(has) {
                    continue;
                }
                let families = queue_families(instance, physical);
                let find = |wanted: &dyn Fn(vk::QueueFlags, vk::VideoCodecOperationFlagsKHR) -> bool| {
                    let place = families.iter().position(|(flags, codecs)| wanted(*flags, *codecs));
                    place.map(|place| place as u32)
                };
                let (Some(compute), Some(encode)) = (
                    find(&|flags, _| flags.contains(vk::QueueFlags::COMPUTE)),
                    find(&|_, codecs| codecs.contains(vk::VideoCodecOperationFlagsKHR::ENCODE_H264)),
                ) else {
                    continue;
                };
                let priorities = [1.];
                let mut queues = vec![compute, encode];
                queues.dedup();
                let queues: Vec<_> = queues
                    .into_iter()
                    .map(|family| {
                        vk::DeviceQueueCreateInfo::default()
                            .queue_family_index(family)
                            .queue_priorities(&priorities)
                    })
                    .collect();
                let names: Vec<_> = EXTENSIONS.iter().map(|name| name.as_ptr()).collect();
                let mut features = vk::PhysicalDeviceVulkan13Features::default().synchronization2(true);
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
                    video_instance: khr::video_queue::Instance::new(entry, instance),
                    physical,
                    memory: instance.get_physical_device_memory_properties(physical),
                    compute: queue(compute),
                    encode: queue(encode),
                    name: properties.device_name_as_c_str()?.to_string_lossy().into_owned(),
                    device,
                    instance: instance.clone(),
                    _entry: entry.clone(),
                });
            }
        }
        bail!("no graphics card here can encode video through Vulkan")
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// Both queues, for pictures that go from one to the other.
    pub(super) fn families(&self) -> Vec<u32> {
        let mut families = vec![self.compute.family, self.encode.family];
        families.dedup();
        families
    }

    pub(super) fn submit(&self, queue: &Queue, work: &vk::SubmitInfo2, done: vk::Fence) -> Result<()> {
        // Only one thread may use a queue at a time.
        let handle = queue.handle.lock().unwrap_or_else(PoisonError::into_inner);
        unsafe { self.device.queue_submit2(*handle, std::slice::from_ref(work), done)? };
        Ok(())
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
