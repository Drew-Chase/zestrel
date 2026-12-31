//! On Wayland a window may ask the desktop to leave its shortcuts alone. The keys come straight from the desktop, not
//! through the app, which only knows what they type and not where they are.

use std::ffi::c_void;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use gpui_kit::Window;
use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
use rustix::event::{PollFd, PollFlags, poll};
use wayland_client::backend::{Backend, ObjectId, WaylandError};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::wl_keyboard::{self, KeyState, WlKeyboard};
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::protocol::wl_seat::{self, Capability, WlSeat};
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum, delegate_noop};
use wayland_protocols::wp::keyboard_shortcuts_inhibit::zv1::client::zwp_keyboard_shortcuts_inhibit_manager_v1::ZwpKeyboardShortcutsInhibitManagerV1;
use wayland_protocols::wp::keyboard_shortcuts_inhibit::zv1::client::zwp_keyboard_shortcuts_inhibitor_v1::ZwpKeyboardShortcutsInhibitorV1;
use zestrel_session::keys;

/// Returns whether the key is wanted. Only those repeat. The app hears of all of them too.
type Listener = Box<dyn Fn(u16, bool) -> bool + Send>;

/// The app has one connection to the desktop, and it listens for as long as the app runs.
static KEYBOARD: OnceLock<Option<Keyboard>> = OnceLock::new();

/// Hears of every key until it is dropped.
pub struct Grab {
    /// Missing if the desktop keeps its shortcuts to itself.
    inhibitor: Option<ZwpKeyboardShortcutsInhibitorV1>,
    keyboard: &'static Keyboard,
}

struct Keyboard {
    connection: Connection,
    handle: QueueHandle<Keys>,
    seat: WlSeat,
    inhibitors: Option<ZwpKeyboardShortcutsInhibitManagerV1>,
    target: Target,
}

type Target = Arc<Mutex<Option<(Surface, Listener)>>>;

/// Only ever compared.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Surface(usize);

impl Grab {
    /// `None` when the desktop isn't a Wayland one. The app's own keys have to do then.
    /// With `takes_all` the desktop leaves its own shortcuts to the listener.
    pub fn new(
        window: &Window,
        takes_all: bool,
        listener: impl Fn(u16, bool) -> bool + Send + 'static,
    ) -> Option<Self> {
        let RawWindowHandle::Wayland(surface) = HasWindowHandle::window_handle(window).ok()?.as_raw() else {
            return None;
        };
        let keyboard = KEYBOARD
            .get_or_init(|| {
                Keyboard::new(window)
                    .inspect_err(|error| tracing::warn!("some keys can't be caught: {error:#}"))
                    .ok()
            })
            .as_ref()?;
        let pointer = surface.surface.as_ptr();
        *lock(&keyboard.target) = Some((Surface(pointer as usize), Box::new(listener)));
        let inhibitor = takes_all.then(|| keyboard.inhibit(pointer));
        let inhibitor = inhibitor
            .transpose()
            .inspect_err(|error| tracing::warn!("the desktop keeps its shortcuts: {error:#}"))
            .ok()
            .flatten();
        Some(Self { inhibitor, keyboard })
    }
}

impl Drop for Grab {
    fn drop(&mut self) {
        *lock(&self.keyboard.target) = None;
        if let Some(inhibitor) = &self.inhibitor {
            inhibitor.destroy();
            let _ = self.keyboard.connection.flush();
        }
    }
}

impl Keyboard {
    fn new(window: &Window) -> Result<Self> {
        let display = HasDisplayHandle::display_handle(window).context("the window has no desktop")?;
        let RawDisplayHandle::Wayland(display) = display.as_raw() else {
            anyhow::bail!("this is no Wayland desktop");
        };
        // Surfaces belong to a connection, so it has to be the app's. The app keeps it until it ends.
        let backend = unsafe { Backend::from_foreign_display(display.display.as_ptr().cast()) };
        let connection = Connection::from_backend(backend);
        let (globals, queue) = registry_queue_init::<Keys>(&connection)?;
        let handle = queue.handle();
        // From version 4 on, the desktop says how fast keys repeat.
        let seat: WlSeat = globals.bind(&handle, 4..=7, ())?;
        let inhibitors = globals.bind(&handle, 1..=1, ()).ok();
        let target = Target::default();
        let keys = Keys {
            target: target.clone(),
            keyboard: None,
            focused: None,
            repeat: None,
            held: None,
        };
        let own = connection.clone();
        std::thread::Builder::new().name("keyboard".to_owned()).spawn(move || {
            if let Err(error) = keys.follow(&own, queue) {
                tracing::warn!("no more keys can be caught: {error:#}");
            }
        })?;
        Ok(Self {
            connection,
            handle,
            seat,
            inhibitors,
            target,
        })
    }

