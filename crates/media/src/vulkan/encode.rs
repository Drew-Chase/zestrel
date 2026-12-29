//! H.264 on the card's own encoder.

use std::ptr::null;

use anyhow::{Context, Result, ensure};
use ash::vk;
use ash::vk::native::*;

use super::NV12;
use super::convert::Converter;
use super::gpu::{Gpu, check};
use super::memory::{Buffer, Commands, Image, allocate_on_card, change_layout, whole};
use crate::{Changes, VideoFormat};

/// One picture to refer to, and one being written.
const SLOTS: u32 = 2;
/// Frame numbers count to 256 and start over.
const NUMBER_BITS: u32 = 8;

/// Marks unused places in lists of references.
const NO_PICTURE: u8 = 0xFF;

/// Turns pictures into H.264. Each only refers to the one before, so nothing waits.
pub struct Encoder {
    gpu: Gpu,
    format: VideoFormat,
    bits_per_second: u32,
    /// What the card was told, if it was told anything yet.
    current_bits_per_second: Option<u32>,
    session: vk::VideoSessionKHR,
    parameters: vk::VideoSessionParametersKHR,
    memories: Vec<vk::DeviceMemory>,
    query: vk::QueryPool,
    ready: vk::Semaphore,
    /// The description of the stream, which goes before every keyframe.
    header: Vec<u8>,
    source: Image,
    references: Image,
    output: Buffer,
    converter: Converter,
    converting: Commands,
    encoding: Commands,
    /// Pictures since the last keyframe.
    number: u32,
    keyframes: u16,
    has_reference: bool,
    /// Whether `source` still shows the last picture, so only changes have to be drawn.
    has_source: bool,
}

