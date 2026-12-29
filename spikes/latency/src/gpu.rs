use anyhow::{Context, Result, bail};
use windows::Win32::Foundation::{HMODULE, HWND, RECT};
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::core::{BOOL, Interface};

use crate::clock::{now_us, ticks_to_us};

/// The adapter and output that show the main display.
pub fn main_display() -> Result<(IDXGIAdapter1, IDXGIOutput1)> {
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
        for adapter_index in 0.. {
            let Ok(adapter) = factory.EnumAdapters1(adapter_index) else {
                break;
            };
            for output_index in 0.. {
                let Ok(output) = adapter.EnumOutputs(output_index) else {
                    break;
                };
                let area = output.GetDesc()?.DesktopCoordinates;
                if area.left == 0 && area.top == 0 {
                    let description = adapter.GetDesc1()?;
                    let name = String::from_utf16_lossy(&description.Description);
                    println!("display adapter: {}", name.trim_end_matches('\0'));
                    if description.VendorId != 0x10DE {
                        bail!("this test only knows NVIDIA encoders");
                    }
                    return Ok((adapter, output.cast()?));
                }
            }
        }
        bail!("no main display")
    }
}

#[derive(Clone)]
pub struct Gpu {
    pub device: ID3D11Device,
    pub context: ID3D11DeviceContext,
}

impl Gpu {
    pub fn new(adapter: &IDXGIAdapter1) -> Result<Self> {
        let (mut device, mut context) = (None, None);
        unsafe {
            D3D11CreateDevice(
                adapter,
                D3D_DRIVER_TYPE_UNKNOWN,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                Some(&[D3D_FEATURE_LEVEL_11_1]),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )?;
        }
        let (device, context) = (device.context("device")?, context.context("context")?);
        unsafe {
            let _ = context.cast::<ID3D11Multithread>()?.SetMultithreadProtected(true);
            device.cast::<IDXGIDevice1>()?.SetMaximumFrameLatency(1)?;
        }
        Ok(Self { device, context })
    }

    /// Waits until the GPU finished everything submitted so far.
    fn finish(&self) -> Result<()> {
        let mut query = None;
        let description = D3D11_QUERY_DESC {
            Query: D3D11_QUERY_EVENT,
            MiscFlags: 0,
        };
        unsafe {
            self.device.CreateQuery(&description, Some(&mut query))?;
            let query = query.context("query")?;
            self.context.End(&query);
            self.context.Flush();
            let mut done = BOOL(0);
            while !done.as_bool() {
                self.context
                    .GetData(&query, Some((&raw mut done).cast()), size_of::<BOOL>() as u32, 0)?;
                std::hint::spin_loop();
            }
        }
        Ok(())
    }
}

pub enum Source {
    Screen {
        duplication: IDXGIOutputDuplication,
        size: (u32, u32),
        holding: bool,
    },
    Pattern {
        frames: Vec<ID3D11Texture2D>,
        next: usize,
    },
}

pub const PATTERN_SIZE: (u32, u32) = (1920, 1080);
/// Colors of the test pattern's corners, as BGRA: red, green, blue, white.
pub const CORNERS: [u32; 4] = [0xFFFF0000, 0xFF00FF00, 0xFF0000FF, 0xFFFFFFFF];

impl Source {
    pub fn screen(gpu: &Gpu, output: &IDXGIOutput1) -> Result<Self> {
        let duplication = unsafe { output.DuplicateOutput(&gpu.device)? };
        let mode = unsafe { duplication.GetDesc() }.ModeDesc;
        Ok(Self::Screen {
            duplication,
            size: (mode.Width & !1, mode.Height & !1),
            holding: false,
        })
    }

    /// Colored corners around random blocks, which use up the whole bitrate like a busy game.
    pub fn pattern(gpu: &Gpu) -> Result<Self> {
        let (width, height) = PATTERN_SIZE;
        let mut seed = 0x9E37_79B9_u32;
        let mut frames = Vec::new();
        for _ in 0..16 {
            let blocks: Vec<u32> = (0..(width / 8) * (height / 8))
                .map(|_| {
                    seed ^= seed << 13;
                    seed ^= seed >> 17;
                    seed ^= seed << 5;
                    seed | 0xFF00_0000
                })
                .collect();
            let pixels: Vec<u32> = (0..height)
                .flat_map(|y| (0..width).map(move |x| (x, y)))
                .map(
                    |(x, y)| match (x < 300 || x >= width - 300, y < 200 || y >= height - 200) {
                        (true, true) => CORNERS[usize::from(x > 300) + 2 * usize::from(y > 200)],
                        _ => blocks[((y / 8) * (width / 8) + x / 8) as usize],
                    },
                )
                .collect();
            let description = D3D11_TEXTURE2D_DESC {
                Width: width,
                Height: height,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                ..Default::default()
            };
            let data = D3D11_SUBRESOURCE_DATA {
                pSysMem: pixels.as_ptr().cast(),
                SysMemPitch: width * 4,
                SysMemSlicePitch: 0,
            };
            let mut texture = None;
            unsafe {
                gpu.device
                    .CreateTexture2D(&description, Some(&data), Some(&mut texture))?
            };
            frames.push(texture.context("texture")?);
        }
        Ok(Self::Pattern { frames, next: 0 })
    }

