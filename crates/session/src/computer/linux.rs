//! The screen, the mouse and the keyboard of a Wayland desktop. Works on Hyprland and other desktops that let programs
//! make their own, with the protocols `wlr-virtual-pointer` and `virtual-keyboard`. KDE only allows it through a portal.

use std::collections::HashMap;
use std::fs::File;
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::fs::FileExt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::wl_keyboard::{self, KeymapFormat as Format, WlKeyboard};
use wayland_client::protocol::wl_output::{self, WlOutput};
use wayland_client::protocol::wl_pointer::{Axis, AxisSource, ButtonState};
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::protocol::wl_seat::WlSeat;
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum, delegate_noop};
use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1;
use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1;
use wayland_protocols_wlr::virtual_pointer::v1::client::zwlr_virtual_pointer_manager_v1::ZwlrVirtualPointerManagerV1;
use wayland_protocols_wlr::virtual_pointer::v1::client::zwlr_virtual_pointer_v1::ZwlrVirtualPointerV1;
use xkbcommon::xkb;
use zestrel_media::{Capture, Display};
use zestrel_net::{Cursor, MouseButton};

use super::emulated::Emulated;
use super::hyprland::Hyprland;
use super::portal::{self, NeedsPermission, Permission, Portal};
use crate::keys;
use crate::tracking::Tracking;

/// Programs do that themselves while a key is down.
pub const REPEATS_KEYS: bool = true;

