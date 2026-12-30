//! Says that somebody is connected wherever the app can't: at the login screen, at admin prompts, and when it doesn't run.
//! Windows' own drawing is enough for that, and works on those desktops.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Result, ensure};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};
use zestrel_media::{desktop_in_front, follow_desktop, is_ordinary_desktop};
use zestrel_session::Host;

use crate::app;

const LOOK_EVERY: Duration = Duration::from_millis(200);
/// How long the app may take to open its window.
const PATIENCE: Duration = Duration::from_secs(3);
const CLASS: PCWSTR = w!("ZestrelSign");
/// In pixels on an ordinary monitor.
const WIDTH: i32 = 400;
const HEIGHT: i32 = 44;
const DISTANCE: i32 = 16;
/// Night and Chalk, see docs/design.md. Windows writes blue first.
const NIGHT: COLORREF = COLORREF(0x24_0B_0E);
const CHALK: COLORREF = COLORREF(0xFF_F4_F4);

static WAS_CLICKED: AtomicBool = AtomicBool::new(false);

/// Keeps an eye on who is connected. Sessions that nobody could notice end.
pub fn watch(host: Arc<Host>) -> Result<()> {
    thread::Builder::new().name("sign".to_owned()).spawn(move || {
        let guests = host.guests();
        let mut since: Option<Instant> = None;
        let mut unseen_since: Option<Instant> = None;
        loop {
            thread::sleep(LOOK_EVERY);
            let name = guests.borrow().first().map(|guest| guest.name.clone());
            let Some(name) = name else {
                (since, unseen_since) = (None, None);
                continue;
            };
            let since = *since.get_or_insert_with(Instant::now);
            let is_needed = move || {
                let app_may_do_it = is_ordinary_desktop() && (app::shows_guests() || since.elapsed() < PATIENCE);
                !app_may_do_it
            };
            if !is_needed() {
                unseen_since = None;
                continue;
            }
            let guests = guests.clone();
            // A thread that has windows can't change its desktop, so every sign gets its own.
            let shown = thread::spawn(move || show(&name, || is_needed() && !guests.borrow().is_empty())).join();
            match shown {
                Ok(Ok(true)) => unseen_since = None,
                Ok(Ok(false)) => {
                    // Fine for a moment, but not for good.
                    if unseen_since.get_or_insert_with(Instant::now).elapsed() > PATIENCE {
                        tracing::error!("no desktop can show that someone is connected");
                        host.dismiss_everyone();
                    }
                }
                Ok(Err(error)) => {
                    tracing::error!("nobody sees that someone is connected: {error:#}");
                    host.dismiss_everyone();
                }
                Err(_) => host.dismiss_everyone(),
            }
            if WAS_CLICKED.swap(false, Ordering::Relaxed) {
                host.dismiss_everyone();
            }
        }
    })?;
    Ok(())
}

/// Shows the sign on the desktop in front, until another one is there or it isn't needed any more. `false` if there was
/// none, because Windows is between two desktops.
fn show(name: &str, is_needed: impl Fn() -> bool) -> Result<bool> {
    let desktop = desktop_in_front();
    if desktop.is_none() || !follow_desktop() {
        return Ok(false);
    }
    let text: String = name.chars().take(40).collect();
    let text: Vec<u16> = format!("{text} is connected. Click here to end it")
        .encode_utf16()
        .chain([0])
        .collect();
    unsafe {
        let program = GetModuleHandleW(None)?;
        let class = WNDCLASSW {
            lpfnWndProc: Some(answer),
            hInstance: program.into(),
            hCursor: LoadCursorW(None, IDC_HAND)?,
            hbrBackground: CreateSolidBrush(NIGHT),
            lpszClassName: CLASS,
            ..Default::default()
        };
        // Fails when an earlier sign did it already.
        RegisterClassW(&class);
        let scaled = |length: i32| length * GetDpiForSystem() as i32 / 96;
        let (width, height) = (scaled(WIDTH), scaled(HEIGHT));
        let window = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            CLASS,
            PCWSTR(text.as_ptr()),
            WS_POPUP | WS_VISIBLE,
            GetSystemMetrics(SM_CXSCREEN) - width - scaled(DISTANCE),
            scaled(DISTANCE),
            width,
            height,
            None,
            None,
            Some(program.into()),
            None,
        )?;
        let mut is_visible = true;
        while is_needed() && desktop_in_front() == desktop && !WAS_CLICKED.load(Ordering::Relaxed) {
            let mut message = MSG::default();
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&message);
            }
            is_visible = IsWindowVisible(window).as_bool();
            if !is_visible {
                break;
            }
            // Others may put themselves on top too.
            let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
            let _ = SetWindowPos(window, Some(HWND_TOPMOST), 0, 0, 0, 0, flags);
            thread::sleep(LOOK_EVERY / 4);
        }
        let _ = DestroyWindow(window);
        ensure!(is_visible, "the sign was hidden");
    }
    Ok(true)
}

extern "system" fn answer(window: HWND, message: u32, first: WPARAM, second: LPARAM) -> LRESULT {
    match message {
        WM_LBUTTONUP => WAS_CLICKED.store(true, Ordering::Relaxed),
        WM_PAINT => unsafe { draw(window) },
        _ => return unsafe { DefWindowProcW(window, message, first, second) },
    }
    LRESULT(0)
}

unsafe fn draw(window: HWND) {
    unsafe {
        let mut paint = PAINTSTRUCT::default();
        let surface = BeginPaint(window, &mut paint);
        let mut area = RECT::default();
        let _ = GetClientRect(window, &mut area);
        let mut text = [0u16; 128];
        let length = GetWindowTextW(window, &mut text) as usize;
        let font = CreateFontW(
            -(area.bottom * 3 / 8),
            0,
            0,
            0,
            FW_SEMIBOLD.0 as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            0,
            w!("Segoe UI"),
        );
        let before = SelectObject(surface, font.into());
        SetTextColor(surface, CHALK);
        SetBkMode(surface, TRANSPARENT);
        let place = DT_SINGLELINE | DT_CENTER | DT_VCENTER | DT_END_ELLIPSIS;
        DrawTextW(surface, &mut text[..length], &mut area, place);
        SelectObject(surface, before);
        let _ = DeleteObject(font.into());
        let _ = EndPaint(window, &paint);
    }
}