/// Everything made for the encoder has to name exactly this profile.
fn with_profile<T>(use_it: impl FnOnce(&vk::VideoProfileInfoKHR<'_>) -> Result<T>) -> Result<T> {
    let mut h264 = vk::VideoEncodeH264ProfileInfoKHR::default()
        .std_profile_idc(StdVideoH264ProfileIdc_STD_VIDEO_H264_PROFILE_IDC_HIGH);
    let mut usage = vk::VideoEncodeUsageInfoKHR::default()
        .video_usage_hints(vk::VideoEncodeUsageFlagsKHR::STREAMING)
        .video_content_hints(vk::VideoEncodeContentFlagsKHR::DESKTOP)
        // "Ultra low latency" takes 1.4 ms longer on NVIDIA's cards.
        .tuning_mode(vk::VideoEncodeTuningModeKHR::LOW_LATENCY);
    let profile = vk::VideoProfileInfoKHR::default()
        .video_codec_operation(vk::VideoCodecOperationFlagsKHR::ENCODE_H264)
        .chroma_subsampling(vk::VideoChromaSubsamplingFlagsKHR::TYPE_420)
        .luma_bit_depth(vk::VideoComponentBitDepthFlagsKHR::TYPE_8)
        .chroma_bit_depth(vk::VideoComponentBitDepthFlagsKHR::TYPE_8)
        .push_next(&mut h264)
        .push_next(&mut usage);
    use_it(&profile)
}

impl Encoder {
    pub fn new(gpu: &Gpu, format: VideoFormat, bits_per_second: u32) -> Result<Self> {
        with_profile(|profile| unsafe { Self::with(gpu, format, bits_per_second, profile) })
    }

    unsafe fn with(
        gpu: &Gpu,
        format: VideoFormat,
        bits_per_second: u32,
        profile: &vk::VideoProfileInfoKHR,
    ) -> Result<Self> {
        let device = &gpu.device;
        let size = vk::Extent2D {
            width: format.width,
            height: format.height,
        };
        // Encoders work in blocks of 16 pixels.
        let coded = vk::Extent2D {
            width: size.width.next_multiple_of(16),
            height: size.height.next_multiple_of(16),
        };
        unsafe {
            let mut h264 = vk::VideoEncodeH264CapabilitiesKHR::default();
            let mut encode = vk::VideoEncodeCapabilitiesKHR::default();
            let mut can = vk::VideoCapabilitiesKHR::default()
                .push_next(&mut encode)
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
                "the encoder can't handle {}x{}",
                size.width,
                size.height
            );
            let (version, alignment) = (can.std_header_version, can.min_bitstream_buffer_size_alignment);
            ensure!(
                encode
                    .rate_control_modes
                    .contains(vk::VideoEncodeRateControlModeFlagsKHR::CBR),
                "the encoder can't keep a bitrate"
            );

            let settings = vk::VideoSessionCreateInfoKHR::default()
                .queue_family_index(gpu.encode.family)
                .video_profile(profile)
                .picture_format(NV12)
                .reference_picture_format(NV12)
                .max_coded_extent(coded)
                .max_dpb_slots(SLOTS)
                .max_active_reference_pictures(1)
                .std_header_version(&version);
            let mut session = vk::VideoSessionKHR::null();
            let video = gpu.video.fp();
            check((video.create_video_session_khr)(
                device.handle(),
                &settings,
                null(),
                &mut session,
            ))?;
            let memories = bind_memory(gpu, session)?;
            let parameters = create_parameters(gpu, session, size, coded, format.fps)?;
            let header = read_header(gpu, parameters)?;

            let profiles = [*profile];
            let picture = |usage, layers| {
                let mut list = vk::VideoProfileListInfoKHR::default().profiles(&profiles);
                Image::new(
                    gpu,
                    vk::ImageCreateInfo::default()
                        .format(NV12)
                        .extent(coded.into())
                        .array_layers(layers)
                        .usage(usage)
                        .push_next(&mut list),
                )
            };
            let source = picture(
                vk::ImageUsageFlags::VIDEO_ENCODE_SRC_KHR | vk::ImageUsageFlags::TRANSFER_DST,
                1,
            )?;
            let references = picture(vk::ImageUsageFlags::VIDEO_ENCODE_DPB_KHR, SLOTS)?;
            // No encoded picture is larger than the raw one.
            let raw = u64::from(coded.width) * u64::from(coded.height) * 3 / 2;
            let mut list = vk::VideoProfileListInfoKHR::default().profiles(&profiles);
            let output = Buffer::new(
                gpu,
                raw.next_multiple_of(alignment.max(1)),
                vk::BufferUsageFlags::VIDEO_ENCODE_DST_KHR,
                Some(&mut list),
            )?;
            let mut feedback = vk::QueryPoolVideoEncodeFeedbackCreateInfoKHR::default().encode_feedback_flags(
                vk::VideoEncodeFeedbackFlagsKHR::BITSTREAM_BUFFER_OFFSET
                    | vk::VideoEncodeFeedbackFlagsKHR::BITSTREAM_BYTES_WRITTEN,
            );
            let mut asked = *profile;
            feedback.p_next = (&raw mut asked).cast();
            let mut settings = vk::QueryPoolCreateInfo::default()
                .query_type(vk::QueryType::VIDEO_ENCODE_FEEDBACK_KHR)
                .query_count(1);
            settings.p_next = (&raw const feedback).cast();
            let query = device.create_query_pool(&settings, None)?;
            Ok(Self {
                format,
                bits_per_second,
                current_bits_per_second: None,
                session,
                parameters,
                memories,
                query,
                ready: device.create_semaphore(&vk::SemaphoreCreateInfo::default(), None)?,
                header,
                source,
                references,
                output,
                converter: Converter::new(gpu, coded, size)?,
                converting: Commands::new(gpu, gpu.compute.family)?,
                encoding: Commands::new(gpu, gpu.encode.family)?,
                number: 0,
                keyframes: 0,
                has_reference: false,
                has_source: false,
                gpu: gpu.clone(),
            })
        }
    }

    pub fn format(&self) -> VideoFormat {
        self.format
    }

    /// Takes effect with the next picture.
    pub fn set_bits_per_second(&mut self, bits_per_second: u32) {
        self.bits_per_second = bits_per_second;
    }

    /// Waits for the encoded picture. A keyframe can be decoded without any earlier picture. Only the changed areas
    /// are read. Without changes, this makes the last picture sharper.
    pub fn encode(&mut self, picture: &Image, changes: &Changes, keyframe: bool) -> Result<Vec<u8>> {
        let keyframe = keyframe || !self.has_reference;
        if keyframe {
            self.number = 0;
            self.keyframes = self.keyframes.wrapping_add(1);
        }
        let result = self.run(picture, changes, keyframe);
        // After an error the next picture has to start over.
        self.has_reference = result.is_ok();
        self.has_source = result.is_ok();
        if result.is_ok() {
            self.number += 1;
        } else {
            self.current_bits_per_second = None;
        }
        result
    }

    fn run(&mut self, picture: &Image, changes: &Changes, keyframe: bool) -> Result<Vec<u8>> {
        let gpu = &self.gpu;
        let converts = !self.has_source || !changes.is_empty();
        if converts {
            self.converting.record(|_, commands| {
                self.converter
                    .record(commands, picture, &self.source, changes, !self.has_source);
            })?;
        }
        self.encoding
            .record(|device, commands| unsafe { self.write_commands(device, commands, keyframe) })?;
        self.current_bits_per_second = Some(self.bits_per_second);

        let ready = [vk::SemaphoreSubmitInfo::default()
            .semaphore(self.ready)
            .stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)];
        let list = |commands: &Commands| [vk::CommandBufferSubmitInfo::default().command_buffer(commands.buffer)];
        let (converting, encoding) = (list(&self.converting), list(&self.encoding));
        if converts {
            gpu.submit(
                &gpu.compute,
                &vk::SubmitInfo2::default()
                    .command_buffer_infos(&converting)
                    .signal_semaphore_infos(&ready),
                self.converting.done,
            )?;
        }
        gpu.submit(
            &gpu.encode,
            &vk::SubmitInfo2::default()
                .command_buffer_infos(&encoding)
                .wait_semaphore_infos(if converts { &ready } else { &[] }),
            self.encoding.done,
        )?;
        if converts {
            self.converting.wait()?;
        }
        self.encoding.wait()?;

        // Where the picture starts, its length, and whether it worked.
        let mut feedback = [[0i32; 3]];
        unsafe {
            gpu.device
                .get_query_pool_results(self.query, 0, &mut feedback, vk::QueryResultFlags::WITH_STATUS_KHR)?
        };
        let [offset, length, status] = feedback[0];
        ensure!(status > 0, "the encoder failed with {status}");
        let data = self
            .output
            .read(offset as usize, length as usize)
            .context("the encoder's answer makes no sense")?;
        Ok(match keyframe {
            true => [&self.header, data].concat(),
            false => data.to_vec(),
        })
    }

    unsafe fn write_commands(&self, device: &ash::Device, commands: vk::CommandBuffer, keyframe: bool) {
        let video = self.gpu.video.fp();
        let references = self.references.handle;
        let dpb = vk::ImageLayout::VIDEO_ENCODE_DPB_KHR;
        // Slots take turns.
        let setup = self.number % SLOTS;
        let before = (self.number + 1) % SLOTS;
        let kind = |keyframe| match keyframe {
            true => StdVideoH264PictureType_STD_VIDEO_H264_PICTURE_TYPE_IDR,
            false => StdVideoH264PictureType_STD_VIDEO_H264_PICTURE_TYPE_P,
        };
        let about = |number: u32| StdVideoEncodeH264ReferenceInfo {
            primary_pic_type: kind(number == 0),
            FrameNum: number % (1 << NUMBER_BITS),
            PicOrderCnt: order(number),
            ..unsafe { std::mem::zeroed() }
        };
        let (new, old) = (about(self.number), about(self.number.saturating_sub(1)));
        let mut new_info = vk::VideoEncodeH264DpbSlotInfoKHR::default().std_reference_info(&new);
        let mut old_info = vk::VideoEncodeH264DpbSlotInfoKHR::default().std_reference_info(&old);
        let size = self.references.size;
        let resource = |view| {
            vk::VideoPictureResourceInfoKHR::default()
                .coded_extent(size)
                .image_view_binding(view)
        };
        let new_picture = resource(self.references.views[setup as usize]);
        let old_picture = resource(self.references.views[before as usize]);
        let new_slot = vk::VideoReferenceSlotInfoKHR::default()
            .slot_index(setup as i32)
            .picture_resource(&new_picture)
            .push_next(&mut new_info);
        let old_slot = vk::VideoReferenceSlotInfoKHR::default()
            .slot_index(before as i32)
            .picture_resource(&old_picture)
            .push_next(&mut old_info);
        let old_slots: &[_] = if keyframe { &[] } else { &[old_slot] };
        // At the start, the slot that is about to be written holds nothing yet.
        let mut bound = vec![new_slot.slot_index(-1)];
        bound.extend(old_slots);

        unsafe {
            device.cmd_reset_query_pool(commands, self.query, 0, 1);
            if self.current_bits_per_second.is_none() {
                let undefined = vk::ImageLayout::UNDEFINED;
                change_layout(device, commands, references, whole(0, SLOTS), undefined, dpb);
            } else {
                change_layout(device, commands, references, whole(0, SLOTS), dpb, dpb);
            }

            // The start has to repeat what the card already knows.
            self.with_rate(self.current_bits_per_second, |rate| {
                let mut start = vk::VideoBeginCodingInfoKHR::default()
                    .video_session(self.session)
                    .video_session_parameters(self.parameters)
                    .reference_slots(&bound);
                if let Some(rate) = rate {
                    start.p_next = std::ptr::from_ref(rate).cast();
                }
                (video.cmd_begin_video_coding_khr)(commands, &start);
            });
            if self.current_bits_per_second != Some(self.bits_per_second) {
                self.with_rate(Some(self.bits_per_second), |rate| {
                    let mut flags = vk::VideoCodingControlFlagsKHR::ENCODE_RATE_CONTROL;
                    let mut quality = vk::VideoEncodeQualityLevelInfoKHR::default().quality_level(0);
                    let rate = rate.expect("just given");
                    let mut control = vk::VideoCodingControlInfoKHR {
                        p_next: std::ptr::from_ref(rate).cast(),
                        ..Default::default()
                    };
                    if self.current_bits_per_second.is_none() {
                        flags |= vk::VideoCodingControlFlagsKHR::RESET;
                        flags |= vk::VideoCodingControlFlagsKHR::ENCODE_QUALITY_LEVEL;
                        quality.p_next = control.p_next.cast_mut().cast();
                        control.p_next = (&raw const quality).cast();
                    }
                    (video.cmd_control_video_coding_khr)(commands, &control.flags(flags));
                });
            }

            let mut lists: StdVideoEncodeH264ReferenceListsInfo = std::mem::zeroed();
            lists.RefPicList0 = [NO_PICTURE; 32];
            lists.RefPicList1 = lists.RefPicList0;
            if !keyframe {
                lists.RefPicList0[0] = before as u8;
            }
            let mut about: StdVideoEncodeH264PictureInfo = std::mem::zeroed();
            about.flags.set_is_reference(1);
            about.flags.set_IdrPicFlag(u32::from(keyframe));
            about.idr_pic_id = self.keyframes;
            about.primary_pic_type = kind(keyframe);
            about.frame_num = new.FrameNum;
            about.PicOrderCnt = new.PicOrderCnt;
            about.pRefLists = &lists;
            let mut slice: StdVideoEncodeH264SliceHeader = std::mem::zeroed();
            slice.slice_type = match keyframe {
                true => StdVideoH264SliceType_STD_VIDEO_H264_SLICE_TYPE_I,
                false => StdVideoH264SliceType_STD_VIDEO_H264_SLICE_TYPE_P,
            };
            let slices = [vk::VideoEncodeH264NaluSliceInfoKHR::default().std_slice_header(&slice)];
            let mut h264 = vk::VideoEncodeH264PictureInfoKHR::default()
                .nalu_slice_entries(&slices)
                .std_picture_info(&about);
            let encode = vk::VideoEncodeInfoKHR::default()
                .dst_buffer(self.output.handle)
                .dst_buffer_range(self.output.size)
                .src_picture_resource(resource(self.source.views[0]))
                .setup_reference_slot(&new_slot)
                .reference_slots(old_slots)
                .push_next(&mut h264);
            device.cmd_begin_query(commands, self.query, 0, vk::QueryControlFlags::empty());
            (self.gpu.encoding.fp().cmd_encode_video_khr)(commands, &encode);
            device.cmd_end_query(commands, self.query, 0);
            (video.cmd_end_video_coding_khr)(commands, &vk::VideoEndCodingInfoKHR::default());

            let readable = [vk::MemoryBarrier2::default()
                .src_stage_mask(vk::PipelineStageFlags2::VIDEO_ENCODE_KHR)
                .src_access_mask(vk::AccessFlags2::VIDEO_ENCODE_WRITE_KHR)
                .dst_stage_mask(vk::PipelineStageFlags2::HOST)
                .dst_access_mask(vk::AccessFlags2::HOST_READ)];
            device.cmd_pipeline_barrier2(commands, &vk::DependencyInfo::default().memory_barriers(&readable));
        }
    }

    fn with_rate(&self, bits_per_second: Option<u32>, use_it: impl FnOnce(Option<&vk::VideoEncodeRateControlInfoKHR>)) {
        let Some(bits) = bits_per_second.map(u64::from) else {
            return use_it(None);
        };
        let mut layer_h264 = vk::VideoEncodeH264RateControlLayerInfoKHR::default();
        let layers = [vk::VideoEncodeRateControlLayerInfoKHR::default()
            .average_bitrate(bits)
            .max_bitrate(bits)
            .frame_rate_numerator(self.format.fps)
            .frame_rate_denominator(1)
            .push_next(&mut layer_h264)];
        let h264 = vk::VideoEncodeH264RateControlInfoKHR::default()
            .flags(vk::VideoEncodeH264RateControlFlagsKHR::REFERENCE_PATTERN_FLAT)
            .gop_frame_count(u32::MAX)
            .idr_period(u32::MAX)
            .temporal_layer_count(1);
        // No picture may take much longer to send than the time until the next one.
        let frame = (1000 / self.format.fps.max(1)).max(1);
        let mut rate = vk::VideoEncodeRateControlInfoKHR::default()
            .rate_control_mode(vk::VideoEncodeRateControlModeFlagsKHR::CBR)
            .layers(&layers)
            .virtual_buffer_size_in_ms(frame * 2)
            .initial_virtual_buffer_size_in_ms(frame);
        rate.p_next = (&raw const h264).cast();
        use_it(Some(&rate));
    }
}

