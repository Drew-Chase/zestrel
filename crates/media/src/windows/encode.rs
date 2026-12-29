use std::mem::ManuallyDrop;
use std::sync::mpsc::{Receiver, channel};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use windows::Win32::Graphics::Direct3D11::{D3D11_BIND_RENDER_TARGET, ID3D11Texture2D};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_NV12;
use windows::Win32::Graphics::Dxgi::DXGI_ADAPTER_DESC;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Variant::VARIANT;
use windows::core::{GUID, Interface};

use super::capture::Grab;
use super::convert::{Colors, Converter};
use super::foundation;
use super::gpu::Gpu;
use crate::VideoFormat;

/// A working encoder answers within milliseconds. One that takes this long is stuck.
const PATIENCE: Duration = Duration::from_millis(500);
/// Pictures the encoder may still read while the next one is drawn.
const TEXTURES: usize = 3;

/// Turns pictures into H.264 on the graphics card.
pub struct Encoder {
    transform: IMFTransform,
    settings: ICodecAPI,
    events: Receiver<MF_EVENT_TYPE>,
    converter: Converter,
    textures: Vec<ID3D11Texture2D>,
    next: usize,
    /// How many pictures the encoder asked for.
    wanted: u32,
    number: u32,
    format: VideoFormat,
    _manager: IMFDXGIDeviceManager,
}

struct Events(IMFMediaEventGenerator);

// Media Foundation's objects may be used from any thread.
unsafe impl Send for Events {}
unsafe impl Send for Encoder {}

impl Encoder {
    /// `source` is the size of the pictures, which are scaled to the format.
    pub fn new(gpu: &Gpu, source: (u32, u32), format: VideoFormat, bits_per_second: u32) -> Result<Self> {
        foundation::start()?;
        unsafe {
            let transform = find(gpu)?;
            transform.GetAttributes()?.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)?;
            let manager = foundation::share_gpu(gpu, &transform)?;
            let settings: ICodecAPI = transform.cast()?;
            // Before the formats, because some encoders read these only then. Not every encoder knows all of them.
            let on = VARIANT::from(true);
            for (name, value) in [
                (CODECAPI_AVLowLatencyMode, on),
                (
                    CODECAPI_AVEncCommonRateControlMode,
                    VARIANT::from(eAVEncCommonRateControlMode_CBR.0 as u32),
                ),
                (CODECAPI_AVEncCommonMeanBitRate, VARIANT::from(bits_per_second)),
                (CODECAPI_AVEncMPVDefaultBPictureCount, VARIANT::from(0u32)),
                (CODECAPI_AVEncMPVGOPSize, VARIANT::from(u32::MAX)),
                (CODECAPI_AVEncCommonQualityVsSpeed, VARIANT::from(33u32)),
            ] {
                set(&settings, &name, &value);
            }
            let output = foundation::media_type(&MFVideoFormat_H264, format)?;
            output.SetUINT32(&MF_MT_AVG_BITRATE, bits_per_second)?;
            output.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32)?;
            transform.SetOutputType(0, &output, 0)?;
            transform.SetInputType(0, &foundation::media_type(&MFVideoFormat_NV12, format)?, 0)?;

            let events = listen(transform.cast()?);
            transform.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            transform.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;

