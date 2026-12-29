//! What the encoder and the decoder share: both are "transforms" of Media Foundation.

use std::sync::OnceLock;

use anyhow::{Context, Result, anyhow};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};

use super::gpu::Gpu;
use crate::VideoFormat;

/// Must run on every thread that uses Media Foundation.
pub fn start() -> Result<()> {
    static STARTED: OnceLock<windows::core::Result<()>> = OnceLock::new();
    unsafe {
        // Fails when the thread already chose a mode, which works too.
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        STARTED
            .get_or_init(|| MFStartup(MF_VERSION, MFSTARTUP_LITE))
            .clone()
            .map_err(|error| anyhow!("Windows' media features are missing: {error}"))
    }
}

pub fn share_gpu(gpu: &Gpu, transform: &IMFTransform) -> Result<IMFDXGIDeviceManager> {
    unsafe {
        let (mut token, mut manager) = (0, None);
        MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
        let manager = manager.context("no device manager")?;
        manager.ResetDevice(&gpu.device, token)?;
        let address = windows::core::Interface::as_raw(&manager) as usize;
        transform.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, address)?;
        Ok(manager)
    }
}

pub fn media_type(kind: &windows::core::GUID, format: VideoFormat) -> Result<IMFMediaType> {
    let pair = |high: u32, low: u32| u64::from(high) << 32 | u64::from(low);
    unsafe {
        let media = MFCreateMediaType()?;
        media.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        media.SetGUID(&MF_MT_SUBTYPE, kind)?;
        media.SetUINT64(&MF_MT_FRAME_SIZE, pair(format.width, format.height))?;
        media.SetUINT64(&MF_MT_FRAME_RATE, pair(format.fps, 1))?;
        media.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pair(1, 1))?;
        media.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        media.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
        media.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
        Ok(media)
    }
}

/// Media Foundation counts time in steps of 100 nanoseconds. Only the order matters here.
pub fn sample(buffer: &IMFMediaBuffer, number: u32, fps: u32) -> Result<IMFSample> {
    let step = 10_000_000 / i64::from(fps.max(1));
    unsafe {
        let sample = MFCreateSample()?;
        sample.AddBuffer(buffer)?;
        sample.SetSampleTime(i64::from(number) * step)?;
        sample.SetSampleDuration(step)?;
        Ok(sample)
    }
}