/// The order in which pictures are shown, which counts in steps of two.
fn order(number: u32) -> i32 {
    ((number * 2) % (1 << NUMBER_BITS)) as i32
}

impl Drop for Encoder {
    fn drop(&mut self) {
        let (device, video) = (&self.gpu.device, self.gpu.video.fp());
        unsafe {
            let _ = device.device_wait_idle();
            device.destroy_semaphore(self.ready, None);
            device.destroy_query_pool(self.query, None);
            (video.destroy_video_session_parameters_khr)(device.handle(), self.parameters, null());
            (video.destroy_video_session_khr)(device.handle(), self.session, null());
            for memory in &self.memories {
                device.free_memory(*memory, None);
            }
        }
    }
}

unsafe fn bind_memory(gpu: &Gpu, session: vk::VideoSessionKHR) -> Result<Vec<vk::DeviceMemory>> {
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
            let memory = allocate_on_card(gpu, need.memory_requirements)?;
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

unsafe fn create_parameters(
    gpu: &Gpu,
    session: vk::VideoSessionKHR,
    size: vk::Extent2D,
    coded: vk::Extent2D,
    fps: u32,
) -> Result<vk::VideoSessionParametersKHR> {
    unsafe {
        let mut display: StdVideoH264SequenceParameterSetVui = std::mem::zeroed();
        display.flags.set_video_signal_type_present_flag(1);
        display.flags.set_color_description_present_flag(1);
        display.video_format = 5; // Not specified.
        // BT.709 for all three.
        display.colour_primaries = 1;
        display.transfer_characteristics = 1;
        display.matrix_coefficients = 1;
        display.flags.set_timing_info_present_flag(1);
        display.num_units_in_tick = 1;
        display.time_scale = fps * 2;
        // Lets decoders show every picture at once.
        display.flags.set_bitstream_restriction_flag(1);
        display.max_num_reorder_frames = 0;
        display.max_dec_frame_buffering = 1;

        let mut stream: StdVideoH264SequenceParameterSet = std::mem::zeroed();
        stream.flags.set_direct_8x8_inference_flag(1);
        stream.flags.set_frame_mbs_only_flag(1);
        stream.flags.set_vui_parameters_present_flag(1);
        stream.profile_idc = StdVideoH264ProfileIdc_STD_VIDEO_H264_PROFILE_IDC_HIGH;
        stream.level_idc = StdVideoH264LevelIdc_STD_VIDEO_H264_LEVEL_IDC_5_2;
        stream.chroma_format_idc = StdVideoH264ChromaFormatIdc_STD_VIDEO_H264_CHROMA_FORMAT_IDC_420;
        stream.log2_max_frame_num_minus4 = (NUMBER_BITS - 4) as u8;
        stream.pic_order_cnt_type = StdVideoH264PocType_STD_VIDEO_H264_POC_TYPE_0;
        stream.log2_max_pic_order_cnt_lsb_minus4 = (NUMBER_BITS - 4) as u8;
        stream.max_num_ref_frames = 1;
        stream.pic_width_in_mbs_minus1 = coded.width / 16 - 1;
        stream.pic_height_in_map_units_minus1 = coded.height / 16 - 1;
        // Counted in steps of two pixels.
        stream.frame_crop_right_offset = (coded.width - size.width) / 2;
        stream.frame_crop_bottom_offset = (coded.height - size.height) / 2;
        stream.flags.set_frame_cropping_flag(u32::from(coded != size));
        stream.pSequenceParameterSetVui = &display;

        let mut picture: StdVideoH264PictureParameterSet = std::mem::zeroed();
        picture.flags.set_transform_8x8_mode_flag(1);
        picture.flags.set_entropy_coding_mode_flag(1);
        picture.flags.set_deblocking_filter_control_present_flag(1);

        let (streams, pictures) = ([stream], [picture]);
        let add = vk::VideoEncodeH264SessionParametersAddInfoKHR::default()
            .std_sp_ss(&streams)
            .std_pp_ss(&pictures);
        let mut h264 = vk::VideoEncodeH264SessionParametersCreateInfoKHR::default()
            .max_std_sps_count(1)
            .max_std_pps_count(1)
            .parameters_add_info(&add);
        let mut quality = vk::VideoEncodeQualityLevelInfoKHR::default().quality_level(0);
        let settings = vk::VideoSessionParametersCreateInfoKHR::default()
            .video_session(session)
            .push_next(&mut h264)
            .push_next(&mut quality);
        let mut parameters = vk::VideoSessionParametersKHR::null();
        let create = gpu.video.fp().create_video_session_parameters_khr;
        check(create(gpu.device.handle(), &settings, null(), &mut parameters))?;
        Ok(parameters)
    }
}

unsafe fn read_header(gpu: &Gpu, parameters: vk::VideoSessionParametersKHR) -> Result<Vec<u8>> {
    let mut h264 = vk::VideoEncodeH264SessionParametersGetInfoKHR::default()
        .write_std_sps(true)
        .write_std_pps(true);
    let mut about = vk::VideoEncodeSessionParametersGetInfoKHR::default().video_session_parameters(parameters);
    about.p_next = (&raw mut h264).cast();
    let read = gpu.encoding.fp().get_encoded_video_session_parameters_khr;
    let (device, mut size) = (gpu.device.handle(), 0);
    unsafe {
        let nothing = std::ptr::null_mut();
        check(read(device, &about, nothing, &mut size, std::ptr::null_mut()))?;
        let mut header = vec![0; size];
        check(read(device, &about, nothing, &mut size, header.as_mut_ptr().cast()))?;
        header.truncate(size);
        Ok(header)
    }
}
