use std::ffi::{CStr, CString};
use std::ptr::null_mut;

use anyhow::{Result, bail};
use ffmpeg_sys_next::*;
use windows::Win32::Graphics::Direct3D11::{D3D11_BIND_RENDER_TARGET, D3D11_BOX, ID3D11Texture2D};
use windows::core::Interface;

use crate::gpu::Gpu;

// The bindings leave these out. Copied from libavutil/hwcontext_d3d11va.h.
#[repr(C)]
struct D3d11Device {
    device: *mut std::ffi::c_void,
    // The rest stays zero and FFmpeg fills it in.
}

#[repr(C)]
struct D3d11Frames {
    texture: *mut std::ffi::c_void,
    bind_flags: u32,
}

const AGAIN: i32 = -11;

fn check(code: i32) -> Result<i32> {
    if code >= 0 {
        return Ok(code);
    }
    let mut text = [0; 256];
    unsafe { av_strerror(code, text.as_mut_ptr(), text.len()) };
    bail!("FFmpeg: {}", unsafe { CStr::from_ptr(text.as_ptr()) }.to_string_lossy())
}

unsafe fn device_context(gpu: &Gpu) -> Result<*mut AVBufferRef> {
    unsafe {
        let context = av_hwdevice_ctx_alloc(AVHWDeviceType::AV_HWDEVICE_TYPE_D3D11VA);
        let hardware = (*context).data.cast::<AVHWDeviceContext>();
        (*(*hardware).hwctx.cast::<D3d11Device>()).device = gpu.device.clone().into_raw();
        check(av_hwdevice_ctx_init(context))?;
        Ok(context)
    }
}

pub struct Encoder {
    gpu: Gpu,
    codec: *mut AVCodecContext,
    packet: *mut AVPacket,
}

// Used by one thread at a time.
unsafe impl Send for Encoder {}

impl Encoder {
    pub fn new(gpu: Gpu, (width, height): (u32, u32), fps: u32, bits_per_second: i64) -> Result<Self> {
        unsafe {
            let device = device_context(&gpu)?;
            let frames = av_hwframe_ctx_alloc(device);
            let settings = (*frames).data.cast::<AVHWFramesContext>();
            (*settings).format = AVPixelFormat::AV_PIX_FMT_D3D11;
            (*settings).sw_format = AVPixelFormat::AV_PIX_FMT_BGRA;
            (*settings).width = width as i32;
            (*settings).height = height as i32;
            (*(*settings).hwctx.cast::<D3d11Frames>()).bind_flags = D3D11_BIND_RENDER_TARGET.0 as u32;
            check(av_hwframe_ctx_init(frames))?;

            let name = avcodec_find_encoder_by_name(c"h264_nvenc".as_ptr());
            if name.is_null() {
                bail!("this FFmpeg has no h264_nvenc");
            }
            let codec = avcodec_alloc_context3(name);
            (*codec).width = width as i32;
            (*codec).height = height as i32;
            (*codec).pix_fmt = AVPixelFormat::AV_PIX_FMT_D3D11;
            (*codec).time_base = AVRational {
                num: 1,
                den: fps as i32,
            };
            (*codec).framerate = AVRational {
                num: fps as i32,
                den: 1,
            };
            (*codec).bit_rate = bits_per_second;
            (*codec).rc_max_rate = bits_per_second;
            (*codec).rc_buffer_size = (bits_per_second / fps as i64) as i32;
            (*codec).max_b_frames = 0;
            (*codec).gop_size = i32::MAX;
            (*codec).hw_frames_ctx = frames;
            for (key, value) in [
                ("preset", "p2"),
                ("tune", "ull"),
                ("rc", "cbr"),
                ("zerolatency", "1"),
                ("delay", "0"),
                ("forced-idr", "1"),
                ("rc-lookahead", "0"),
            ] {
                let (key, value) = (CString::new(key)?, CString::new(value)?);
                check(av_opt_set((*codec).priv_data, key.as_ptr(), value.as_ptr(), 0))?;
            }
            check(avcodec_open2(codec, name, null_mut()))?;
            Ok(Self {
                gpu,
                codec,
                packet: av_packet_alloc(),
            })
        }
    }

