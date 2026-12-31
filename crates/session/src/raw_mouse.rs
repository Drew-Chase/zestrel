//! What the mouse itself reports to Windows, before Windows makes a pointer of it. A program can listen to that only once,
//! so everything here shares one thread.

use std::cell::RefCell;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};

use anyhow::{Context, Result};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;

use crate::INJECTED;

/// The usage of mice, as USB numbers it.
const MICE: (u16, u16) = (1, 2);

/// Something that a mouse did, also if it was only a button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Motion {
    pub x: i32,
    pub y: i32,
    /// A viewer did this, not somebody at this computer.
    pub is_injected: bool,
}

type Listener = Box<dyn Fn(Motion) + Send>;

struct Running {
    window: isize,
    thread: JoinHandle<()>,
}

#[derive(Default)]
struct Shared {
    listeners: Vec<(u64, Listener)>,
    running: Option<Running>,
}

static SHARED: Mutex<Shared> = Mutex::new(Shared {
    listeners: Vec::new(),
    running: None,
});
static NEXT: AtomicU64 = AtomicU64::new(0);
/// Starting and stopping, one after the other.
static CHANGING: Mutex<()> = Mutex::new(());

fn lock<T>(shared: &'static Mutex<T>) -> MutexGuard<'static, T> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Listens until it is dropped.
pub struct RawMouse(u64);

impl RawMouse {
    /// The listener is called on another thread, for every report of a mouse, so it has to be quick. It must not make or
    /// drop one of these.
    pub fn listen(listener: impl Fn(Motion) + Send + 'static) -> Result<Self> {
        let _changing = lock(&CHANGING);
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        lock(&SHARED).listeners.push((number, Box::new(listener)));
        // From here on, dropping it takes the listener away again.
        let new = Self(number);
        let is_running = lock(&SHARED).running.is_some();
        if !is_running {
            match start() {
                Ok(running) => lock(&SHARED).running = Some(running),
                Err(error) => {
                    lock(&SHARED).listeners.retain(|(other, _)| *other != number);
                    std::mem::forget(new);
                    return Err(error);
                }
            }
        }
        Ok(new)
    }
}

impl Drop for RawMouse {
    fn drop(&mut self) {
        let _changing = lock(&CHANGING);
        let unneeded = {
            let mut shared = lock(&SHARED);
            shared.listeners.retain(|(number, _)| *number != self.0);
            let is_unneeded = shared.listeners.is_empty();
            shared.running.take_if(|_| is_unneeded)
        };
        if let Some(running) = unneeded {
            let _ = unsafe { PostMessageW(Some(HWND(running.window as *mut _)), WM_CLOSE, WPARAM(0), LPARAM(0)) };
            let _ = running.thread.join();
        }
    }
}

fn start() -> Result<Running> {
    let (started, has_started) = std::sync::mpsc::channel();
    let thread = thread::Builder::new().name("mouse".to_owned()).spawn(move || {
        let window = match open() {
            Ok(window) => window,
            Err(error) => {
                let _ = started.send(Err(error));
                return;
            }
        };
        let _ = started.send(Ok(window.0 as isize));
        let mut message = MSG::default();
        unsafe {
            while GetMessageW(&mut message, None, 0, 0).0 > 0 {
                DispatchMessageW(&message);
            }
        }
    })?;
    let window = has_started.recv().context("the mouse can't be heard")??;
    Ok(Running { window, thread })
}

/// A window that nobody sees, because only windows hear of this.
fn open() -> Result<HWND> {
    unsafe {
        let class = WNDCLASSW {
            lpfnWndProc: Some(on_message),
            hInstance: GetModuleHandleW(None)?.into(),
            lpszClassName: w!("ZestrelMouse"),
            ..Default::default()
        };
        // Fails when it exists from last time, which is fine.
        RegisterClassW(&class);
        let window = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            class.lpszClassName,
            None,
            WINDOW_STYLE::default(),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            Some(class.hInstance),
            None,
        )?;
        let mice = RAWINPUTDEVICE {
            usUsagePage: MICE.0,
            usUsage: MICE.1,
            // Also while another program is in front.
            dwFlags: RIDEV_INPUTSINK,
            hwndTarget: window,
        };
        RegisterRawInputDevices(&[mice], size_of::<RAWINPUTDEVICE>() as u32)?;
        Ok(window)
    }
}

unsafe extern "system" fn on_message(window: HWND, kind: u32, first: WPARAM, second: LPARAM) -> LRESULT {
    match kind {
        WM_INPUT => {
            if let Some(motion) = read(HRAWINPUT(second.0 as *mut _)) {
                for (_, listener) in &lock(&SHARED).listeners {
                    listener(motion);
                }
            }
        }
        WM_CLOSE => {
            let mice = RAWINPUTDEVICE {
                usUsagePage: MICE.0,
                usUsage: MICE.1,
                dwFlags: RIDEV_REMOVE,
                hwndTarget: HWND::default(),
            };
            unsafe {
                let _ = RegisterRawInputDevices(&[mice], size_of::<RAWINPUTDEVICE>() as u32);
                let _ = DestroyWindow(window);
                PostQuitMessage(0);
            }
            return LRESULT(0);
        }
        _ => {}
    }
    // Windows cleans up after WM_INPUT here.
    unsafe { DefWindowProcW(window, kind, first, second) }
}

fn read(handle: HRAWINPUT) -> Option<Motion> {
    let mut input = RAWINPUT::default();
    let mut size = size_of::<RAWINPUT>() as u32;
    let header = size_of::<RAWINPUTHEADER>() as u32;
    let data = Some((&raw mut input).cast());
    let read = unsafe { GetRawInputData(handle, RID_INPUT, data, &mut size, header) };
    if read == u32::MAX || input.header.dwType != RIM_TYPEMOUSE.0 {
        return None;
    }
    let mouse = unsafe { input.data.mouse };
    let is_place = mouse.usFlags.0 & MOUSE_MOVE_ABSOLUTE.0 != 0;
    let (x, y) = match is_place {
        true => moved_to(
            mouse.lLastX,
            mouse.lLastY,
            mouse.usFlags.0 & MOUSE_VIRTUAL_DESKTOP.0 != 0,
        ),
        false => (mouse.lLastX, mouse.lLastY),
    };
    Some(Motion {
        x,
        y,
        is_injected: mouse.ulExtraInformation as usize == INJECTED,
    })
}

/// Tablets, virtual computers and Windows' own remote desktop only tell places.
fn moved_to(x: i32, y: i32, is_across: bool) -> (i32, i32) {
    thread_local! {
        static LAST: RefCell<Option<(i32, i32)>> = const { RefCell::new(None) };
    }
    let (width, height) = match is_across {
        true => (SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN),
        false => (SM_CXSCREEN, SM_CYSCREEN),
    };
    let pixels = |place: i32, length| {
        let length = unsafe { GetSystemMetrics(length) };
        (i64::from(place) * i64::from(length) / 65_536) as i32
    };
    let new = (pixels(x, width), pixels(y, height));
    let last = LAST.replace(Some(new)).unwrap_or(new);
    (new.0 - last.0, new.1 - last.1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listening_ends_and_begins_again() {
        for _ in 0..3 {
            let first = RawMouse::listen(|_| {}).unwrap();
            let second = RawMouse::listen(|_| {}).unwrap();
            drop(first);
            assert!(lock(&SHARED).running.is_some());
            drop(second);
            assert!(lock(&SHARED).running.is_none());
        }
    }
}
