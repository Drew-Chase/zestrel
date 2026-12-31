//! Mouse and keyboard through libei, which desktops offer to programs that the user allowed to use them.

use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use reis::PendingRequestResult;
use reis::ei::button::ButtonState;
use reis::ei::handshake::ContextType;
use reis::ei::keyboard::KeyState;
use reis::ei::{self, Interface};
use reis::event::{Device, DeviceCapability, EiEvent, EiEventConverter};
use reis::handshake::EiHandshaker;
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::time::{ClockId, clock_gettime};
use zestrel_media::Pointer;

use super::portal::Monitor;
use crate::tracking::Tracking;

/// How long the desktop may take to prepare them.
const PATIENCE: Duration = Duration::from_secs(5);

/// What the desktop made for this program. Only used while `is_ready`.
struct Tool {
    device: Device,
    is_ready: bool,
}

pub struct Emulated {
    context: ei::Context,
    converter: EiEventConverter,
    tools: Vec<Tool>,
    /// How often something was started.
    starts: u32,
    monitor: Monitor,
    /// How large the pictures are.
    size: (u32, u32),
    /// In places of the picture.
    tracking: Tracking,
    pointer: Option<Pointer>,
}

// The library only keeps functions that nobody gave it.
unsafe impl Send for Emulated {}

impl Emulated {
    pub fn new(file: OwnedFd, monitor: Monitor, size: (u32, u32)) -> Result<Self> {
        let context = ei::Context::new(UnixStream::from(file))?;
        let end = Instant::now() + PATIENCE;
        let mut greeting = EiHandshaker::new(zestrel_brand::NAME, ContextType::Sender);
        let greeted = loop {
            let Some(event) = next(&context)? else {
                wait(&context, end)?;
                continue;
            };
            if let Some(answer) = greeting.handle_event(event)? {
                break answer;
            }
        };
        let mut this = Self {
            converter: EiEventConverter::new(&context, greeted),
            context,
            tools: Vec::new(),
            starts: 0,
            monitor,
            size,
            tracking: Tracking::default(),
            pointer: None,
        };
        loop {
            this.listen()?;
            if this.find::<ei::Pointer>().is_some()
                && this.find::<ei::PointerAbsolute>().is_some()
                && this.find::<ei::Keyboard>().is_some()
            {
                return Ok(this);
            }
            wait(&this.context, end)?;
        }
    }

    /// From now on the pointer moves on this monitor.
    pub fn show(&mut self, monitor: Monitor, size: (u32, u32)) {
        (self.monitor, self.size) = (monitor, size);
        (self.tracking, self.pointer) = (Tracking::default(), None);
    }

    /// Handles what the desktop said.
    fn listen(&mut self) -> Result<()> {
        loop {
            while let Some(event) = next(&self.context)? {
                self.converter.handle_event(event)?;
            }
            while let Some(event) = self.converter.next_event() {
                self.hear(event)?;
            }
            self.flush()?;
            let taken_back = "the desktop took the mouse and the keyboard back";
            if self.context.read().context(taken_back)? == 0 {
                return Ok(());
            }
        }
    }