    pub fn encode(
        &mut self,
        texture: &ID3D11Texture2D,
        frame_id: u32,
        keyframe: bool,
    ) -> Result<Option<(u32, Vec<u8>)>> {
        unsafe {
            let mut frame = av_frame_alloc();
            check(av_hwframe_get_buffer((*self.codec).hw_frames_ctx, frame, 0))?;
            let target = (*frame).data[0].cast::<std::ffi::c_void>();
            let target = ID3D11Texture2D::from_raw_borrowed(&target).expect("pool texture");
            let area = D3D11_BOX {
                left: 0,
                top: 0,
                front: 0,
                right: (*self.codec).width as u32,
                bottom: (*self.codec).height as u32,
                back: 1,
            };
            let slice = (*frame).data[1] as usize as u32;
            self.gpu
                .context
                .CopySubresourceRegion(target, slice, 0, 0, 0, texture, 0, Some(&area));
            (*frame).pts = frame_id as i64;
            if keyframe {
                (*frame).pict_type = AVPictureType::AV_PICTURE_TYPE_I;
            }
            let sent = avcodec_send_frame(self.codec, frame);
            av_frame_free(&mut frame);
            check(sent)?;
            match avcodec_receive_packet(self.codec, self.packet) {
                AGAIN => return Ok(None),
                code => check(code)?,
            };
            let data = std::slice::from_raw_parts((*self.packet).data, (*self.packet).size as usize).to_vec();
            let id = (*self.packet).pts as u32;
            av_packet_unref(self.packet);
            Ok(Some((id, data)))
        }
    }
}

unsafe extern "C" fn choose_d3d11(_: *mut AVCodecContext, _: *const AVPixelFormat) -> AVPixelFormat {
    AVPixelFormat::AV_PIX_FMT_D3D11
}

pub struct Decoder {
    codec: *mut AVCodecContext,
    packet: *mut AVPacket,
    frame: *mut AVFrame,
}

unsafe impl Send for Decoder {}

impl Decoder {
    pub fn new(gpu: &Gpu) -> Result<Self> {
        unsafe {
            let name = avcodec_find_decoder(AVCodecID::AV_CODEC_ID_H264);
            let codec = avcodec_alloc_context3(name);
            (*codec).hw_device_ctx = device_context(gpu)?;
            (*codec).get_format = Some(choose_d3d11);
            (*codec).flags |= AV_CODEC_FLAG_LOW_DELAY as i32;
            (*codec).thread_count = 1;
            check(avcodec_open2(codec, name, null_mut()))?;
            Ok(Self {
                codec,
                packet: av_packet_alloc(),
                frame: av_frame_alloc(),
            })
        }
    }

    /// Decodes one frame and hands over its texture, the slice in it, and its number.
    pub fn decode(
        &mut self,
        id: u32,
        data: &[u8],
        mut show: impl FnMut(&ID3D11Texture2D, u32, u32) -> Result<()>,
    ) -> Result<()> {
        unsafe {
            check(av_new_packet(self.packet, data.len() as i32))?;
            std::ptr::copy_nonoverlapping(data.as_ptr(), (*self.packet).data, data.len());
            (*self.packet).pts = id as i64;
            let sent = avcodec_send_packet(self.codec, self.packet);
            av_packet_unref(self.packet);
            check(sent)?;
            loop {
                match avcodec_receive_frame(self.codec, self.frame) {
                    AGAIN => return Ok(()),
                    code => check(code)?,
                };
                let texture = (*self.frame).data[0].cast::<std::ffi::c_void>();
                let texture = ID3D11Texture2D::from_raw_borrowed(&texture).expect("decoded texture");
                let result = show(texture, (*self.frame).data[1] as usize as u32, (*self.frame).pts as u32);
                av_frame_unref(self.frame);
                result?;
            }
        }
    }
}
