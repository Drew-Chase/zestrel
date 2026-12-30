//! Sends the keyboard to another computer.

#[cfg(windows)]
pub use hook::Grab;

/// On Windows every key can be caught, also those that Windows itself would react to, such as the Windows key.
#[cfg(windows)]
mod hook {
    use std::cell::RefCell;
    use std::sync::mpsc;
    use std::thread::{self, JoinHandle};

    use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::WindowsAndMessaging::*;
    use zestrel_net::Input;
    use zestrel_session::{INJECTED, keys};

    type Listener = Box<dyn Fn(Input) + Send>;

    thread_local! {
        static LISTENER: RefCell<Option<Listener>> = const { RefCell::new(None) };
    }

    /// Catches every key until it is dropped.
    pub struct Grab {
        thread: u32,
        handle: Option<JoinHandle<()>>,
    }

    impl Grab {
        /// `None` when Windows doesn't allow it.
        pub fn new(listener: impl Fn(Input) + Send + 'static) -> Option<Self> {
            let (started, has_started) = mpsc::channel();
            // Windows waits for this thread with every key, so it does nothing else.
            let handle = thread::Builder::new().name("keyboard".to_owned()).spawn(move || {
                LISTENER.set(Some(Box::new(listener)));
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
            return true;
        }
        let is_extended = key.flags.0 & LLKHF_EXTENDED.0 != 0;
        let Some(key) = keys::from_windows(key.scanCode, is_extended).filter(|key| !keys::is_volume(*key)) else {
            return false;
        };
        LISTENER.with_borrow(|listener| {
            if let Some(listener) = listener {
                listener(Input::Key { key, is_down });
            }
        });
        true
    }
}