    fn inhibit(&self, surface: *mut c_void) -> Result<ZwpKeyboardShortcutsInhibitorV1> {
        let manager = self.inhibitors.as_ref().context("it can't be asked")?;
        // The window exists, as it was just asked for its surface.
        let surface = unsafe { ObjectId::from_ptr(WlSurface::interface(), surface.cast()) }?;
        let surface = WlSurface::from_id(&self.connection, surface)?;
        let inhibitor = manager.inhibit_shortcuts(&surface, &self.seat, &self.handle, ());
        self.connection.flush()?;
        Ok(inhibitor)
    }
}

fn lock(target: &Target) -> MutexGuard<'_, Option<(Surface, Listener)>> {
    target.lock().unwrap_or_else(PoisonError::into_inner)
}

struct Keys {
    target: Target,
    keyboard: Option<WlKeyboard>,
    focused: Option<Surface>,
    /// How long until a held key repeats, and how long between repetitions.
    repeat: Option<(Duration, Duration)>,
    /// The key that repeats, and when it does next.
    held: Option<(u16, Instant)>,
}

impl Keys {
    fn follow(mut self, connection: &Connection, mut queue: EventQueue<Self>) -> Result<()> {
        loop {
            queue.dispatch_pending(&mut self)?;
            connection.flush()?;
            let Some(reading) = queue.prepare_read() else {
                continue;
            };
            let wait = (self.held)
                .map(|(_, next)| next.saturating_duration_since(Instant::now()))
                .map(|wait| wait.try_into())
                .transpose()?;
            let mut files = [PollFd::from_borrowed_fd(reading.connection_fd(), PollFlags::IN)];
            match poll(&mut files, wait.as_ref()) {
                Ok(0) | Err(rustix::io::Errno::INTR) => drop(reading),
                Ok(_) => match reading.read() {
                    // The app was faster, and took our events along.
                    Err(WaylandError::Io(error)) if error.kind() == std::io::ErrorKind::WouldBlock => {}
                    result => {
                        result?;
                    }
                },
                Err(error) => return Err(error.into()),
            }
            self.repeat();
        }
    }

    fn repeat(&mut self) {
        let now = Instant::now();
        let (Some((key, next)), Some((_, pause))) = (self.held, self.repeat) else {
            return;
        };
        if now >= next {
            // Repetitions that were missed are not made up for.
            self.held = self.send(key, true).then_some((key, now + pause));
        }
    }

    /// Returns whether somebody wanted it.
    fn send(&self, key: u16, is_down: bool) -> bool {
        match &*lock(&self.target) {
            Some((surface, listener)) if self.focused == Some(*surface) => listener(key, is_down),
            _ => false,
        }
    }

    fn press(&mut self, code: u32, is_down: bool) {
        let Some(key) = u16::try_from(code).ok().and_then(keys::from_linux) else {
            return;
        };
        let was_sent = self.send(key, is_down);
        match (is_down, self.repeat) {
            (true, Some((delay, _))) if was_sent && keys::repeats(key) => {
                self.held = Some((key, Instant::now() + delay));
            }
            (false, _) if self.held.is_some_and(|(held, _)| held == key) => self.held = None,
            _ => {}
        }
    }
}

impl Dispatch<WlSeat, ()> for Keys {
    fn event(
        keys: &mut Self,
        seat: &WlSeat,
        event: wl_seat::Event,
        _: &(),
        _: &Connection,
        handle: &QueueHandle<Self>,
    ) {
        let wl_seat::Event::Capabilities {
            capabilities: WEnum::Value(has),
        } = event
        else {
            return;
        };
        match (has.contains(Capability::Keyboard), &keys.keyboard) {
            (true, None) => keys.keyboard = Some(seat.get_keyboard(handle, ())),
            (false, Some(keyboard)) => {
                keyboard.release();
                (keys.keyboard, keys.focused, keys.held) = (None, None, None);
            }
            _ => {}
        }
    }
}

impl Dispatch<WlKeyboard, ()> for Keys {
    fn event(
        keys: &mut Self,
        _: &WlKeyboard,
        event: wl_keyboard::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_keyboard::Event::Enter { surface, .. } => {
                keys.focused = Some(Surface(surface.id().as_ptr() as usize));
                keys.held = None;
            }
            wl_keyboard::Event::Leave { .. } => (keys.focused, keys.held) = (None, None),
            wl_keyboard::Event::Key {
                key,
                state: WEnum::Value(state),
                ..
            } => keys.press(key, state == KeyState::Pressed),
            wl_keyboard::Event::RepeatInfo { rate, delay } => {
                // Zero means that nothing repeats.
                keys.repeat = u32::try_from(rate).ok().filter(|rate| *rate > 0).map(|rate| {
                    let delay = Duration::from_millis(delay.max(0) as u64);
                    (delay, Duration::from_secs(1) / rate)
                });
            }
            _ => {}
        }
    }
}

impl Dispatch<WlRegistry, GlobalListContents> for Keys {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

delegate_noop!(Keys: ZwpKeyboardShortcutsInhibitManagerV1);
delegate_noop!(Keys: ignore ZwpKeyboardShortcutsInhibitorV1);
