use std::cell::Cell;
use std::num::NonZeroIsize;

use anyhow::{Context, Result};
use gpui_kit::{Bounds, Pixels, Window};
use raw_window_handle::{HasWindowHandle, RawDisplayHandle, RawWindowHandle, Win32WindowHandle, WindowsDisplayHandle};
use windows::Win32::Foundation::{COLORREF, HWND, RECT};
use windows::Win32::Graphics::Gdi::{
    CombineRgn, CreateRectRgn, CreateRoundRectRgn, DeleteObject, HGDIOBJ, RGN_DIFF, SetWindowRgn,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;
use zestrel_media::{Gpu, Presenter};

/// The width of the curve at the corners of a hole.
const HOLE_ROUNDNESS: f32 = 24.;

/// Covers a part of the app's window. Goes away together with it.
pub struct ChildWindow {
    handle: Handle,
    /// Left, top, width and height, unless it's hidden.
    placed: Cell<Option<[i32; 4]>>,
    /// The part that is cut out, from the edges of this window.
    hole: Cell<Option<[i32; 4]>>,
}

impl ChildWindow {
    pub fn new(parent: &Window) -> Option<Self> {
        let RawWindowHandle::Win32(parent) = HasWindowHandle::window_handle(parent).ok()?.as_raw() else {
            return None;
        };
        let parent = HWND(parent.hwnd.get() as *mut _);
        // Clicks go through a disabled window to the app's own.
        let style = WS_CHILD | WS_DISABLED;
        let child = unsafe {
            let module = GetModuleHandleW(None).ok()?.into();
            // GPUI's window has no picture of its own that a child could draw into. A layered child brings one.
            CreateWindowExW(
                WS_EX_LAYERED,
                w!("STATIC"),
                None,
                style,
                0,
                0,
                1,
                1,
                Some(parent),
                None,
                Some(module),
                None,
            )
        };
        let child = child
            .inspect_err(|error| tracing::warn!("no window for videos: {error}"))
            .ok()?;
        // Layered windows stay invisible until this is set.
        let _ = unsafe { SetLayeredWindowAttributes(child, COLORREF(0), 255, LWA_ALPHA) };
        Some(Self {
            handle: Handle(child.0 as isize),
            placed: Cell::new(None),
            hole: Cell::new(None),
        })
    }

    pub fn handle(&self) -> Handle {
        self.handle
    }

    /// Cuts a hole into this window, so the app's own can be seen there.
    pub fn open(&self, hole: Option<Bounds<Pixels>>, scale: f32) {
        let Some([left, top, ..]) = self.placed.get() else {
            return;
        };
        let pixels = |length: Pixels| (f32::from(length) * scale).round() as i32;
        let hole = hole.map(|hole| {
            [
                pixels(hole.left()) - left,
                pixels(hole.top()) - top,
                pixels(hole.right()) - left,
                pixels(hole.bottom()) - top,
            ]
        });
        if self.hole.replace(hole) == hole {
            return;
        }
        let window = self.handle.window();
        unsafe {
            let Some([left, top, right, bottom]) = hole else {
                SetWindowRgn(window, None, true);
                return;
            };
            // Larger than any window, so it still fits when this one changes its size.
            let shape = CreateRectRgn(0, 0, i32::from(i16::MAX), i32::from(i16::MAX));
            let round = (HOLE_ROUNDNESS * scale).round() as i32;
            // The right and lower edges don't belong to it.
            let hole = CreateRoundRectRgn(left, top, right + 1, bottom + 1, round, round);
            CombineRgn(Some(shape), Some(shape), Some(hole), RGN_DIFF);
            let _ = DeleteObject(HGDIOBJ(hole.0));
            // From here on it belongs to the window.
            SetWindowRgn(window, Some(shape), true);
        }
    }

    pub fn place(&self, area: Option<Bounds<Pixels>>, scale: f32) -> bool {
        let pixels = |length: Pixels| (f32::from(length) * scale).round() as i32;
        let area = area.map(|area| {
            [
                pixels(area.origin.x),
                pixels(area.origin.y),
                pixels(area.size.width).max(1),
                pixels(area.size.height).max(1),
            ]
        });
        if self.placed.replace(area) == area {
            return false;
        }
        let window = self.handle.window();
        unsafe {
            match area {
                Some([left, top, width, height]) => {
                    let flags = SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_NOCOPYBITS;
                    let _ = SetWindowPos(window, Some(HWND_TOP), left, top, width, height, flags);
                }
                None => {
                    let _ = ShowWindow(window, SW_HIDE);
                }
            }
        }
        true
    }
}

/// For drawing into the window from another thread.
#[derive(Clone, Copy)]
pub struct Handle(isize);

impl Handle {
    fn window(self) -> HWND {
        HWND(self.0 as *mut _)
    }

    pub fn size(self) -> (u32, u32) {
        let mut area = RECT::default();
        // Fails when the window is gone. Then there is nothing to draw.
        let _ = unsafe { GetClientRect(self.window(), &mut area) };
        (area.right.max(0) as u32, area.bottom.max(0) as u32)
    }

    pub fn presenter(self, gpu: &Gpu) -> Result<Presenter> {
        let mut window = Win32WindowHandle::new(NonZeroIsize::new(self.0).context("there is no window")?);
        window.hinstance = NonZeroIsize::new(unsafe { GetModuleHandleW(None)? }.0 as isize);
        let display = RawDisplayHandle::Windows(WindowsDisplayHandle::new());
        // The session window waits for the end of the video before it closes.
        unsafe { Presenter::new(gpu, display, RawWindowHandle::Win32(window)) }
    }
}
