//! On Windows every key can be caught, also those that Windows itself would react to, such as the Windows key.

use std::cell::{Cell, RefCell};
use std::sync::mpsc;
use std::thread::{self, JoinHandle};

use gpui_kit::Window;
use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{MAPVK_VK_TO_CHAR, MAPVK_VSC_TO_VK, MapVirtualKeyW};
use windows::Win32::UI::WindowsAndMessaging::*;
use zestrel_session::{INJECTED, keys};

/// Returns whether the key is taken. This computer doesn't get it then.
type Listener = Box<dyn Fn(u16, bool) -> bool + Send>;

thread_local! {
    static LISTENER: RefCell<Option<Listener>> = const { RefCell::new(None) };
    static TAKES_ALL: Cell<bool> = const { Cell::new(false) };
}

/// Hears of every key first, until it is dropped.
pub struct Grab {
    thread: u32,
    handle: Option<JoinHandle<()>>,
}

impl Grab {
    /// `None` when Windows doesn't allow it.
    pub fn new(_: &Window, takes_all: bool, listener: impl Fn(u16, bool) -> bool + Send + 'static) -> Option<Self> {
        Self::start(takes_all, listener)
    }

    fn start(takes_all: bool, listener: impl Fn(u16, bool) -> bool + Send + 'static) -> Option<Self> {
        let (started, has_started) = mpsc::channel();
        // Windows waits for this thread with every key, so it does nothing else.
        let handle = thread::Builder::new().name("keyboard".to_owned()).spawn(move || {
            LISTENER.set(Some(Box::new(listener)));
            TAKES_ALL.set(takes_all);
            let module = unsafe { GetModuleHandleW(None) }.ok().map(Into::into);
            let hook = match unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(on_key), module, 0) } {
                Ok(hook) => hook,
                Err(error) => {
                    tracing::warn!("some keys can't be caught: {error}");
                    return;
                }
            };
            let mut message = MSG::default();
            unsafe {
                // Makes the queue, so the thread can be told to stop.
                let _ = PeekMessageW(&mut message, None, 0, 0, PM_NOREMOVE);
                let _ = started.send(GetCurrentThreadId());
                while GetMessageW(&mut message, None, 0, 0).0 > 0 {}
                let _ = UnhookWindowsHookEx(hook);
            }
        });
        Some(Self {
            handle: Some(handle.ok()?),
            thread: has_started.recv().ok()?,
        })
    }
}

impl Drop for Grab {
    fn drop(&mut self) {
        unsafe {
            let _ = PostThreadMessageW(self.thread, WM_QUIT, WPARAM(0), LPARAM(0));
        }
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

unsafe extern "system" fn on_key(code: i32, kind: WPARAM, data: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let key = unsafe { *(data.0 as *const KBDLLHOOKSTRUCT) };
        let is_down = matches!(kind.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
        if key.dwExtraInfo != INJECTED && is_caught(&key, is_down) {
            return LRESULT(1);
        }
    }
    unsafe { CallNextHookEx(None, code, kind, data) }
}

fn is_caught(key: &KBDLLHOOKSTRUCT, is_down: bool) -> bool {
    // Windows makes up a control key when AltGr is pressed. The other computer does the same.
    if key.scanCode > 0xFF {
        return TAKES_ALL.get();
    }
    let is_extended = key.flags.0 & LLKHF_EXTENDED.0 != 0;
    let Some(key) = keys::from_windows(key.scanCode, is_extended).filter(|key| !keys::is_volume(*key)) else {
        return false;
    };
    LISTENER.with_borrow(|listener| listener.as_ref().is_some_and(|listener| listener(key, is_down)))
}

/// What a key types without any other, in the language of the user's keyboard.
pub fn letter(key: u16) -> Option<char> {
    let (scan, is_extended) = keys::to_windows(key)?;
    if is_extended {
        return None;
    }
    let letter = unsafe {
        let code = MapVirtualKeyW(scan.into(), MAPVK_VSC_TO_VK);
        // The highest bit says that the next key changes this one.
        MapVirtualKeyW(code, MAPVK_VK_TO_CHAR) & 0x7FFF_FFFF
    };
    char::from_u32(letter).filter(|letter| !letter.is_control() && !letter.is_whitespace())
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use windows::Win32::UI::Input::KeyboardAndMouse::{
        INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP, KEYEVENTF_SCANCODE, SendInput,
    };

    use super::*;

    /// Keys that hardly any program uses, and only those are taken.
    #[test]
    #[ignore = "presses keys"]
    fn keys_can_be_held_together() {
        let keys = [0x68_u16, 0x69, 0x6A];
        let (heard, hears) = mpsc::channel();
        let grab = Grab::start(false, move |key, is_down| {
            let is_ours = keys.contains(&key);
            if is_ours {
                heard.send((key, is_down)).unwrap();
            }
            is_ours
        });
        let press = |key: u16, is_down: bool| {
            let input = KEYBDINPUT {
                wScan: keys::to_windows(key).unwrap().0,
                dwFlags: KEYEVENTF_SCANCODE
                    | match is_down {
                        true => KEYBD_EVENT_FLAGS(0),
                        false => KEYEVENTF_KEYUP,
                    },
                ..Default::default()
            };
            let input = INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 { ki: input },
            };
            assert_eq!(unsafe { SendInput(&[input], size_of::<INPUT>() as i32) }, 1);
            thread::sleep(Duration::from_millis(30));
        };
        let expected = [true, false].map(|is_down| keys.map(|key| (key, is_down)));
        for (key, is_down) in expected.concat() {
            press(key, is_down);
        }
        drop(grab);
        assert_eq!(hears.iter().collect::<Vec<_>>(), expected.concat());
    }
}