    pub fn size(&self) -> (u32, u32) {
        match self {
            Self::Screen { size, .. } => *size,
            Self::Pattern { .. } => PATTERN_SIZE,
        }
    }

    /// The newest picture and when it was made, or `None` when the screen didn't change.
    pub fn next(&mut self) -> Result<Option<(ID3D11Texture2D, i64)>> {
        match self {
            Self::Pattern { frames, next } => {
                *next = (*next + 1) % frames.len();
                Ok(Some((frames[*next].clone(), now_us())))
            }
            Self::Screen {
                duplication, holding, ..
            } => unsafe {
                if std::mem::take(holding) {
                    duplication.ReleaseFrame()?;
                }
                let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
                let mut resource = None;
                match duplication.AcquireNextFrame(100, &mut info, &mut resource) {
                    Err(error) if error.code() == DXGI_ERROR_WAIT_TIMEOUT => return Ok(None),
                    result => result?,
                }
                *holding = true;
                if info.LastPresentTime == 0 {
                    return Ok(None); // Only the pointer moved.
                }
                let texture = resource.context("frame")?.cast()?;
                Ok(Some((texture, ticks_to_us(info.LastPresentTime))))
            },
        }
    }
}

/// Shows decoded NV12 textures in a window of its own.
pub struct Presenter {
    gpu: Gpu,
    swapchain: IDXGISwapChain1,
    video_device: ID3D11VideoDevice,
    video_context: ID3D11VideoContext,
    enumerator: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
}

impl Presenter {
    pub fn new(gpu: Gpu, window: HWND, output: (u32, u32), video: (u32, u32)) -> Result<Self> {
        unsafe {
            let factory: IDXGIFactory2 = gpu.device.cast::<IDXGIDevice>()?.GetAdapter()?.GetParent()?;
            let swapchain = factory.CreateSwapChainForHwnd(
                &gpu.device,
                window,
                &DXGI_SWAP_CHAIN_DESC1 {
                    Width: output.0,
                    Height: output.1,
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
            let video_device: ID3D11VideoDevice = gpu.device.cast()?;
            let video_context: ID3D11VideoContext = gpu.context.cast()?;
            let enumerator = video_device.CreateVideoProcessorEnumerator(&D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
                InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                InputWidth: video.0,
                InputHeight: video.1,
                OutputWidth: output.0,
                OutputHeight: output.1,
                Usage: D3D11_VIDEO_USAGE_OPTIMAL_SPEED,
                ..Default::default()
            })?;
            let processor = video_device.CreateVideoProcessor(&enumerator, 0)?;
            // The decoder pads heights to multiples of 16, so show only the real picture.
            let area = RECT {
                left: 0,
                top: 0,
                right: video.0 as i32,
                bottom: video.1 as i32,
            };
            video_context.VideoProcessorSetStreamSourceRect(&processor, 0, true, Some(&area));
            // NVENC turns BGRA into limited-range BT.601. The default guess for HD video is BT.709, which shifts colors.
            // Bits: 2 is the matrix (0 = BT.601), 4 and 5 are the range (1 = 16 to 235).
            let bt601_limited = D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: 1 << 4 };
            video_context.VideoProcessorSetStreamColorSpace(&processor, 0, &bt601_limited);
            Ok(Self {
                gpu,
                swapchain,
                video_device,
                video_context,
                enumerator,
                processor,
            })
        }
    }

    pub fn show(&self, texture: &ID3D11Texture2D, slice: u32) -> Result<()> {
        unsafe {
            let buffer: ID3D11Texture2D = self.swapchain.GetBuffer(0)?;
            let mut output = None;
            self.video_device.CreateVideoProcessorOutputView(
                &buffer,
                &self.enumerator,
                &D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                    ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
                    ..Default::default()
                },
                Some(&mut output),
            )?;
            let mut input = None;
            self.video_device.CreateVideoProcessorInputView(
                texture,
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
                pInputSurface: std::mem::ManuallyDrop::new(input),
                ..Default::default()
            };
            let blt = self.video_context.VideoProcessorBlt(
                &self.processor,
                &output.context("output view")?,
                0,
                std::slice::from_ref(&stream),
            );
            std::mem::ManuallyDrop::drop(&mut stream.pInputSurface);
            blt?;
            self.swapchain.Present(0, DXGI_PRESENT_ALLOW_TEARING).ok()?;
        }
        self.gpu.finish()
    }
}
