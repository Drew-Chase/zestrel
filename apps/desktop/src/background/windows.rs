//! Windows: an event for later copies, a tray icon, and the list of programs that start with the user.

use std::sync::Arc;

use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tray_icon::menu::{Menu, MenuEvent, MenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, ERROR_FILE_NOT_FOUND, GetLastError, HANDLE};
use windows::Win32::System::Registry::*;
use windows::Win32::System::Threading::{CreateEventW, INFINITE, SetEvent, WaitForSingleObject};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, Result};
use zestrel_brand::{APP_ID, NAME};

use super::{QUIETLY, Request, was_started_quietly};
use crate::assets;
use crate::identity::program_name;

const OPEN: &str = "open";
const QUIT: &str = "quit";
/// Windows starts everything listed here when the user signs in.
const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

/// The right to be the only running copy.
/// Later copies trigger this event. As a number, because handles stay on their thread.
pub struct Claim(Option<isize>);

/// `None` when another copy runs already. That one shows its window instead.
pub fn claim() -> Option<Claim> {
    let name = HSTRING::from(format!(r"Local\{APP_ID} {}", program_name()));
    unsafe {
        let event = match CreateEventW(None, false, false, &name) {
            Ok(event) => event,
            Err(error) => {
                tracing::warn!("can't tell whether another copy runs: {error}");
                return Some(Claim(None));
            }
        };
        if GetLastError() != ERROR_ALREADY_EXISTS {
            return Some(Claim(Some(event.0 as isize)));
        }
        if !was_started_quietly() {
            // Only the program that the user just started may hand over the foreground.
            let _ = AllowSetForegroundWindow(ASFW_ANY);
            let _ = SetEvent(event);
        }
        None
    }
}

/// The icon beside the clock. It goes away when this is dropped.
pub struct Presence {
    icon: Option<TrayIcon>,
}

impl Presence {
    /// Belongs on the main thread. The requests come from the icon, and from copies that were started later.
    pub fn new(claim: Claim) -> (Self, UnboundedReceiver<Request>) {
        let (sender, requests) = unbounded_channel();
        if let Some(event) = claim.0 {
            let sender = sender.clone();
            std::thread::spawn(move || {
                let event = HANDLE(event as *mut _);
                while unsafe { WaitForSingleObject(event, INFINITE) }.0 == 0 {
                    if sender.send(Request::Open).is_err() {
                        return;
                    }
                }
            });
        }
        let icon = icon(sender)
            .inspect_err(|error| tracing::warn!("no icon beside the clock: {error}"))
            .ok();
        (Self { icon }, requests)
    }

    pub fn describe(&self, state: Option<&str>) {
        let text = match state {
            Some(state) => format!("{NAME}: {state}"),
            None => NAME.to_owned(),
        };
        if let Some(icon) = &self.icon {
            let _ = icon.set_tooltip(Some(text));
        }
    }
}

fn icon(sender: UnboundedSender<Request>) -> anyhow::Result<TrayIcon> {
    let picture = image::load_from_memory(assets::ICON)?.into_rgba8();
    let (width, height) = picture.dimensions();
    let menu = Menu::with_items(&[
        &MenuItem::with_id(OPEN, format!("Open {NAME}"), true, None),
        &MenuItem::with_id(QUIT, format!("Quit {NAME}"), true, None),
    ])?;
    let clicks = sender.clone();
    TrayIconEvent::set_event_handler(Some(move |event| {
        if let TrayIconEvent::Click {
            button: MouseButton::Left,
            button_state: MouseButtonState::Up,
            ..
        } = event
        {
            let _ = clicks.send(Request::Open);
        }
    }));
    MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
        let _ = sender.send(if event.id == QUIT { Request::Quit } else { Request::Open });
    })));
    Ok(TrayIconBuilder::new()
        .with_icon(Icon::from_rgba(picture.into_raw(), width, height)?)
        .with_tooltip(NAME)
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .build()?)
}

/// Asks Windows to start the app when the user signs in to the computer, or not to.
pub fn start_with_system(is_wanted: bool) {
    // The one that was built last isn't the one to start.
    if cfg!(debug_assertions) {
        return;
    }
    let command = std::env::current_exe()
        .ok()
        .filter(|_| is_wanted)
        .map(|program| format!(r#""{}" {QUIETLY}"#, program.display()));
    if let Err(error) = write(RUN, NAME, command.as_deref()) {
        tracing::warn!("Windows didn't remember whether to start the app: {error}");
    }
}

fn write(list: &str, name: &str, command: Option<&str>) -> Result<()> {
    let (list, name) = (HSTRING::from(list), HSTRING::from(name));
    let result = unsafe {
        match command {
            Some(command) => {
                let text: Vec<u16> = command.encode_utf16().chain([0]).collect();
                let size = size_of_val(text.as_slice()) as u32;
                let data = Some(text.as_ptr().cast());
                RegSetKeyValueW(HKEY_CURRENT_USER, &list, &name, REG_SZ.0, data, size)
            }
            None => match RegDeleteKeyValueW(HKEY_CURRENT_USER, &list, PCWSTR(name.as_ptr())) {
                ERROR_FILE_NOT_FOUND => return Ok(()),
                result => result,
            },
        }
    };
    result.ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_remembers_what_to_start() {
        let list = format!(r"Software\{NAME} Test {}", std::process::id());
        let path = HSTRING::from(list.as_str());
        let read = || {
            let mut text = [0u16; 99];
            let mut size = size_of_val(&text) as u32;
            let data = Some(text.as_mut_ptr().cast());
            let name = HSTRING::from("app");
            let result = unsafe {
                RegGetValueW(
                    HKEY_CURRENT_USER,
                    &path,
                    &name,
                    RRF_RT_REG_SZ,
                    None,
                    data,
                    Some(&mut size),
                )
            };
            result
                .is_ok()
                .then(|| String::from_utf16_lossy(&text[..size as usize / 2 - 1]))
        };
        write(&list, "app", None).unwrap();
        assert_eq!(read(), None);
        write(&list, "app", Some(r#""C:\Ä b\z.exe" -x"#)).unwrap();
        assert_eq!(read().as_deref(), Some(r#""C:\Ä b\z.exe" -x"#));
        write(&list, "app", None).unwrap();
        assert_eq!(read(), None);
        unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, &path) }.ok().unwrap();
    }
}
