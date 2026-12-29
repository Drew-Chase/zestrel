use std::time::Duration;

use anyhow::{Context, Result, bail};
use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::System::StationsAndDesktops::*;
use windows::core::Interface;

use super::gpu::Gpu;
use crate::{Area, Changes};

/// A monitor that shows a part of the desktop.
#[derive(Clone)]
pub struct Display {
    adapter: IDXGIAdapter1,
    output: IDXGIOutput1,
    /// Windows' name, such as `\\.\DISPLAY1`. Stays the same while the monitor is connected.
    pub name: String,
    pub left: i32,
    pub top: i32,
    pub width: u32,
    pub height: u32,
}

impl Display {
    pub fn is_main(&self) -> bool {
        (self.left, self.top) == (0, 0)
    }
}

/// All monitors, the main one first.
pub fn displays() -> Result<Vec<Display>> {
    let mut found = Vec::new();
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
        for adapter in (0..).map_while(|index| factory.EnumAdapters1(index).ok()) {
            for output in (0..).map_while(|index| adapter.EnumOutputs(index).ok()) {
                let description = output.GetDesc()?;
                if !description.AttachedToDesktop.as_bool() {
                    continue;
                }
                let RECT {
                    left,
                    top,
                    right,
                    bottom,
                } = description.DesktopCoordinates;
                let name = String::from_utf16_lossy(&description.DeviceName);
                found.push(Display {
                    adapter: adapter.clone(),
                    output: output.cast()?,
                    name: name.trim_end_matches('\0').to_owned(),
                    left,
                    top,
                    width: (right - left).max(0) as u32,
                    height: (bottom - top).max(0) as u32,
                });
            }
        }
    }
    found.sort_by_key(|display| (!display.is_main(), display.left, display.top));
    Ok(found)
}

