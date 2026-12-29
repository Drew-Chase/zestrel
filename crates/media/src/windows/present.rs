use anyhow::Result;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;

use super::convert::{Colors, Converter};
use super::decode::Picture;
use super::gpu::Gpu;

/// Shows pictures in a window of its own, without waiting for the monitor.
pub struct Presenter {
    gpu: Gpu,
    swapchain: IDXGISwapChain1,
    window: (u32, u32),
    video: (u32, u32),
    converter: Converter,
}

impl Presenter {
    /// `window` is a Win32 window handle that outlives the presenter.
    pub fn new(gpu: Gpu, window: isize, size: (u32, u32), video: (u32, u32)) -> Result<Self> {
        let size = (size.0.max(1), size.1.max(1));
        unsafe {
            let factory: IDXGIFactory2 = gpu.adapter()?.GetParent()?;
            let swapchain = factory.CreateSwapChainForHwnd(
                &gpu.device,
                HWND(window as *mut _),
                &DXGI_SWAP_CHAIN_DESC1 {
                    Width: size.0,
                    Height: size.1,
                    Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                    BufferCount: 2,
                    SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                    Flags: DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING.0 as u32,
                    ..Default::default()
                },
                None,
                None,
            )?;
            Ok(Self {
                converter: converter(&gpu, video, size)?,
                gpu,
                swapchain,
                window: size,
                video,
            })
        }
    }

    /// Follows the window's size and the video's.
    pub fn resize(&mut self, window: (u32, u32), video: (u32, u32)) -> Result<()> {
        let window = (window.0.max(1), window.1.max(1));
        if (window, video) == (self.window, self.video) {
            return Ok(());
        }
        if window != self.window {
            unsafe {
                self.swapchain.ResizeBuffers(
                    0,
                    window.0,
                    window.1,
                    DXGI_FORMAT_UNKNOWN,
                    DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING,
                )?;
            }
        }
        self.converter = converter(&self.gpu, video, window)?;
        (self.window, self.video) = (window, video);
        Ok(())
    }

    pub fn show(&self, picture: &Picture) -> Result<()> {
        unsafe {
            let target: ID3D11Texture2D = self.swapchain.GetBuffer(0)?;
            self.converter.convert(&picture.texture, picture.slice, &target)?;
            self.swapchain.Present(0, DXGI_PRESENT_ALLOW_TEARING).ok()?;
        }
        Ok(())
    }
}

fn converter(gpu: &Gpu, video: (u32, u32), window: (u32, u32)) -> Result<Converter> {
    let converter = Converter::new(gpu, (video, Colors::Video), (window, Colors::Rgb))?;
    let (left, top, width, height) = crate::placed(video, window);
    converter.place(RECT {
        left: left as i32,
        top: top as i32,
        right: (left + width) as i32,
        bottom: (top + height) as i32,
    });
    Ok(converter)
}