            let size = (format.width, format.height);
            let textures = (0..TEXTURES)
                .map(|_| gpu.texture(size, DXGI_FORMAT_NV12, D3D11_BIND_RENDER_TARGET))
                .collect::<Result<_>>()?;
            Ok(Self {
                converter: Converter::new(gpu, (source, Colors::Rgb), (size, Colors::Video))?,
                transform,
                settings,
                events,
                textures,
                next: 0,
                wanted: 0,
                number: 0,
                format,
                _manager: manager,
            })
        }
    }

    pub fn format(&self) -> VideoFormat {
        self.format
    }

    /// Takes effect with the next picture.
    pub fn set_bits_per_second(&self, bits_per_second: u32) {
        set(
            &self.settings,
            &CODECAPI_AVEncCommonMeanBitRate,
            &VARIANT::from(bits_per_second),
        );
    }

    /// Waits for the encoded picture. A keyframe can be decoded without any earlier picture.
    pub fn encode(&mut self, picture: &Grab, keyframe: bool) -> Result<Vec<u8>> {
        let texture = self.textures[self.next].clone();
        self.next = (self.next + 1) % self.textures.len();
        self.converter.rotate(picture.rotation);
        self.converter.convert(&picture.texture, 0, &texture)?;
        if keyframe {
            set(&self.settings, &CODECAPI_AVEncVideoForceKeyFrame, &VARIANT::from(1u32));
        }
        let deadline = Instant::now() + PATIENCE;
        while self.wanted == 0 {
            if self.event(deadline)? == METransformNeedInput {
                self.wanted += 1;
            }
        }
        self.wanted -= 1;
        self.number = self.number.wrapping_add(1);
        unsafe {
            let buffer = MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, &texture, 0, false)?;
            // Encoders reject buffers that seem empty.
            buffer.SetCurrentLength(buffer.GetMaxLength()?)?;
            let sample = foundation::sample(&buffer, self.number, self.format.fps)?;
            self.transform.ProcessInput(0, &sample, 0)?;
        }
        loop {
            let event = self.event(deadline)?;
            if event == METransformNeedInput {
                self.wanted += 1;
            } else if event == METransformHaveOutput {
                return self.output();
            }
        }
    }

    fn event(&self, deadline: Instant) -> Result<MF_EVENT_TYPE> {
        self.events
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .context("the video encoder doesn't answer")
    }

    fn output(&mut self) -> Result<Vec<u8>> {
        unsafe {
            let info = self.transform.GetOutputStreamInfo(0)?;
            let provides = MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0;
            let sample = match info.dwFlags & provides as u32 {
                0 => {
                    let sample = MFCreateSample()?;
                    sample.AddBuffer(&MFCreateMemoryBuffer(info.cbSize)?)?;
                    Some(sample)
                }
                _ => None,
            };
            let mut buffer = MFT_OUTPUT_DATA_BUFFER {
                pSample: ManuallyDrop::new(sample),
                ..Default::default()
            };
            let result = self
                .transform
                .ProcessOutput(0, std::slice::from_mut(&mut buffer), &mut 0);
            let sample = ManuallyDrop::take(&mut buffer.pSample);
            ManuallyDrop::drop(&mut buffer.pEvents);
            result?;
            let data = sample
                .context("the encoder gave nothing")?
                .ConvertToContiguousBuffer()?;
            let (mut start, mut length) = (std::ptr::null_mut(), 0);
            data.Lock(&mut start, None, Some(&mut length))?;
            let bytes = std::slice::from_raw_parts(start, length as usize).to_vec();
            data.Unlock()?;
            Ok(bytes)
        }
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        unsafe {
            let _ = self.transform.ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0);
            // Also ends the thread that waits for events.
            if let Ok(shutdown) = self.transform.cast::<IMFShutdown>() {
                let _ = shutdown.Shutdown();
            }
        }
    }
}

fn set(settings: &ICodecAPI, name: &GUID, value: &VARIANT) {
    if let Err(error) = unsafe { settings.SetValue(name, value) } {
        tracing::debug!("the encoder has no setting {name:?}: {error}");
    }
}

/// The encoder of this graphics card. Another card's would have to copy every picture.
fn find(gpu: &Gpu) -> Result<IMFTransform> {
    let kind = |subtype| MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Video,
        guidSubtype: subtype,
    };
    unsafe {
        let DXGI_ADAPTER_DESC { AdapterLuid: luid, .. } = gpu.adapter()?.GetDesc()?;
        let mut wanted = None;
        MFCreateAttributes(&mut wanted, 1)?;
        let wanted = wanted.context("no attributes")?;
        let mut card = [0; 8];
        card[..4].copy_from_slice(&luid.LowPart.to_ne_bytes());
        card[4..].copy_from_slice(&luid.HighPart.to_ne_bytes());
        wanted.SetBlob(&MFT_ENUM_ADAPTER_LUID, &card)?;
        let (mut list, mut count) = (std::ptr::null_mut(), 0);
        MFTEnum2(
            MFT_CATEGORY_VIDEO_ENCODER,
            MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER,
            Some(&kind(MFVideoFormat_NV12)),
            Some(&kind(MFVideoFormat_H264)),
            &wanted,
            &mut list,
            &mut count,
        )?;
        let found: Vec<Option<IMFActivate>> = (0..count as usize).map(|index| list.add(index).read()).collect();
        CoTaskMemFree(Some(list.cast()));
        for activate in found.into_iter().flatten() {
            match activate.ActivateObject::<IMFTransform>() {
                Ok(transform) => return Ok(transform),
                Err(error) => tracing::warn!("a video encoder can't be used: {error}"),
            }
        }
        bail!("this computer's graphics card has no H.264 encoder")
    }
}

fn listen(events: IMFMediaEventGenerator) -> Receiver<MF_EVENT_TYPE> {
    let (sender, receiver) = channel();
    let events = Events(events);
    thread::spawn(move || {
        let Events(events) = { events };
        while let Ok(event) = unsafe { events.GetEvent(MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS(0)) } {
            let Ok(kind) = (unsafe { event.GetType() }) else { return };
            if sender.send(MF_EVENT_TYPE(kind as i32)).is_err() {
                return;
            }
        }
    });
    receiver
}
