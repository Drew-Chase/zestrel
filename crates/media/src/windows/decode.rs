use std::mem::ManuallyDrop;

use anyhow::{Context, Result};
use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::core::Interface;

use super::foundation;
use super::gpu::Gpu;
use crate::VideoFormat;

/// Turns H.264 back into pictures on the graphics card.
pub struct Decoder {
    transform: IMFTransform,
    number: u32,
    format: VideoFormat,
    _manager: IMFDXGIDeviceManager,
}

// Media Foundation's objects may be used from any thread.
unsafe impl Send for Decoder {}

/// A decoded picture, which lies in one slice of a larger texture.
pub struct Picture {
    pub(crate) texture: ID3D11Texture2D,
    pub(crate) slice: u32,
    /// Keeps the decoder from reusing the texture.
    _sample: IMFSample,
}

impl Decoder {
    pub fn new(gpu: &Gpu, format: VideoFormat) -> Result<Self> {
        foundation::start()?;
        unsafe {
            let transform: IMFTransform = CoCreateInstance(&CMSH264DecoderMFT, None, CLSCTX_INPROC_SERVER)?;
            let manager = foundation::share_gpu(gpu, &transform)?;
            // Hands pictures over at once instead of waiting for later ones.
            transform.GetAttributes()?.SetUINT32(&MF_LOW_LATENCY, 1)?;
            transform.SetInputType(0, &foundation::media_type(&MFVideoFormat_H264, format)?, 0)?;
            let decoder = Self {
                transform,
                number: 0,
                format,
                _manager: manager,
            };
            decoder.choose_output()?;
            decoder
                .transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            Ok(decoder)
        }
    }

    fn choose_output(&self) -> Result<()> {
        unsafe {
            for index in 0.. {
                let kind = self.transform.GetOutputAvailableType(0, index)?;
                if kind.GetGUID(&MF_MT_SUBTYPE)? == MFVideoFormat_NV12 {
                    return Ok(self.transform.SetOutputType(0, &kind, 0)?);
                }
            }
        }
        unreachable!("the list of formats ends with an error")
    }

    /// Returns the newest picture, if there is one yet.
    pub fn decode(&mut self, data: &[u8]) -> Result<Option<Picture>> {
        self.number = self.number.wrapping_add(1);
        unsafe {
            let buffer = MFCreateMemoryBuffer(u32::try_from(data.len())?)?;
            let mut start = std::ptr::null_mut();
            buffer.Lock(&mut start, None, None)?;
            std::ptr::copy_nonoverlapping(data.as_ptr(), start, data.len());
            buffer.Unlock()?;
            buffer.SetCurrentLength(data.len() as u32)?;
            let sample = foundation::sample(&buffer, self.number, self.format.fps)?;
            self.transform.ProcessInput(0, &sample, 0)?;
        }
        let mut newest = None;
        while let Some(picture) = self.output()? {
            newest = Some(picture);
        }
        Ok(newest)
    }

    fn output(&mut self) -> Result<Option<Picture>> {
        loop {
            // With a graphics card, the decoder brings its own textures.
            let mut buffer = MFT_OUTPUT_DATA_BUFFER::default();
            let (result, sample) = unsafe {
                let result = self
                    .transform
                    .ProcessOutput(0, std::slice::from_mut(&mut buffer), &mut 0);
                ManuallyDrop::drop(&mut buffer.pEvents);
                (result, ManuallyDrop::take(&mut buffer.pSample))
            };
            match result {
                Err(error) if error.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(None),
                Err(error) if error.code() == MF_E_TRANSFORM_STREAM_CHANGE => self.choose_output()?,
                Err(error) => return Err(error.into()),
                Ok(()) => {
                    let sample = sample.context("the decoder gave nothing")?;
                    unsafe {
                        let buffer: IMFDXGIBuffer = sample.GetBufferByIndex(0)?.cast()?;
                        let mut texture: Option<ID3D11Texture2D> = None;
                        buffer.GetResource(&ID3D11Texture2D::IID, (&raw mut texture).cast())?;
                        return Ok(Some(Picture {
                            texture: texture.context("the picture isn't on the graphics card")?,
                            slice: buffer.GetSubresourceIndex()?,
                            _sample: sample,
                        }));
                    }
                }
            }
        }
    }
}