/// Keeps the monitors on while this exists, if the desktop knows how to.
pub struct Awake(#[expect(dead_code, reason = "the wish ends with the connection")] Option<zbus::blocking::Connection>);

impl Awake {
    pub fn new() -> Self {
        let ask = || {
            let bus = zbus::blocking::Connection::session()?;
            let (service, path) = ("org.freedesktop.ScreenSaver", "/org/freedesktop/ScreenSaver");
            let reason = ("Zestrel", "Somebody uses this computer from another one");
            bus.call_method(Some(service), path, Some(service), "Inhibit", &reason)?;
            zbus::Result::Ok(bus)
        };
        Self(
            ask()
                .inspect_err(|error| tracing::debug!("the monitors may go to sleep: {error}"))
                .ok(),
        )
    }
}

/// How the screen of this desktop is reached.
pub enum Screens {
    Direct,
    Portal {
        permission: Permission,
        /// Only there while somebody watches.
        open: Mutex<Option<Arc<Portal>>>,
    },
}

impl Screens {
    /// Fails if this desktop doesn't offer everything that is needed, or has to be asked first.
    pub fn new(permission: Permission) -> Result<Self> {
        zestrel_media::displays()?.first().context("no monitor is connected")?;
        if !portal::is_used() {
            check()?;
            return Ok(Self::Direct);
        }
        ensure!(permission.is_given(), NeedsPermission);
        Ok(Self::Portal {
            permission,
            open: Mutex::default(),
        })
    }

    /// Starts using the permission, unless that happened already.
    fn portal(&self) -> Result<Option<Arc<Portal>>> {
        let Self::Portal { permission, open } = self else {
            return Ok(None);
        };
        let mut open = open.lock().unwrap_or_else(PoisonError::into_inner);
        if open.is_none() {
            *open = Some(Arc::new(permission.use_once()?));
        }
        Ok(open.clone())
    }

    pub fn displays(&self) -> Result<Vec<Display>> {
        let mut displays = zestrel_media::displays()?;
        if let Some(portal) = self.portal()? {
            displays.retain(|display| portal.monitor(display).is_some());
        }
        Ok(displays)
    }

    pub fn capture(&self, display: &Display) -> Result<Capture> {
        match self.portal()? {
            Some(portal) => {
                let monitor = portal.monitor(display).context("that monitor may not be seen")?;
                Capture::from_stream(display, portal.screens()?, monitor.node)
            }
            None => Capture::new(display),
        }
    }

    /// Whether the user ended it in the desktop.
    pub fn is_over(&self) -> bool {
        let Self::Portal { open, .. } = self else { return false };
        let open = open.lock().unwrap_or_else(PoisonError::into_inner);
        open.as_ref().is_some_and(|portal| portal.is_over())
    }

    pub fn stop(&self) {
        if let Self::Portal { open, .. } = self {
            open.lock().unwrap_or_else(PoisonError::into_inner).take();
        }
    }
}

fn check() -> Result<()> {
    let connection = Connection::connect_to_env()?;
    let (globals, _) = registry_queue_init::<Answers>(&connection)?;
    let list = globals.contents().clone_list();
    let needed = [
        zestrel_media::CAPTURE_PROTOCOL,
        ZwlrVirtualPointerManagerV1::interface().name,
        ZwpVirtualKeyboardManagerV1::interface().name,
    ];
    for name in needed {
        ensure!(
            list.iter().any(|global| global.interface == name),
            "this desktop has no {name}"
        );
    }
    Ok(())
}

pub fn is_blocked() -> bool {
    false
}

/// How often the desktop is asked where the pointer is.
const LOOK_EVERY: Duration = Duration::from_millis(50);

/// Uses the mouse and the keyboard.
#[derive(Default)]
pub struct Hands {
    devices: Mutex<Option<Devices>>,
    /// Instead of those, on desktops with a portal.
    emulated: Mutex<Option<Emulated>>,
    /// Finds out who moves the pointer, on desktops that say where it is.
    watch: Mutex<Option<Arc<Watch>>>,
}

struct Watch {
    desktop: Hyprland,
    tracking: Mutex<Tracking>,
}

impl Watch {
    fn tracking(&self) -> MutexGuard<'_, Tracking> {
        self.tracking.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Goes on until nobody else has this any more.
    fn start(desktop: Hyprland) -> Option<Arc<Self>> {
        let new = Arc::new(Self {
            desktop,
            tracking: Mutex::default(),
        });
        let watched = Arc::downgrade(&new);
        let follow = move || {
            while let Some(watch) = watched.upgrade() {
                match watch.desktop.pointer() {
                    Ok(place) => watch.tracking().see(place, Instant::now()),
                    Err(error) => tracing::debug!("nobody knows where the pointer is: {error:#}"),
                }
                drop(watch);
                std::thread::sleep(LOOK_EVERY);
            }
        };
        let thread = std::thread::Builder::new().name("pointer".to_owned()).spawn(follow);
        thread.is_ok().then_some(new)
    }
}

impl Hands {
    /// From now on the pointer moves on this monitor.
    pub fn start(&self, screens: &Screens, display: &Display) -> Result<()> {
        if let Some(portal) = screens.portal()? {
            let monitor = portal.monitor(display).context("that monitor may not be used")?;
            let size = (display.width, display.height);
            let mut emulated = self.emulated.lock().unwrap_or_else(PoisonError::into_inner);
            match emulated.as_mut() {
                Some(emulated) => emulated.show(monitor, size),
                None => *emulated = Some(Emulated::new(portal.hands()?, monitor, size)?),
            }
            return Ok(());
        }
        let devices = Devices::new(&display.name)?;
        *self.devices.lock().unwrap_or_else(PoisonError::into_inner) = Some(devices);
        let watch = Hyprland::find(&display.name).and_then(Watch::start);
        *self.watch.lock().unwrap_or_else(PoisonError::into_inner) = watch;
        Ok(())
    }

    pub fn stop(&self) {
        *self.emulated.lock().unwrap_or_else(PoisonError::into_inner) = None;
        *self.devices.lock().unwrap_or_else(PoisonError::into_inner) = None;
        *self.watch.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }

    fn watch(&self) -> Option<Arc<Watch>> {
        self.watch.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Returns whether this desktop has them.
    fn emulate(&self, act: impl FnOnce(&mut Emulated) -> Result<()>) -> bool {
        let mut emulated = self.emulated.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(found) = emulated.as_mut() else { return false };
        if let Err(error) = act(found) {
            tracing::warn!("the desktop takes no more input: {error:#}");
            *emulated = None;
        }
        true
    }

    /// Takes in where the desktop shows the pointer.
    pub fn look(&self, capture: &Capture) {
        self.emulate(|emulated| {
            emulated.see(capture.pointer());
            Ok(())
        });
    }

    /// Whether a program holds on to the pointer.
    pub fn is_pointer_held(&self) -> bool {
        if let Some(emulated) = &*self.emulated.lock().unwrap_or_else(PoisonError::into_inner) {
            return emulated.is_pointer_held();
        }
        self.watch().is_some_and(|watch| watch.tracking().is_held())
    }

    /// Which pointer other programs show is never told.
    pub fn cursor(&self) -> Cursor {
        match self.is_pointer_held() {
            true => Cursor::Hidden,
            false => Cursor::Arrow,
        }
    }

    fn with(&self, act: impl FnOnce(&mut Devices)) {
        let mut devices = self.devices.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(found) = devices.as_mut() {
            act(found);
            if let Err(error) = found.send() {
                tracing::warn!("the desktop takes no more input: {error:#}");
                *devices = None;
            }
        }
    }

    pub fn point(&self, x: u16, y: u16) {
        if self.emulate(|emulated| emulated.point(x, y)) {
            return;
        }
        if let Some(watch) = self.watch() {
            watch.tracking().put(watch.desktop.across(x, y), Instant::now());
        }
        self.with(|devices| {
            let (pointer, all) = (&devices.pointer, u32::from(u16::MAX) + 1);
            pointer.motion_absolute(devices.now(), x.into(), y.into(), all, all);
            pointer.frame();
        });
    }

    pub fn move_by(&self, x: i32, y: i32) {
        if self.emulate(|emulated| emulated.move_by(x, y)) {
            return;
        }
        if let Some(watch) = self.watch() {
            watch.tracking().moved(Instant::now());
        }
        self.with(|devices| {
            devices.pointer.motion(devices.now(), x.into(), y.into());
            devices.pointer.frame();
        });
    }

    pub fn last_used(&self) -> Option<Instant> {
        if let Some(emulated) = &*self.emulated.lock().unwrap_or_else(PoisonError::into_inner) {
            return emulated.last_used();
        }
        self.watch()?.tracking().last_used()
    }

    pub fn press_button(&self, button: MouseButton, is_down: bool) {
        // From Linux' input-event-codes.h.
        let code = match button {
            MouseButton::Left => 0x110,
            MouseButton::Right => 0x111,
            MouseButton::Middle => 0x112,
            MouseButton::Back => 0x113,
            MouseButton::Forward => 0x114,
        };
        if self.emulate(|emulated| emulated.press_button(code, is_down)) {
            return;
        }
        let state = match is_down {
            true => ButtonState::Pressed,
            false => ButtonState::Released,
        };
        self.with(|devices| {
            devices.pointer.button(devices.now(), code, state);
            devices.pointer.frame();
        });
    }

    pub fn scroll(&self, x: i16, y: i16) {
        // Down is positive here.
        if self.emulate(|emulated| emulated.scroll(x.into(), -i32::from(y))) {
            return;
        }
        self.with(|devices| {
            let time = devices.now();
            for (axis, (distance, steps)) in [
                (Axis::HorizontalScroll, wheel(x.into())),
                // Down is positive here.
                (Axis::VerticalScroll, wheel(-i32::from(y))),
            ] {
                if distance == 0. {
                    continue;
                }
                match steps {
                    Some(steps) => {
                        devices.pointer.axis_discrete(time, axis, distance, steps);
                        devices.pointer.axis_source(AxisSource::Wheel);
                    }
                    None => {
                        devices.pointer.axis(time, axis, distance);
                        devices.pointer.axis_source(AxisSource::Continuous);
                    }
                }
            }
            devices.pointer.frame();
        });
    }

    /// Programs repeat held keys themselves.
    pub fn press_key(&self, key: u16, is_down: bool, is_repeated: bool) {
        let Some(code) = keys::to_linux(key).filter(|_| !is_repeated) else {
            return;
        };
        if self.emulate(|emulated| emulated.press_key(code, is_down)) {
            return;
        }
        self.with(|devices| devices.press(code, is_down));
    }
}

/// How far a wheel scrolls, and how many whole steps that is. Steps have 120 parts.
fn wheel(amount: i32) -> (f64, Option<i32>) {
    const STEP: f64 = 15.;
    // Programs scroll several lines for a step, but take anything else as a distance on the screen.
    const LINES: f64 = 48.;
    let part = f64::from(amount) / 120.;
    match amount % 120 {
        0 => (part * STEP, Some(amount / 120)),
        _ => (part * LINES, None),
    }
}

#[derive(Default)]
struct Answers {
    names: HashMap<usize, String>,
    keymap: Option<(OwnedFd, u32)>,
}

struct Devices {
    connection: Connection,
    queue: EventQueue<Answers>,
    answers: Answers,
    pointer: ZwlrVirtualPointerV1,
    keyboard: ZwpVirtualKeyboardV1,
    /// Which keys like shift are held, because the desktop wants to be told.
    keys: xkb::State,
    start: Instant,
}

// The state is only a pointer to memory that nobody else uses.
unsafe impl Send for Devices {}

impl Devices {
    fn new(monitor: &str) -> Result<Self> {
        let connection = Connection::connect_to_env().context("no Wayland desktop is running")?;
        let (globals, mut queue) = registry_queue_init::<Answers>(&connection)?;
        let handle = queue.handle();
        let missing = "this desktop doesn't let other programs use the mouse and the keyboard";
        let pointers: ZwlrVirtualPointerManagerV1 = globals.bind(&handle, 2..=2, ()).context(missing)?;
        let keyboards: ZwpVirtualKeyboardManagerV1 = globals.bind(&handle, 1..=1, ()).context(missing)?;
        let seat: WlSeat = globals.bind(&handle, 1..=5, ()).context(missing)?;
        let real_keyboard = seat.get_keyboard(&handle, ());
        let list = globals.contents().clone_list();
        let outputs: Vec<WlOutput> = list
            .iter()
            .filter(|global| global.interface == WlOutput::interface().name && global.version >= 4)
            .enumerate()
            .map(|(index, global)| globals.registry().bind(global.name, 4, &handle, index))
            .collect();
        let mut answers = Answers::default();
        queue.roundtrip(&mut answers)?;

        let output = (outputs.iter().enumerate())
            .find(|(index, _)| answers.names.get(index).is_some_and(|name| name == monitor))
            .context("that monitor is gone")?
            .1;
        let pointer = pointers.create_virtual_pointer_with_output(Some(&seat), Some(output), &handle, ());
        // The same letters as on the keyboard in front of the computer.
        let (file, size) = answers.keymap.take().context("this computer has no keyboard layout")?;
        let keyboard = keyboards.create_virtual_keyboard(&seat, &handle, ());
        keyboard.keymap(Format::XkbV1.into(), file.as_fd(), size);
        let keys = xkb::State::new(&read_keymap(file, size)?);
        if real_keyboard.version() >= 3 {
            real_keyboard.release();
        }
        queue.roundtrip(&mut answers)?;
        Ok(Self {
            connection,
            queue,
            answers,
            pointer,
            keyboard,
            keys,
            start: Instant::now(),
        })
    }

    /// In milliseconds, from any start.
    fn now(&self) -> u32 {
        self.start.elapsed().as_millis() as u32
    }

    fn press(&mut self, code: u16, is_down: bool) {
        // Keymaps count from 8 for historical reasons.
        let key = xkb::Keycode::new(u32::from(code) + 8);
        let direction = match is_down {
            true => xkb::KeyDirection::Down,
            false => xkb::KeyDirection::Up,
        };
        self.keyboard.key(self.now(), code.into(), is_down.into());
        if self.keys.update_key(key, direction) != 0 {
            let held = |kind| self.keys.serialize_mods(kind);
            self.keyboard.modifiers(
                held(xkb::STATE_MODS_DEPRESSED),
                held(xkb::STATE_MODS_LATCHED),
                held(xkb::STATE_MODS_LOCKED),
                self.keys.serialize_layout(xkb::STATE_LAYOUT_EFFECTIVE),
            );
        }
    }

    fn send(&mut self) -> Result<()> {
        self.connection.flush()?;
        // Nothing that the desktop says matters, but it has to be taken away. An error also comes from here.
        if let Some(reading) = self.queue.prepare_read() {
            match reading.read() {
                Err(wayland_client::backend::WaylandError::Io(error))
                    if error.kind() == std::io::ErrorKind::WouldBlock => {}
                result => {
                    result?;
                }
            }
        }
        self.queue.dispatch_pending(&mut self.answers)?;
        Ok(())
    }
}

impl Drop for Devices {
    fn drop(&mut self) {
        self.pointer.destroy();
        self.keyboard.destroy();
        let _ = self.connection.flush();
    }
}

fn read_keymap(file: OwnedFd, size: u32) -> Result<xkb::Keymap> {
    ensure!(size < 16 << 20, "the keyboard layout is too large");
    let mut text = vec![0; size as usize];
    File::from(file).read_exact_at(&mut text, 0)?;
    // It ends with a zero, like texts in C.
    let end = text.iter().position(|byte| *byte == 0).unwrap_or(text.len());
    text.truncate(end);
    let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
    let (format, flags) = (xkb::KEYMAP_FORMAT_TEXT_V1, xkb::KEYMAP_COMPILE_NO_FLAGS);
    xkb::Keymap::new_from_string(&context, String::from_utf8(text)?, format, flags)
        .context("the keyboard layout can't be read")
}

impl Dispatch<WlRegistry, GlobalListContents> for Answers {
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

impl Dispatch<WlOutput, usize> for Answers {
    fn event(
        answers: &mut Self,
        _: &WlOutput,
        event: wl_output::Event,
        index: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_output::Event::Name { name } = event {
            answers.names.insert(*index, name);
        }
    }
}

impl Dispatch<WlKeyboard, ()> for Answers {
    fn event(
        answers: &mut Self,
        _: &WlKeyboard,
        event: wl_keyboard::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_keyboard::Event::Keymap {
            format: WEnum::Value(Format::XkbV1),
            fd,
            size,
        } = event
        {
            answers.keymap = Some((fd, size));
        }
    }
}

delegate_noop!(Answers: ignore WlSeat);
delegate_noop!(Answers: ZwlrVirtualPointerManagerV1);
delegate_noop!(Answers: ZwlrVirtualPointerV1);
delegate_noop!(Answers: ZwpVirtualKeyboardManagerV1);
delegate_noop!(Answers: ZwpVirtualKeyboardV1);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wheels_scroll_in_steps() {
        assert_eq!(wheel(120), (15., Some(1)));
        assert_eq!(wheel(-240), (-30., Some(-2)));
        assert_eq!(wheel(30), (12., None));
        assert_eq!(wheel(0).0, 0.);
    }

    /// Start a program that locks the pointer for a few seconds, on the monitor named in `ZESTREL_MONITOR`.
    #[test]
    #[ignore = "needs Hyprland, a game, and nobody at the mouse"]
    fn games_are_noticed() {
        let name = std::env::var("ZESTREL_MONITOR").unwrap();
        let displays = zestrel_media::displays().unwrap();
        let display = displays.iter().find(|display| display.name == name).unwrap();
        let hands = Hands::default();
        hands.start(&Screens::Direct, display).unwrap();
        let (start, mut was_held, mut changes) = (Instant::now(), false, Vec::new());
        while start.elapsed() < Duration::from_secs(14) && changes.len() < 2 {
            let (sin, cos) = (start.elapsed().as_secs_f64() * 3.).sin_cos();
            // Like a viewer, which sends distances once it knows.
            match was_held {
                true => hands.move_by((cos * 6.) as i32, (sin * 6.) as i32),
                false => hands.point((32768. + cos * 6000.) as u16, (32768. + sin * 6000.) as u16),
            }
            if hands.is_pointer_held() != was_held {
                was_held = !was_held;
                changes.push(start.elapsed());
                println!("held: {was_held} after {:?}", start.elapsed());
            }
            std::thread::sleep(Duration::from_millis(16));
        }
        assert_eq!(changes.len(), 2);
    }
}
