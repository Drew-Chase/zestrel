//! The mouse, the keyboard and the pointer of Windows.

use std::sync::{Mutex, PoisonError};

use windows::Win32::System::Power::{ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED, SetThreadExecutionState};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use zestrel_media::{Display, follow_desktop};
use zestrel_net::{Cursor, MouseButton};

use crate::keys;

/// Marks input that came from another computer, so it isn't sent back there.
pub const INJECTED: usize = 0x5A45_5354;

/// Windows itself leaves that to the keyboard.
pub const REPEATS_KEYS: bool = false;

/// Keeps the monitors on, because nobody can see one that went to sleep. This ends with the thread.
pub struct Awake;

impl Awake {
    pub fn new() -> Self {
        unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED) };
        Self
    }
}

/// Every Windows computer has what this needs.
pub fn check() -> anyhow::Result<()> {
    Ok(())
}

/// Whether Windows shows something that only the system itself may see.
pub fn is_blocked() -> bool {
    unsafe { GetForegroundWindow() }.is_invalid()
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Place {
    left: i32,
    top: i32,
    width: u32,
    height: u32,
}

/// Uses the mouse and the keyboard.
#[derive(Default)]
pub struct Hands {
    /// The monitor that is shown.
    shown: Mutex<Place>,
}

impl Hands {
    /// From now on the pointer moves on this monitor.
    pub fn start(&self, display: &Display) -> anyhow::Result<()> {
        *self.shown.lock().unwrap_or_else(PoisonError::into_inner) = Place {
            left: display.left,
            top: display.top,
            width: display.width,
            height: display.height,
        };
        Ok(())
    }

    pub fn stop(&self) {}

    pub fn point(&self, x: u16, y: u16) {
        let place = *self.shown.lock().unwrap_or_else(PoisonError::into_inner);
        move_to(place, x, y);
    }

    pub fn press_button(&self, button: MouseButton, is_down: bool) {
        press_button(button, is_down);
    }

    pub fn scroll(&self, x: i16, y: i16) {
        for (amount, flag) in [(x, MOUSEEVENTF_HWHEEL), (y, MOUSEEVENTF_WHEEL)] {
            if amount != 0 {
                mouse(flag, 0, 0, i32::from(amount));
            }
        }
    }

    /// Windows wants to hear about a held key again and again, so it doesn't matter whether this is a repetition.
    pub fn press_key(&self, key: u16, is_down: bool, _is_repeated: bool) {
        press_key(key, is_down);
    }
}

pub fn cursor() -> Cursor {
    let mut info = CURSORINFO {
        cbSize: size_of::<CURSORINFO>() as u32,
        ..Default::default()
    };
    if unsafe { GetCursorInfo(&mut info) }.is_err() {
        return Cursor::Arrow;
    }
    if info.flags.0 & CURSOR_SHOWING.0 == 0 {
        return Cursor::Hidden;
    }
    let known = [
        (IDC_IBEAM, Cursor::Text),
        (IDC_HAND, Cursor::Hand),
        (IDC_CROSS, Cursor::Cross),
        (IDC_SIZEALL, Cursor::Move),
        (IDC_NO, Cursor::NotAllowed),
        (IDC_SIZEWE, Cursor::ResizeHorizontal),
        (IDC_SIZENS, Cursor::ResizeVertical),
        (IDC_SIZENWSE, Cursor::ResizeFalling),
        (IDC_SIZENESW, Cursor::ResizeRising),
    ];
    let is_shown = |name| unsafe { LoadCursorW(None, name) }.is_ok_and(|cursor| cursor == info.hCursor);
    known
        .into_iter()
        .find(|(name, _)| is_shown(*name))
        .map_or(Cursor::Arrow, |(_, cursor)| cursor)
}

/// Turns a place on a monitor into one that Windows understands, which counts across all monitors.
fn across(place: Place, all: Place, x: u16, y: u16) -> (i32, i32) {
    let along = |at: u16, start: i32, length: u32, all_start: i32, all_length: u32| {
        let pixel = i64::from(start) + i64::from(at) * i64::from(length) / 65536;
        let all_length = i64::from(all_length.max(1));
        // Rounded up, because Windows rounds down.
        let result = ((pixel - i64::from(all_start)) * 65536 + all_length - 1) / all_length;
        result.clamp(0, 65535) as i32
    };
    (
        along(x, place.left, place.width, all.left, all.width),
        along(y, place.top, place.height, all.top, all.height),
    )
}

fn move_to(place: Place, x: u16, y: u16) {
    let number = |what| unsafe { GetSystemMetrics(what) };
    let all = Place {
        left: number(SM_XVIRTUALSCREEN),
        top: number(SM_YVIRTUALSCREEN),
        width: number(SM_CXVIRTUALSCREEN).max(1) as u32,
        height: number(SM_CYVIRTUALSCREEN).max(1) as u32,
    };
    let (x, y) = across(place, all, x, y);
    mouse(
        MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
        x,
        y,
        0,
    );
}

fn press_button(button: MouseButton, is_down: bool) {
    // Windows swaps them again for people who use the left hand.
    let is_swapped = unsafe { GetSystemMetrics(SM_SWAPBUTTON) } != 0;
    let button = match button {
        MouseButton::Left if is_swapped => MouseButton::Right,
        MouseButton::Right if is_swapped => MouseButton::Left,
        button => button,
    };
    let (down, up, data) = match button {
        MouseButton::Left => (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, 0),
        MouseButton::Right => (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, 0),
        MouseButton::Middle => (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, 0),
        MouseButton::Back => (MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, 1),
        MouseButton::Forward => (MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, 2),
    };
    mouse(if is_down { down } else { up }, 0, 0, data);
}

fn mouse(flags: MOUSE_EVENT_FLAGS, dx: i32, dy: i32, data: i32) {
    inject(INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                mouseData: data as u32,
                dwFlags: flags,
                dwExtraInfo: INJECTED,
                ..Default::default()
            },
        },
    });
}

