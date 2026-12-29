//! This computer as a host: its monitors, its mouse and its keyboard.

use std::collections::BTreeSet;
use std::sync::{Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use windows::Win32::System::Power::{ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED, SetThreadExecutionState};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use zestrel_media::{Capture, Changes, Display, Encoder, Image, VideoFormat, displays};
use zestrel_net::{Cursor, FrameHeader, Input, MouseButton, Screen, ToViewer, link, send_frame, waiting};

use crate::host::{Desk, Stage, Wish};
use crate::keys;

const FPS: u32 = 60;
const INTERVAL: Duration = Duration::from_nanos(1_000_000_000 / FPS as u64);
/// Pictures don't arrive that regularly. A little early is better than a whole picture late.
const EARLY: Duration = Duration::from_millis(2);
/// How long a wish may go unnoticed.
const LOOK_AFTER: Duration = Duration::from_millis(8);
const KEYFRAME_PAUSE: Duration = Duration::from_millis(100);
/// Pictures without a change that follow the last one, each making it sharper.
const SHARPENING: u32 = 6;
/// Admin prompts and the login screen can't be captured. They go away again.
const RETRY_AFTER: Duration = Duration::from_millis(250);
/// Video that waits to be sent. More is late when it arrives.
const LONGEST_QUEUE: f64 = 0.04;

/// Marks input that came from another computer, so it isn't sent back there.
pub const INJECTED: usize = 0x5A45_5354;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Place {
    left: i32,
    top: i32,
    width: u32,
    height: u32,
}

/// The computer that this program runs on.
#[derive(Default)]
pub struct ThisComputer {
    /// The monitor that is shown.
    shown: Mutex<Place>,
    held: Mutex<Held>,
}

#[derive(Default)]
struct Held {
    keys: BTreeSet<u16>,
    buttons: Vec<MouseButton>,
}

impl Desk for ThisComputer {
    fn show(&self, stage: Stage) -> Result<()> {
        // Nobody can see a monitor that went to sleep. This ends with the thread.
        unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED) };
        let mut show = Showing {
            stage,
            chosen: None,
            next_frame: 1,
            cursor: None,
            was_shown: false,
        };
        while !show.stage.is_over() {
            let started = Instant::now();
            match show.one_screen(&self.shown) {
                Ok(()) => {}
                Err(error) if show.stage.is_over() => tracing::debug!("stopped: {error:#}"),
                Err(error) if show.was_shown || is_blocked() => {
                    tracing::debug!("the screen can't be captured right now: {error:#}");
                    show.take_wishes();
                    thread::sleep(RETRY_AFTER.saturating_sub(started.elapsed()));
                }
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    fn act(&self, input: Input) {
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        match input {
            Input::Move { x, y } => {
                let place = *self.shown.lock().unwrap_or_else(PoisonError::into_inner);
                move_to(place, x, y);
            }
            Input::Button { button, is_down } => {
                held.buttons.retain(|held| *held != button);
                if is_down {
                    held.buttons.push(button);
                }
                press_button(button, is_down);
            }
            Input::Scroll { x, y } => {
                for (amount, flag) in [(x, MOUSEEVENTF_HWHEEL), (y, MOUSEEVENTF_WHEEL)] {
                    if amount != 0 {
                        mouse(flag, 0, 0, i32::from(amount));
                    }
                }
            }
            Input::Key { key, is_down } => {
                match is_down {
                    true => held.keys.insert(key),
                    false => held.keys.remove(&key),
                };
                press_key(key, is_down);
            }
            Input::ReleaseAll => {
                std::mem::take(&mut held.keys)
                    .into_iter()
                    .for_each(|key| press_key(key, false));
                std::mem::take(&mut held.buttons)
                    .into_iter()
                    .for_each(|button| press_button(button, false));
            }
            Input::Unknown => {}
        }
    }
}

/// Whether Windows shows something that only the system itself may see.
fn is_blocked() -> bool {
    unsafe { GetForegroundWindow() }.is_invalid()
}

struct Showing {
    stage: Stage,
    /// The monitor that the viewer asked for.
    chosen: Option<String>,
    next_frame: u32,
    cursor: Option<Cursor>,
    was_shown: bool,
}

impl Showing {
    /// Returns whether a keyframe is wanted. Other wishes are remembered.
    fn take_wishes(&mut self) -> bool {
        let mut keyframe = false;
        for wish in self.stage.wishes() {
            match wish {
                Wish::Screen(screen) => self.chosen = Some(screen),
                Wish::Keyframe => keyframe = true,
            }
        }
        keyframe
    }

    /// Shows a monitor until another one is wanted, or something about the monitors changes.
    fn one_screen(&mut self, place: &Mutex<Place>) -> Result<()> {
        let monitors = displays()?;
        let count = monitor_count();
        let chosen = monitors
            .iter()
            .find(|display| Some(&display.name) == self.chosen.as_ref());
        let display = chosen.or(monitors.first()).context("no monitor is connected")?.clone();
        self.chosen = Some(display.name.clone());
        let mut capture = Capture::new(&display)?;
        let gpu = capture.vulkan()?;
        let picture = capture.shared(&gpu)?;
        let format = VideoFormat::fitting(display.width, display.height, FPS);
        let mut encoder = Encoder::new(&gpu, format, 10_000_000)?;
        *place.lock().unwrap_or_else(PoisonError::into_inner) = Place {
            left: display.left,
            top: display.top,
            width: display.width,
            height: display.height,
        };
        self.stage.tell(ToViewer::Screens {
            screens: monitors.iter().map(describe).collect(),
            shown: display.name.clone(),
        });
        self.was_shown = true;

        let mut changes = Changes::default();
        // The first picture has to arrive before anything can be sent.
        let mut has_picture = false;
        let mut wants_keyframe = false;
        let mut last_keyframe: Option<Instant> = None;
        let mut last_sent: Option<Instant> = None;
        let mut to_sharpen = 0;
        let mut last_count = Instant::now();
        while !self.stage.is_over() {
            let now = Instant::now();
            let due = last_sent.map_or(now, |at| at + INTERVAL - EARLY);
            let is_waiting = !changes.is_empty() || wants_keyframe || to_sharpen > 0;
            let patience = match is_waiting {
                true => due.saturating_duration_since(now),
                false => LOOK_AFTER,
            };
            // Windows only counts whole milliseconds.
            if patience < Duration::from_millis(1) {
                thread::sleep(patience);
            }
            changes.add_all(&capture.wait(patience)?.picture);
            has_picture |= !changes.is_empty();
            self.tell_cursor();
            wants_keyframe |= self.take_wishes();
            if self.chosen.as_ref() != Some(&display.name) {
                return Ok(());
            }
            if last_count.elapsed() > Duration::from_secs(1) {
                last_count = Instant::now();
                if monitor_count() != count {
                    return Ok(());
                }
            }
            let is_keyframe = wants_keyframe && last_keyframe.is_none_or(|at| at.elapsed() > KEYFRAME_PAUSE);
            let is_due = Instant::now() >= due;
            if !has_picture || !is_due || (changes.is_empty() && !is_keyframe && to_sharpen == 0) {
                continue;
            }
            let was_empty = changes.is_empty();
            if !self.send(&mut encoder, &picture, &changes, is_keyframe)? {
                // The network is full. Everything new is sent together later.
                last_sent = Some(Instant::now());
                continue;
            }
            last_sent = Some(Instant::now());
            changes = Changes::default();
            if is_keyframe {
                last_keyframe = last_sent;
                wants_keyframe = false;
            }
            to_sharpen = match was_empty && !is_keyframe {
                true => to_sharpen - 1,
                false => SHARPENING,
            };
            if to_sharpen == 0 {
                let frame = self.next_frame - 1;
                self.stage.tell(ToViewer::Still { frame });
            }
        }
        Ok(())
    }

    /// Returns `false` when there is no room for a picture right now.
    fn send(&mut self, encoder: &mut Encoder, picture: &Image, changes: &Changes, keyframe: bool) -> Result<bool> {
        let connection = &self.stage.connection;
        let Some(link) = link(connection) else {
            // Between two networks.
            return Ok(false);
        };
        if waiting(connection) as f64 * 8. > f64::from(link.bits_per_second) * LONGEST_QUEUE {
            return Ok(false);
        }
        let extra = (link.loss * 2. + 0.05).min(0.4);
        encoder.set_bits_per_second((f64::from(link.bits_per_second) * 0.9 / (1. + extra)) as u32);
        let data = encoder.encode(picture, changes, keyframe)?;
        let format = encoder.format();
        let header = FrameHeader {
            id: self.next_frame,
            width: format.width as u16,
            height: format.height as u16,
            fps: format.fps as u16,
        };
        self.next_frame += 1;
        // Happens when the route changes at this moment. The viewer notices the gap, like for any lost picture.
        if let Err(error) = send_frame(connection, header, &data, extra) {
            tracing::debug!("a picture wasn't sent: {error:#}");
        }
        Ok(true)
    }

    fn tell_cursor(&mut self) {
        let cursor = cursor();
        if self.cursor != Some(cursor) {
            self.cursor = Some(cursor);
            self.stage.tell(ToViewer::Cursor { cursor });
        }
    }
}

fn describe(display: &Display) -> Screen {
    Screen {
        id: display.name.clone(),
        width: display.width,
        height: display.height,
        is_main: display.is_main(),
    }
}

fn monitor_count() -> i32 {
    unsafe { GetSystemMetrics(SM_CMONITORS) }
}

fn cursor() -> Cursor {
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
    // Fails while a window of an administrator is in front.
    if unsafe { SendInput(&[input], size_of::<INPUT>() as i32) } == 0 {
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
