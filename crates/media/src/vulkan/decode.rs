//! H.264 on the card's own decoder.

use std::ptr::null;

use anyhow::{Context, Result, ensure};
use ash::vk;
use ash::vk::native::*;

use super::NV12;
use super::gpu::{Gpu, check};
use super::h264::{Frame, Header, Reader, Sequence, Settings};
use super::memory::{Buffer, Commands, Image, bind_session_memory, change_layout, whole};
use crate::VideoFormat;

/// The picture before, and the one being written.
const SLOTS: u32 = 2;

/// Turns H.264 from a Zestrel encoder back into pictures on the graphics card.
pub struct Decoder {
    gpu: Gpu,
    format: VideoFormat,
    coded: vk::Extent2D,
    session: vk::VideoSessionKHR,
    memories: Vec<vk::DeviceMemory>,
    parameters: vk::VideoSessionParametersKHR,
    /// What `parameters` was made from.
    described: Option<(Sequence, Settings)>,
    references: Image,
    /// Some cards can't show the pictures they refer to, and write each one twice.
    separate: Option<Image>,
    input: Buffer,
    alignment: u64,
    commands: Commands,
    reader: Reader,
    /// The slot of the last picture, and what it was.
    last: Option<(u32, Header)>,
    is_new: bool,
}

/// A decoded picture. The decoder waits with the next one until this is dropped.
pub struct Picture<'a> {
    pub(super) image: &'a Image,
    pub(super) layer: u32,
    pub(super) layout: vk::ImageLayout,
    /// The visible part.
    pub(super) shown: vk::Extent2D,
}

impl Picture<'_> {
    pub fn size(&self) -> (u32, u32) {
        (self.shown.width, self.shown.height)
    }
}