fn press_key(key: u16, is_down: bool) {
    let mut flags = KEYBD_EVENT_FLAGS(0);
    if !is_down {
        flags |= KEYEVENTF_KEYUP;
    }
    let (code, scan) = match keys::to_windows(key) {
        Some((scan, is_extended)) => {
            flags |= KEYEVENTF_SCANCODE;
            if is_extended {
                flags |= KEYEVENTF_EXTENDEDKEY;
            }
            (VIRTUAL_KEY(0), scan)
        }
        None if key == keys::PAUSE => (VK_PAUSE, 0),
        None => return,
    };
    inject(INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: code,
                wScan: scan,
                dwFlags: flags,
                dwExtraInfo: INJECTED,
                ..Default::default()
            },
        },
    });
}

fn inject(input: INPUT) {
    let send = || unsafe { SendInput(&[input], size_of::<INPUT>() as i32) } != 0;
    // It fails when another desktop came to the front, or a window of an administrator.
    if !send() && !(follow_desktop() && send()) {
        tracing::debug!("Windows didn't take the input");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pointer_lands_on_the_right_pixel() {
        let all = Place {
            left: -1280,
            top: 0,
            width: 1280 + 1920,
            height: 1080,
        };
        let second = Place {
            left: -1280,
            top: 40,
            width: 1280,
            height: 1024,
        };
        // How Windows finds the pixel.
        let pixel = |(x, y): (i32, i32)| (((x * 3200) >> 16) - 1280, (y * 1080) >> 16);
        assert_eq!(pixel(across(second, all, 0, 0)), (-1280, 40));
        assert_eq!(pixel(across(second, all, 65535, 65535)), (-1, 1063));
        assert_eq!(pixel(across(second, all, 32768, 32768)), (-640, 552));
        across(Place::default(), Place::default(), 9, 9);
    }
}