/// Lets this thread see and use whichever desktop is in front: the user's, the login screen, or an admin prompt.
/// The last two only work for the system itself.
fn follow_desktop() {
    unsafe {
        let access = DESKTOP_ACCESS_FLAGS(0x1000_0000); // Everything this user may do.
        let Ok(desktop) = OpenInputDesktop(DF_ALLOWOTHERACCOUNTHOOK, false, access) else {
            return;
        };
        // The thread keeps using the desktop, so its handle stays open when this works.
        if SetThreadDesktop(desktop).is_err() {
            let _ = CloseDesktop(desktop);
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PointerShape {
    pub width: u32,
    pub height: u32,
    /// The point that clicks.
    pub hot_x: u32,
    pub hot_y: u32,
    /// Blue, green, red and opacity of each pixel.
    pub pixels: Vec<u8>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CapturedPointer {
    pub is_visible: bool,
    /// Only when it changed.
    pub shape: Option<PointerShape>,
}

/// The screen at one moment.
#[derive(Clone)]
pub struct Grab {
    pub(crate) texture: ID3D11Texture2D,
    pub(crate) rotation: DXGI_MODE_ROTATION,
}

/// Watches one monitor. Belongs to the thread that made it.
pub struct Capture {
    gpu: Gpu,
    duplication: IDXGIOutputDuplication,
    /// Our own copy, so the screen can be sent again when it stands still.
    copy: ID3D11Texture2D,
    rotation: DXGI_MODE_ROTATION,
    size: (u32, u32),
    has_picture: bool,
}

pub struct Change {
    /// The areas that are new. Empty when only the pointer moved.
    pub picture: Changes,
    pub pointer: Option<CapturedPointer>,
}

impl Capture {
    pub fn new(display: &Display) -> Result<Self> {
        Self::on(Gpu::new(&display.adapter)?, display)
    }

    fn on(gpu: Gpu, display: &Display) -> Result<Self> {
        follow_desktop();
        let duplication =
            unsafe { display.output.DuplicateOutput(&gpu.device) }.context("the screen can't be captured")?;
        let description = unsafe { duplication.GetDesc() };
        // The picture isn't rotated yet, but the mode's size is.
        let turned = matches!(
            description.Rotation,
            DXGI_MODE_ROTATION_ROTATE90 | DXGI_MODE_ROTATION_ROTATE270
        );
        let size = (description.ModeDesc.Width, description.ModeDesc.Height);
        let raw = if turned { (size.1, size.0) } else { size };
        let uses = D3D11_BIND_FLAG(D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0);
        Ok(Self {
            copy: gpu.shared_texture(raw, DXGI_FORMAT_B8G8R8A8_UNORM, uses)?,
            gpu,
            duplication,
            rotation: description.Rotation,
            size: raw,
            has_picture: false,
        })
    }

    pub fn gpu(&self) -> &Gpu {
        &self.gpu
    }

    /// Of the pictures, before a rotated monitor's are turned.
    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    /// The card that shows this monitor, for encoding.
    pub fn vulkan(&self) -> Result<crate::vulkan::Gpu> {
        let luid = unsafe { self.gpu.adapter()?.GetDesc()? }.AdapterLuid;
        let mut card = [0; 8];
        card[..4].copy_from_slice(&luid.LowPart.to_ne_bytes());
        card[4..].copy_from_slice(&luid.HighPart.to_ne_bytes());
        crate::vulkan::Gpu::find(Some(card))
    }

    /// The picture for the encoder. It is always the newest one, so asking once is enough.
    pub fn shared(&self, gpu: &crate::vulkan::Gpu) -> Result<crate::vulkan::Image> {
        let handle = unsafe { self.copy.cast::<IDXGIResource>()?.GetSharedHandle()? };
        let turns = (self.rotation.0 - 1).max(0) as u32;
        crate::vulkan::Image::from_direct3d(gpu, handle.0 as isize, self.size.0, self.size.1, turns)
    }

    /// The last picture, once there was one.
    pub fn picture(&self) -> Option<Grab> {
        self.has_picture.then(|| Grab {
            texture: self.copy.clone(),
            rotation: self.rotation,
        })
    }

    /// Waits for something to change. An error means the capture has to be made anew, for example because the
    /// resolution or the desktop changed.
    pub fn wait(&mut self, limit: Duration) -> Result<Change> {
        let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut resource = None;
        let nothing = Change {
            picture: Changes::default(),
            pointer: None,
        };
        unsafe {
            let limit = u32::try_from(limit.as_millis()).unwrap_or(u32::MAX);
            match self.duplication.AcquireNextFrame(limit, &mut info, &mut resource) {
                Err(error) if error.code() == DXGI_ERROR_WAIT_TIMEOUT => return Ok(nothing),
                result => result?,
            }
            let result = self.take(&info, resource);
            self.duplication.ReleaseFrame()?;
            result
        }
    }

    unsafe fn take(&mut self, info: &DXGI_OUTDUPL_FRAME_INFO, resource: Option<IDXGIResource>) -> Result<Change> {
        let mut picture = Changes::default();
        if info.LastPresentTime != 0 {
            let texture: ID3D11Texture2D = resource.context("no picture")?.cast()?;
            picture = match self.has_picture {
                true => unsafe { self.changes(info)? },
                false => Changes::everything(self.size.0, self.size.1),
            };
            for area in picture.areas() {
                let from = D3D11_BOX {
                    left: area.left,
                    top: area.top,
                    front: 0,
                    right: area.right,
                    bottom: area.bottom,
                    back: 1,
                };
                let (x, y) = (area.left, area.top);
                let context = &self.gpu.context;
                unsafe { context.CopySubresourceRegion(&self.copy, 0, x, y, 0, &texture, 0, Some(&from)) };
            }
            self.gpu.finish()?;
            self.has_picture = true;
        }
        let pointer = match info.LastMouseUpdateTime {
            0 => None,
            _ => Some(CapturedPointer {
                is_visible: info.PointerPosition.Visible.as_bool(),
                shape: match info.PointerShapeBufferSize {
                    0 => None,
                    size => unsafe { self.shape(size)? },
                },
            }),
        };
        Ok(Change { picture, pointer })
    }

    /// Windows lists areas with new contents, and areas that were moved here from elsewhere, for example by scrolling.
    unsafe fn changes(&self, info: &DXGI_OUTDUPL_FRAME_INFO) -> Result<Changes> {
        let mut changes = Changes::default();
        let size = info.TotalMetadataBufferSize as usize;
        let mut add = |area: RECT| {
            let limit = |at: i32, end: u32| at.clamp(0, end as i32) as u32;
            changes.add(Area {
                left: limit(area.left, self.size.0),
                top: limit(area.top, self.size.1),
                right: limit(area.right, self.size.0),
                bottom: limit(area.bottom, self.size.1),
            });
        };
        if size == 0 {
            return Ok(Changes::everything(self.size.0, self.size.1));
        }
        unsafe {
            let mut moved = vec![DXGI_OUTDUPL_MOVE_RECT::default(); size / size_of::<DXGI_OUTDUPL_MOVE_RECT>() + 1];
            let mut used = 0;
            let bytes = size_of_val(moved.as_slice()) as u32;
            self.duplication
                .GetFrameMoveRects(bytes, moved.as_mut_ptr(), &mut used)?;
            let count = used as usize / size_of::<DXGI_OUTDUPL_MOVE_RECT>();
            moved.iter().take(count).for_each(|area| add(area.DestinationRect));
            let mut dirty = vec![RECT::default(); size / size_of::<RECT>() + 1];
            let bytes = size_of_val(dirty.as_slice()) as u32;
            self.duplication
                .GetFrameDirtyRects(bytes, dirty.as_mut_ptr(), &mut used)?;
            let count = used as usize / size_of::<RECT>();
            dirty.iter().take(count).for_each(|area| add(*area));
        }
        Ok(changes)
    }

    unsafe fn shape(&self, size: u32) -> Result<Option<PointerShape>> {
        let mut data = vec![0; size as usize];
        let mut info = DXGI_OUTDUPL_POINTER_SHAPE_INFO::default();
        unsafe {
            self.duplication
                .GetFramePointerShape(size, data.as_mut_ptr().cast(), &mut 0, &mut info)?
        };
        Ok(read_shape(&info, &data))
    }
}

/// Windows has three kinds of pointers. Those that invert what is below become white with a black edge.
fn read_shape(info: &DXGI_OUTDUPL_POINTER_SHAPE_INFO, data: &[u8]) -> Option<PointerShape> {
    const MONOCHROME: u32 = DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME.0 as u32;
    const COLOR: u32 = DXGI_OUTDUPL_POINTER_SHAPE_TYPE_COLOR.0 as u32;
    const BLACK: [u8; 4] = [0, 0, 0, 255];
    const WHITE: [u8; 4] = [255; 4];
    const CLEAR: [u8; 4] = [0; 4];
    let (width, pitch) = (info.Width as usize, info.Pitch as usize);
    // A mask and a picture lie on top of each other.
    let height = match info.Type {
        MONOCHROME => info.Height / 2,
        _ => info.Height,
    } as usize;
    let mut pixels = Vec::with_capacity(width * height * 4);
    let mut inverted = Vec::new();
    for y in 0..height {
        for x in 0..width {
            let pixel = if info.Type == MONOCHROME {
                let bit = |row: usize| Some(data.get(row * pitch + x / 8)? >> (7 - x % 8) & 1);
                match (bit(y)?, bit(y + height)?) {
                    (0, 0) => BLACK,
                    (0, _) => WHITE,
                    (_, 0) => CLEAR,
                    _ => {
                        inverted.push((x, y));
                        WHITE
                    }
                }
            } else {
                let start = y * pitch + x * 4;
                let pixel: [u8; 4] = data.get(start..start + 4)?.try_into().ok()?;
                match (info.Type, pixel) {
                    (COLOR, pixel) => pixel,
                    (_, [b, g, r, 0]) => [b, g, r, 255],
                    (_, [0, 0, 0, _]) => CLEAR,
                    _ => {
                        inverted.push((x, y));
                        WHITE
                    }
                }
            };
            pixels.extend(pixel);
        }
    }
    for (x, y) in inverted {
        for (dx, dy) in [(-1, 0), (1, 0), (0, -1), (0, 1)] {
            let (Some(x), Some(y)) = (x.checked_add_signed(dx), y.checked_add_signed(dy)) else {
                continue;
            };
            if x < width && y < height {
                let start = (y * width + x) * 4;
                if pixels[start + 3] == 0 {
                    pixels[start..start + 4].copy_from_slice(&BLACK);
                }
            }
        }
    }
    let POINT { x, y } = info.HotSpot;
    Some(PointerShape {
        width: width as u32,
        height: height as u32,
        hot_x: x.max(0) as u32,
        hot_y: y.max(0) as u32,
        pixels,
    })
}

impl Capture {
    /// Watches the same monitor again after [`Self::wait`] failed.
    pub fn again(name: &str) -> Result<Self> {
        match displays()?.iter().find(|display| display.name == name) {
            Some(display) => Self::new(display),
            None => bail!("that monitor is gone"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_pointer_gets_an_edge() {
        // Three pixels: nothing, inverted, nothing.
        let info = DXGI_OUTDUPL_POINTER_SHAPE_INFO {
            Type: DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME.0 as u32,
            Width: 3,
            Height: 2,
            Pitch: 1,
            HotSpot: POINT { x: 1, y: 0 },
        };
        let shape = read_shape(&info, &[0b1110_0000, 0b0100_0000]).unwrap();
        assert_eq!((shape.width, shape.height, shape.hot_x), (3, 1, 1));
        assert_eq!(shape.pixels, [[0, 0, 0, 255], [255; 4], [0, 0, 0, 255]].concat());
        // Too little data must not crash.
        assert_eq!(read_shape(&info, &[0]), None);
    }
}
