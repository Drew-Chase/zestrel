//! Lists the graphics cards and what video they can encode and decode through Vulkan.

#[cfg(not(target_os = "macos"))]
fn main() -> anyhow::Result<()> {
    use ash::vk;

    unsafe {
        let entry = ash::Entry::load()?;
        let info = vk::ApplicationInfo::default().api_version(vk::API_VERSION_1_3);
        let instance = entry.create_instance(&vk::InstanceCreateInfo::default().application_info(&info), None)?;
        for device in instance.enumerate_physical_devices()? {
            let properties = instance.get_physical_device_properties(device);
            let version = properties.api_version;
            println!(
                "{} (Vulkan {}.{}.{})",
                properties.device_name_as_c_str()?.to_string_lossy(),
                vk::api_version_major(version),
                vk::api_version_minor(version),
                vk::api_version_patch(version)
            );
            for extension in instance.enumerate_device_extension_properties(device)? {
                let name = extension.extension_name_as_c_str()?.to_string_lossy().into_owned();
                if ["video", "external_memory", "keyed_mutex"]
                    .iter()
                    .any(|part| name.contains(part))
                {
                    println!("  {name}");
                }
            }
            let count = instance.get_physical_device_queue_family_properties2_len(device);
            let mut videos = vec![vk::QueueFamilyVideoPropertiesKHR::default(); count];
            let mut families: Vec<_> = videos
                .iter_mut()
                .map(|video| vk::QueueFamilyProperties2::default().push_next(video))
                .collect();
            instance.get_physical_device_queue_family_properties2(device, &mut families);
            let families: Vec<_> = families.iter().map(|family| family.queue_family_properties).collect();
            for (index, (family, video)) in families.iter().zip(&videos).enumerate() {
                println!(
                    "  queue {index}: {} x {:?}, video {:?}",
                    family.queue_count, family.queue_flags, video.video_codec_operations
                );
            }
        }
        instance.destroy_instance(None);
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn main() {}
