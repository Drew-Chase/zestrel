//! Scales pictures and changes their colors on the GPU's video processor.

use std::mem::ManuallyDrop;

use anyhow::{Context, Result};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_MODE_ROTATION;
use windows::core::Interface;

use super::gpu::Gpu;

/// How numbers stand for colors. Both ends must agree, or the colors shift.
#[derive(Clone, Copy)]
pub enum Colors {
    /// Computer pictures, from 0 to 255.
    Rgb,
    /// Video: BT.709, from 16 to 235.
    Video,
}

impl Colors {
    fn description(self) -> D3D11_VIDEO_PROCESSOR_COLOR_SPACE {
        // Bit 2 chooses BT.709. Bits 4 and 5 are the range: 1 is 16 to 235, 2 is 0 to 255.
        let bits = match self {
            Self::Rgb => 2 << 4,
            Self::Video => 1 << 2 | 1 << 4,
        };
        D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: bits }
    }
}

pub struct Converter {
    device: ID3D11VideoDevice,
    context: ID3D11VideoContext,
    enumerator: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
}

impl Converter {
    pub fn new(gpu: &Gpu, from: ((u32, u32), Colors), to: ((u32, u32), Colors)) -> Result<Self> {
        unsafe {
            let device: ID3D11VideoDevice = gpu.device.cast()?;
            let context: ID3D11VideoContext = gpu.context.cast()?;
            let enumerator = device.CreateVideoProcessorEnumerator(&D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
                InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                InputWidth: from.0.0,
                InputHeight: from.0.1,
                OutputWidth: to.0.0,
                OutputHeight: to.0.1,
                Usage: D3D11_VIDEO_USAGE_OPTIMAL_SPEED,
                ..Default::default()
            })?;
            let processor = device.CreateVideoProcessor(&enumerator, 0)?;
            context.VideoProcessorSetStreamFrameFormat(&processor, 0, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE);
            // Drivers may "improve" pictures otherwise, which costs time and changes text.
            context.VideoProcessorSetStreamAutoProcessingMode(&processor, 0, false);
            context.VideoProcessorSetStreamColorSpace(&processor, 0, &from.1.description());
            context.VideoProcessorSetOutputColorSpace(&processor, &to.1.description());
            // Decoders pad pictures, so only the real part is used.
            context.VideoProcessorSetStreamSourceRect(&processor, 0, true, Some(&area(from.0)));
            Ok(Self {
                device,
                context,
                enumerator,
                processor,
            })
        }
    }

    pub fn rotate(&self, rotation: DXGI_MODE_ROTATION) {
        // Both kinds of number go from 0 degrees up, but DXGI starts at 1.
        let turns = D3D11_VIDEO_PROCESSOR_ROTATION((rotation.0 - 1).max(0));
        unsafe {
            self.context
                .VideoProcessorSetStreamRotation(&self.processor, 0, turns.0 != 0, turns)
        };
    }

    /// Puts the picture into a part of the target and paints the rest black.
    pub fn place(&self, target: RECT) {
        unsafe {
            self.context
                .VideoProcessorSetStreamDestRect(&self.processor, 0, true, Some(&target))
        };
    }

    pub fn convert(&self, from: &ID3D11Texture2D, slice: u32, to: &ID3D11Texture2D) -> Result<()> {
        unsafe {
            let mut output = None;
            self.device.CreateVideoProcessorOutputView(
                to,
                &self.enumerator,
                &D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                    ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
                    ..Default::default()
                },
                Some(&mut output),
            )?;
            let mut input = None;
            self.device.CreateVideoProcessorInputView(
                from,
                &self.enumerator,
                &D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
                    FourCC: 0,
                    ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
                    Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                        Texture2D: D3D11_TEX2D_VPIV {
                            MipSlice: 0,
                            ArraySlice: slice,
                        },
                    },
                },
                Some(&mut input),
            )?;
            let mut stream = D3D11_VIDEO_PROCESSOR_STREAM {
                Enable: true.into(),
                pInputSurface: ManuallyDrop::new(input),
                ..Default::default()
            };
            let output = output.context("no output view");
            let result = output.and_then(|output| {
                let streams = std::slice::from_ref(&stream);
                Ok(self.context.VideoProcessorBlt(&self.processor, &output, 0, streams)?)
            });
            ManuallyDrop::drop(&mut stream.pInputSurface);
            result
        }
    }
}

fn area((width, height): (u32, u32)) -> RECT {
    RECT {
        left: 0,
        top: 0,
        right: width as i32,
        bottom: height as i32,
    }
}