fn with_profile<T>(use_it: impl FnOnce(&vk::VideoProfileInfoKHR<'_>) -> Result<T>) -> Result<T> {
    let mut h264 = vk::VideoDecodeH264ProfileInfoKHR::default()
        .std_profile_idc(StdVideoH264ProfileIdc_STD_VIDEO_H264_PROFILE_IDC_HIGH)
        .picture_layout(vk::VideoDecodeH264PictureLayoutFlagsKHR::PROGRESSIVE);
    let mut usage = vk::VideoDecodeUsageInfoKHR::default().video_usage_hints(vk::VideoDecodeUsageFlagsKHR::STREAMING);
    let profile = vk::VideoProfileInfoKHR::default()
        .video_codec_operation(vk::VideoCodecOperationFlagsKHR::DECODE_H264)
        .chroma_subsampling(vk::VideoChromaSubsamplingFlagsKHR::TYPE_420)
        .luma_bit_depth(vk::VideoComponentBitDepthFlagsKHR::TYPE_8)
        .chroma_bit_depth(vk::VideoComponentBitDepthFlagsKHR::TYPE_8)
        .push_next(&mut h264)
        .push_next(&mut usage);
    use_it(&profile)
}

impl Decoder {
    pub fn new(gpu: &Gpu, format: VideoFormat) -> Result<Self> {
        with_profile(|profile| unsafe { Self::with(gpu, format, profile, false) })
    }

    /// Writes each picture twice even if this card doesn't need it, if it can.
    #[cfg(test)]
    pub fn with_separate(gpu: &Gpu, format: VideoFormat) -> Result<Self> {
        with_profile(|profile| unsafe { Self::with(gpu, format, profile, true) })
    }

    unsafe fn with(
        gpu: &Gpu,
        format: VideoFormat,
        profile: &vk::VideoProfileInfoKHR,
        prefers_separate: bool,
    ) -> Result<Self> {
        let family = gpu.decode()?.family;
        let coded = vk::Extent2D {
            width: format.width.next_multiple_of(16),
            height: format.height.next_multiple_of(16),
        };
        unsafe {
            let mut h264 = vk::VideoDecodeH264CapabilitiesKHR::default();
            let mut decode = vk::VideoDecodeCapabilitiesKHR::default();
            let mut can = vk::VideoCapabilitiesKHR::default()
                .push_next(&mut decode)
                .push_next(&mut h264);
            check((gpu.video_instance.fp().get_physical_device_video_capabilities_khr)(
                gpu.physical,
                profile,
                &mut can,
            ))?;
            let (largest, smallest) = (can.max_coded_extent, can.min_coded_extent);
            ensure!(
                (smallest.width..=largest.width).contains(&coded.width)
                    && (smallest.height..=largest.height).contains(&coded.height),
                "the decoder can't handle {}x{}",
                format.width,
                format.height
            );
            let version = can.std_header_version;
            let alignment = can.min_bitstream_buffer_size_alignment.max(1);
            let together = decode
                .flags
                .contains(vk::VideoDecodeCapabilityFlagsKHR::DPB_AND_OUTPUT_COINCIDE);
            let apart = decode
                .flags
                .contains(vk::VideoDecodeCapabilityFlagsKHR::DPB_AND_OUTPUT_DISTINCT);
            let is_separate = apart && (prefers_separate || !together);

            let settings = vk::VideoSessionCreateInfoKHR::default()
                .queue_family_index(family)
                .video_profile(profile)
                .picture_format(NV12)
                .reference_picture_format(NV12)
                .max_coded_extent(coded)
                .max_dpb_slots(SLOTS)
                .max_active_reference_pictures(1)
                .std_header_version(&version);

            let profiles = [*profile];
            let picture = |usage, layers| {
                let mut list = vk::VideoProfileListInfoKHR::default().profiles(&profiles);
                // Shaders see brightness and color as pictures of their own.
                let flags = match vk::ImageUsageFlags::contains(usage, vk::ImageUsageFlags::SAMPLED) {
                    true => vk::ImageCreateFlags::MUTABLE_FORMAT | vk::ImageCreateFlags::EXTENDED_USAGE,
                    false => vk::ImageCreateFlags::empty(),
                };
                Image::new(
                    gpu,
                    vk::ImageCreateInfo::default()
                        .flags(flags)
                        .format(NV12)
                        .extent(coded.into())
                        .array_layers(layers)
                        .usage(usage)
                        .push_next(&mut list),
                )
            };
            let reference = vk::ImageUsageFlags::VIDEO_DECODE_DPB_KHR;
            let shown = vk::ImageUsageFlags::VIDEO_DECODE_DST_KHR | vk::ImageUsageFlags::SAMPLED;
            let (references, separate) = match is_separate {
                true => (picture(reference, SLOTS)?, Some(picture(shown, 1)?)),
                false => (picture(reference | shown, SLOTS)?, None),
            };
            // No encoded picture is larger than the raw one.
            let raw = u64::from(coded.width) * u64::from(coded.height) * 3 / 2;
            let mut list = vk::VideoProfileListInfoKHR::default().profiles(&profiles);
            let input = Buffer::new(
                gpu,
                raw.next_multiple_of(alignment),
                vk::BufferUsageFlags::VIDEO_DECODE_SRC_KHR,
                Some(&mut list),
            )?;
            let commands = Commands::new(gpu, family)?;
            let mut decoder = Self {
                gpu: gpu.clone(),
                format,
                coded,
                session: vk::VideoSessionKHR::null(),
                memories: Vec::new(),
                parameters: vk::VideoSessionParametersKHR::null(),
                described: None,
                references,
                separate,
                input,
                alignment,
                commands,
                reader: Reader::default(),
                last: None,
                is_new: true,
            };
            check((gpu.video.fp().create_video_session_khr)(
                gpu.device.handle(),
                &settings,
                null(),
                &mut decoder.session,
            ))?;
            decoder.memories = bind_session_memory(gpu, decoder.session)?;
            Ok(decoder)
        }
    }

    pub fn format(&self) -> VideoFormat {
        self.format
    }

    /// Waits for the picture. `data` has to hold exactly one. After an error, only a keyframe helps.
    pub fn decode(&mut self, data: &[u8]) -> Result<Picture<'_>> {
        let result = self.run(data);
        if result.is_err() {
            self.reader.forget();
            self.last = None;
        }
        result?;
        self.last_picture().context("the picture is gone")
    }

    /// The newest picture once more, unless something went wrong since.
    pub fn last_picture(&self) -> Option<Picture<'_>> {
        let (slot, _) = self.last.as_ref()?;
        let shown = vk::Extent2D {
            width: self.format.width,
            height: self.format.height,
        };
        Some(match &self.separate {
            Some(image) => Picture {
                image,
                layer: 0,
                layout: vk::ImageLayout::VIDEO_DECODE_DST_KHR,
                shown,
            },
            None => Picture {
                image: &self.references,
                layer: *slot,
                layout: vk::ImageLayout::VIDEO_DECODE_DPB_KHR,
                shown,
            },
        })
    }

    /// Returns the slot of the new picture.
    fn run(&mut self, data: &[u8]) -> Result<u32> {
        let frame = self.reader.read(data)?;
        self.describe()?;
        let (offsets, length) = self.fill(&frame)?;
        let slot = self.last.map_or(0, |(slot, _)| (slot + 1) % SLOTS);
        let before = self.last.filter(|_| !frame.header.is_keyframe);
        ensure!(before.is_some() || frame.header.is_intra, "a keyframe is missing");
        self.draw(&frame.header, slot, before, &offsets, length)?;
        self.is_new = false;
        self.last = Some((slot, frame.header));
        Ok(slot)
    }

    /// Tells the card about the stream, if it's a different one.
    fn describe(&mut self) -> Result<()> {
        if self.reader.headers == self.described {
            return Ok(());
        }
        let (sequence, settings) = self.reader.headers.as_ref().context("no description")?;
        let size = (sequence.blocks_wide * 16, sequence.blocks_high * 16);
        ensure!(
            size == (self.coded.width, self.coded.height),
            "the video has a size that nobody announced"
        );
        let (sequences, pictures) = ([sequence.native()], [settings.native()]);
        let add = vk::VideoDecodeH264SessionParametersAddInfoKHR::default()
            .std_sp_ss(&sequences)
            .std_pp_ss(&pictures);
        let mut h264 = vk::VideoDecodeH264SessionParametersCreateInfoKHR::default()
            .max_std_sps_count(1)
            .max_std_pps_count(1)
            .parameters_add_info(&add);
        let settings = vk::VideoSessionParametersCreateInfoKHR::default()
            .video_session(self.session)
            .push_next(&mut h264);
        let (device, video) = (self.gpu.device.handle(), self.gpu.video.fp());
        let mut parameters = vk::VideoSessionParametersKHR::null();
        unsafe {
            check((video.create_video_session_parameters_khr)(
                device,
                &settings,
                null(),
                &mut parameters,
            ))?;
            // Every earlier picture is finished.
            (video.destroy_video_session_parameters_khr)(device, self.parameters, null());
        }
        self.parameters = parameters;
        self.described.clone_from(&self.reader.headers);
        Ok(())
    }

    /// Returns where each slice starts, and the length of everything.
    fn fill(&self, frame: &Frame) -> Result<(Vec<u32>, u64)> {
        let mut offsets = Vec::with_capacity(frame.slices.len());
        let mut at = 0;
        for slice in &frame.slices {
            offsets.push(u32::try_from(at)?);
            self.input.write_at(at, &[0, 0, 1])?;
            self.input.write_at(at + 3, slice)?;
            at += 3 + slice.len();
        }
        let length = at.next_multiple_of(self.alignment as usize);
        self.input.write_at(at, &vec![0; length - at])?;
        Ok((offsets, length as u64))
    }

    /// Decodes what `fill` wrote, and waits for it.
    fn draw(
        &self,
        header: &Header,
        slot: u32,
        before: Option<(u32, Header)>,
        offsets: &[u32],
        length: u64,
    ) -> Result<()> {
        // NVIDIA's driver reads some of this only when the work is submitted, so all of it has to live until then.
        let video = self.gpu.video.fp();
        let about = |header: &Header| StdVideoDecodeH264ReferenceInfo {
            FrameNum: header.number,
            PicOrderCnt: [header.order; 2],
            ..unsafe { std::mem::zeroed() }
        };
        let resource = |view| {
            vk::VideoPictureResourceInfoKHR::default()
                .coded_extent(self.coded)
                .image_view_binding(view)
        };
        let new = about(header);
        let mut new_info = vk::VideoDecodeH264DpbSlotInfoKHR::default().std_reference_info(&new);
        let new_picture = resource(self.references.views[slot as usize]);
        let new_slot = vk::VideoReferenceSlotInfoKHR::default()
            .slot_index(slot as i32)
            .picture_resource(&new_picture)
            .push_next(&mut new_info);
        let (old_place, old_header) = before.unwrap_or((slot, *header));
        let old = about(&old_header);
        let mut old_info = vk::VideoDecodeH264DpbSlotInfoKHR::default().std_reference_info(&old);
        let old_picture = resource(self.references.views[old_place as usize]);
        let old_slot = vk::VideoReferenceSlotInfoKHR::default()
            .slot_index(old_place as i32)
            .picture_resource(&old_picture)
            .push_next(&mut old_info);
        let old_slots: &[_] = if before.is_some() { &[old_slot] } else { &[] };
        // At the start, the slot that is about to be written holds nothing yet.
        let mut bound = vec![new_slot.slot_index(-1)];
        bound.extend(old_slots);

        let mut about: StdVideoDecodeH264PictureInfo = unsafe { std::mem::zeroed() };
        about.flags.set_IdrPicFlag(u32::from(header.is_keyframe));
        about.flags.set_is_intra(u32::from(header.is_intra));
        about.flags.set_is_reference(1);
        about.seq_parameter_set_id = header.sequence;
        about.pic_parameter_set_id = header.settings;
        about.frame_num = header.number;
        about.idr_pic_id = header.keyframe;
        about.PicOrderCnt = [header.order; 2];
        let mut h264 = vk::VideoDecodeH264PictureInfoKHR::default()
            .std_picture_info(&about)
            .slice_offsets(offsets);
        let target = match &self.separate {
            Some(image) => resource(image.views[0]),
            None => new_picture,
        };
        let decode = vk::VideoDecodeInfoKHR::default()
            .src_buffer(self.input.handle)
            .src_buffer_range(length)
            .dst_picture_resource(target)
            .setup_reference_slot(&new_slot)
            .reference_slots(old_slots)
            .push_next(&mut h264);

        let (undefined, dpb) = (vk::ImageLayout::UNDEFINED, vk::ImageLayout::VIDEO_DECODE_DPB_KHR);
        let from = if self.is_new { undefined } else { dpb };
        self.commands.record(|device, commands| unsafe {
            change_layout(device, commands, self.references.handle, whole(0, SLOTS), from, dpb);
            if let Some(image) = &self.separate {
                let to = vk::ImageLayout::VIDEO_DECODE_DST_KHR;
                change_layout(device, commands, image.handle, whole(0, 1), undefined, to);
            }
            let start = vk::VideoBeginCodingInfoKHR::default()
                .video_session(self.session)
                .video_session_parameters(self.parameters)
                .reference_slots(&bound);
            (video.cmd_begin_video_coding_khr)(commands, &start);
            if self.is_new {
                let reset = vk::VideoCodingControlInfoKHR::default().flags(vk::VideoCodingControlFlagsKHR::RESET);
                (video.cmd_control_video_coding_khr)(commands, &reset);
            }
            (self.gpu.decoding.fp().cmd_decode_video_khr)(commands, &decode);
            (video.cmd_end_video_coding_khr)(commands, &vk::VideoEndCodingInfoKHR::default());
        })?;
        let list = [vk::CommandBufferSubmitInfo::default().command_buffer(self.commands.buffer)];
        let work = vk::SubmitInfo2::default().command_buffer_infos(&list);
        self.gpu.submit(self.gpu.decode()?, &work, self.commands.done)?;
        self.commands.wait()
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        let (device, video) = (&self.gpu.device, self.gpu.video.fp());
        unsafe {
            let _ = device.device_wait_idle();
            (video.destroy_video_session_parameters_khr)(device.handle(), self.parameters, null());
            (video.destroy_video_session_khr)(device.handle(), self.session, null());
            for memory in &self.memories {
                device.free_memory(*memory, None);
            }
        }
    }
}
