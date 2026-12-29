use anyhow::{Context, Result};
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D10::ID3D10Multithread;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::core::Interface;

/// A graphics card. Clones share it, and every thread may use them.
#[derive(Clone)]
pub struct Gpu {
    pub(crate) device: ID3D11Device,
    pub(crate) context: ID3D11DeviceContext,
}

impl Gpu {
    /// The card Windows prefers, for showing video.
    pub fn preferred() -> Result<Self> {
        let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1()? };
        Self::new(&unsafe { factory.EnumAdapters1(0) }.context("there is no graphics card")?)
    }

    pub(crate) fn new(adapter: &IDXGIAdapter1) -> Result<Self> {
        let (mut device, mut context) = (None, None);
        unsafe {
            D3D11CreateDevice(
                adapter,
                D3D_DRIVER_TYPE_UNKNOWN,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                Some(&[D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0]),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )?;
        }
        let (device, context) = (device.context("no device")?, context.context("no context")?);
        unsafe {
            // Media Foundation uses the device from its own threads.
            let _ = context.cast::<ID3D10Multithread>()?.SetMultithreadProtected(true);
            device.cast::<IDXGIDevice1>()?.SetMaximumFrameLatency(1)?;
        }
        Ok(Self { device, context })
    }

    pub(crate) fn adapter(&self) -> Result<IDXGIAdapter> {
        Ok(unsafe { self.device.cast::<IDXGIDevice>()?.GetAdapter()? })
    }

    pub(crate) fn texture(
        &self,
        (width, height): (u32, u32),
        format: DXGI_FORMAT,
        uses: D3D11_BIND_FLAG,
    ) -> Result<ID3D11Texture2D> {
        let description = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: uses.0 as u32,
            ..Default::default()
        };
        let mut texture = None;
        unsafe { self.device.CreateTexture2D(&description, None, Some(&mut texture))? };
        texture.context("no texture")
    }
}