    fn hear(&mut self, event: EiEvent) -> Result<()> {
        match event {
            EiEvent::Disconnected(why) => bail!(
                "the desktop took the mouse and the keyboard back: {}",
                why.explanation.unwrap_or_default()
            ),
            EiEvent::SeatAdded(added) => {
                use DeviceCapability::*;
                let wanted = Pointer | PointerAbsolute | Keyboard | Scroll | Button;
                added.seat.bind_capabilities(wanted);
            }
            EiEvent::DeviceAdded(added) => self.tools.push(Tool {
                device: added.device,
                is_ready: false,
            }),
            EiEvent::DeviceRemoved(removed) => self.tools.retain(|tool| tool.device != removed.device),
            EiEvent::DevicePaused(paused) => {
                for tool in &mut self.tools {
                    tool.is_ready &= tool.device != paused.device;
                }
            }
            EiEvent::DeviceResumed(resumed) => {
                self.starts += 1;
                resumed.device.device().start_emulating(resumed.serial, self.starts);
                for tool in &mut self.tools {
                    tool.is_ready |= tool.device == resumed.device;
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn find<T: Interface>(&self) -> Option<(&Device, T)> {
        let ready = self.tools.iter().filter(|tool| tool.is_ready);
        ready
            .filter_map(|tool| Some((&tool.device, tool.device.interface::<T>()?)))
            .next()
    }

    fn with<T: Interface>(&mut self, act: impl FnOnce(&T)) -> Result<()> {
        self.listen()?;
        if let Some((device, tool)) = self.find::<T>() {
            act(&tool);
            let now = clock_gettime(ClockId::Monotonic);
            let now = now.tv_sec as u64 * 1_000_000 + now.tv_nsec as u64 / 1000;
            device.device().frame(self.converter.connection().serial(), now);
        }
        self.flush()
    }

    fn flush(&self) -> Result<()> {
        match self.context.flush() {
            Ok(()) | Err(rustix::io::Errno::AGAIN) => Ok(()),
            Err(error) => Err(error).context("the desktop took the mouse and the keyboard back"),
        }
    }

    pub fn point(&mut self, x: u16, y: u16) -> Result<()> {
        let part = |at: u16| f64::from(at) / 65_536.;
        let across = |at: u16, start: i32, length: i32| (f64::from(start) + f64::from(length) * part(at)) as f32;
        let picture = (f64::from(self.size.0) * part(x), f64::from(self.size.1) * part(y));
        self.tracking.put(picture, Instant::now());
        let Monitor { place, size, .. } = self.monitor;
        let (x, y) = (across(x, place.0, size.0), across(y, place.1, size.1));
        self.with(|pointer: &ei::PointerAbsolute| pointer.motion_absolute(x, y))
    }

    pub fn move_by(&mut self, x: i32, y: i32) -> Result<()> {
        self.tracking.moved(Instant::now());
        self.with(|pointer: &ei::Pointer| pointer.motion_relative(x as f32, y as f32))
    }

    pub fn press_button(&mut self, code: u32, is_down: bool) -> Result<()> {
        let state = match is_down {
            true => ButtonState::Press,
            false => ButtonState::Released,
        };
        self.with(|button: &ei::Button| button.button(code, state))
    }

    /// 120 for one step, down and to the right.
    pub fn scroll(&mut self, x: i32, y: i32) -> Result<()> {
        self.with(|wheel: &ei::Scroll| wheel.scroll_discrete(x, y))
    }

    pub fn press_key(&mut self, code: u16, is_down: bool) -> Result<()> {
        let state = match is_down {
            true => KeyState::Press,
            false => KeyState::Released,
        };
        self.with(|keyboard: &ei::Keyboard| keyboard.key(code.into(), state))
    }

    /// Takes in where the desktop shows the pointer.
    pub fn see(&mut self, pointer: Option<Pointer>) {
        if let Some(pointer) = pointer.filter(|pointer| !pointer.is_hidden) {
            self.tracking.see((pointer.x.into(), pointer.y.into()), Instant::now());
        }
        self.pointer = pointer;
    }

    pub fn is_pointer_hidden(&self) -> bool {
        self.pointer.is_some_and(|pointer| pointer.is_hidden)
    }

    pub fn last_used(&self) -> Option<Instant> {
        self.tracking.last_used()
    }
}

fn next(context: &ei::Context) -> Result<Option<ei::Event>> {
    loop {
        match context.pending_event() {
            None => return Ok(None),
            Some(PendingRequestResult::Request(event)) => return Ok(Some(event)),
            Some(PendingRequestResult::ParseError(error)) => return Err(error).context("the desktop makes no sense"),
            // About something that is gone.
            Some(PendingRequestResult::InvalidObject(_)) => {}
        }
    }
}

/// Until the desktop says something.
fn wait(context: &ei::Context, end: Instant) -> Result<()> {
    let left = end.saturating_duration_since(Instant::now());
    let limit = Timespec::try_from(left)?;
    let _ = context.flush();
    let ready = poll(&mut [PollFd::new(context, PollFlags::IN)], Some(&limit))?;
    ensure!(ready > 0, "the desktop doesn't answer");
    context.read()?;
    Ok(())
}
