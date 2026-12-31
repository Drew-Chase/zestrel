//! The window that shows another computer and controls it.

mod info;

use std::time::{Duration, Instant};

use gpui_kit::{
    AnyElement, AnyWindowHandle, App, AppContext, Bounds, Context, CursorStyle, Div, FocusHandle, Focusable,
    InteractiveElement, IntoElement, KeyUpEvent, Modifiers, ModifiersChangedEvent, MouseButton, MouseDownEvent,
    MouseUpEvent, NavigationDirection, ParentElement, Pixels, Point, Render, ScrollDelta, ScrollEvent, SharedString,
    Size, StatefulInteractiveElement, Styled, Subscription, Task, TestSupportExt, WeakEntity, Window, WindowOptions,
    canvas, div, point, prelude::FluentBuilder, px, rgb, size,
};
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
use tokio::sync::watch;
use uuid::Uuid;
use zestrel_media::placed;
use zestrel_net::{Cursor, Input, MouseButton as Button, Screen as Monitor};
use zestrel_protocol::Control;
use zestrel_session::{Ended, Event, Visit, keys};
use zestrel_sound::Volume;

use self::info::{History, Sizes};
use crate::controls::{heading, lead, main_button, small_button};
use crate::modes;
use crate::online::Line;
use crate::settings::Settings;
use crate::shell::Shell;
#[cfg(not(target_os = "macos"))]
use crate::shortcuts::{Finder, Found};
use crate::shortcuts::{Keys, Shortcut, Shortcuts};
use crate::video::{self, Screen};
use crate::window_frame::{self, Framed, title_bar};
use crate::{theme, window_options};

const START_SIZE: Size<Pixels> = size(px(1280.), px(720. + window_frame::HEIGHT));
const MIN_SIZE: Size<Pixels> = size(px(640.), px(400.));
/// In full screen, the bar appears when the pointer touches the upper edge.
const EDGE: Pixels = px(2.);
/// What systems make of one step of a wheel.
const LINES_PER_STEP: f32 = 3.;
const PIXELS_PER_STEP: f32 = 60.;
/// In the units of a wheel.
const STEP: f32 = 120.;
/// What the bar shows instead of its other buttons.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Choice {
    Mode,
    Sound,
}

const LOUDER: u8 = 10;
/// How often the numbers are looked at.
const TICK: Duration = Duration::from_millis(500);
const INFO_GAP: Pixels = px(12.);

enum State {
    Connecting,
    Connected,
    Ended(&'static str),
}

pub struct SessionWindow {
    shell: WeakEntity<Shell>,
    device: Uuid,
    name: SharedString,
    line: Line,
    state: State,
    screen: Screen,
    /// Goes away before the screen is finished.
    visit: Option<Visit>,
    monitors: Vec<Monitor>,
    shown: String,
    cursor: CursorStyle,
    picture: Option<video::Picture>,
    /// Where the video may appear.
    area: Bounds<Pixels>,
    focus: FocusHandle,
    modifiers: Modifiers,
    has_caps_lock: Option<bool>,
    /// What is left of scrolling after whole units were sent.
    scrolled: Point<f32>,
    #[cfg(not(target_os = "macos"))]
    grab: Option<crate::keyboard::Grab>,
    /// The other computer gets every key, and this one none.
    #[cfg(not(target_os = "macos"))]
    sends_keys: bool,
    /// The user took mouse and keyboard back, to reach this desktop's own shortcuts.
    is_keyboard_here: bool,
    /// Holds on to the pointer for a program that does the same over there.
    #[cfg(not(target_os = "macos"))]
    lock: Option<crate::pointer::Lock>,
    /// Whether a program over there holds on to the pointer.
    is_locked_there: bool,
    /// What the user decided instead, until the next program does something else.
    lock_choice: Option<bool>,
    /// The other computer understands distances.
    takes_distances: bool,
    is_over_video: bool,
    /// What the user wants to use of the other computer.
    mode: Control,
    /// What its owner allows.
    allowed: Control,
    /// What nobody over there uses right now.
    left_over: Control,
    /// The other computer sends its sound.
    offers_sound: bool,
    /// In percent.
    loudness: u8,
    is_muted: bool,
    volume: Volume,
    open: Option<Choice>,
    shows_info: bool,
    history: History,
    /// Which keys the user chose for them.
    keys: watch::Receiver<Shortcuts>,
    shortcuts: UnboundedSender<Shortcut>,
    /// Whether the other computer can do what Ctrl+Alt+Del does.
    takes_attention: bool,
    is_bar_wanted: bool,
    has_system_frame: bool,
    may_drag_window: bool,
    _work: Task<()>,
    _pictures: Task<()>,
    _clock: Task<()>,
    _shortcuts: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl Shell {
    /// Opens a window that connects to a computer, or shows the one that's already there.
    pub(crate) fn connect(&mut self, device: Uuid, name: String, cx: &mut Context<Self>) {
        if let Some(window) = self.sessions.get(&device)
            && window.update(cx, |_, window, _| window.activate_window()).is_ok()
        {
            return;
        }
        let Some(online) = self.online() else { return };
        let line = online.line.clone();
        let is_system_frame = self.settings.system_window_frame;
        let settings = self.settings.clone();
        let owner = (cx.weak_entity(), self.shortcuts.subscribe());
        let options = WindowOptions {
            // People also watch a computer while they work on this one.
            inactive_frame_interval: None,
            ..window_options(&name, START_SIZE, MIN_SIZE, is_system_frame, cx)
        };
        let opening = gpui_kit::open_window(options, cx, move |window, cx| {
            cx.new(|cx| SessionWindow::new(owner, device, name.into(), line, &settings, window, cx))
        });
        cx.spawn(async move |this, cx| match opening.await {
            Ok((window, _)) => {
                this.update(cx, |shell, _| shell.sessions.insert(device, window)).ok();
            }
            Err(error) => tracing::error!("no window opened: {error:#}"),
        })
        .detach();
    }

    pub(crate) fn close_sessions(&mut self, cx: &mut App) {
        for (_, window) in self.sessions.drain() {
            close_later(window, cx);
        }
    }
}

/// Not in the middle of another window's update.
fn close_later(window: AnyWindowHandle, cx: &App) {
    cx.spawn(async move |cx| {
        window
            .update(cx, |_, window, cx| {
                // The same way as a click on the close button, so the video ends first.
                window.dispatch_action(Box::new(CloseSession), cx);
            })
            .ok();
    })
    .detach();
}

gpui_kit::actions!(zestrel, [CloseSession]);

impl SessionWindow {
    fn new(
        (shell, keys): (WeakEntity<Shell>, watch::Receiver<Shortcuts>),
        device: Uuid,
        name: SharedString,
        line: Line,
        settings: &Settings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (mode, shows_info, loudness) = (settings.mode(device), settings.shows_info, settings.volume.min(100));
        let (is_muted, has_system_frame) = (settings.is_muted, settings.system_window_frame);
        let screen = Screen::new(window);
        let mut pictures = screen.pictures();
        let _pictures = cx.spawn_in(window, async move |this, cx| {
            while pictures.changed().await.is_ok() {
                let picture = pictures.borrow_and_update().clone();
                let shown = this.update_in(cx, |this: &mut Self, window, cx| this.show(picture, window, cx));
                if shown.is_err() {
                    return;
                }
            }
        });
        // Keeps the numbers in the bar fresh.
        let _clock = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                if this.update(cx, Self::measure).is_err() {
                    return;
                }
            }
        });
        let (shortcuts, mut pressed) = unbounded_channel();
        let _shortcuts = cx.spawn_in(window, async move |this, cx| {
            while let Some(shortcut) = pressed.recv().await {
                if this
                    .update_in(cx, |this, window, cx| this.obey(shortcut, window, cx))
                    .is_err()
                {
                    return;
                }
            }
        });
        let this = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            this.update(cx, |this, cx| this.finish(window, cx)).ok();
            true
        });
        let own_window = window.window_handle();
        let this = cx.weak_entity();
        // Before any shortcut of the app gets the key.
        let strokes = cx.intercept_keystrokes(move |event, window, cx| {
            if window.window_handle() != own_window {
                return;
            }
            let stroke = &event.keystroke;
            this.update(cx, |this, cx| {
                if this.press(&stroke.key, stroke.modifiers, window, cx) {
                    cx.stop_propagation();
                    cx.notify();
                }
            })
            .ok();
        });
        let activation = cx.observe_window_activation(window, |this, window, _| this.follow_focus(window));
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let mut this = Self {
            shell,
            device,
            name,
            line,
            state: State::Connecting,
            screen,
            visit: None,
            monitors: Vec::new(),
            shown: String::new(),
            cursor: CursorStyle::Arrow,
            picture: None,
            area: Bounds::default(),
            focus,
            modifiers: Modifiers::default(),
            has_caps_lock: None,
            scrolled: Point::default(),
            #[cfg(not(target_os = "macos"))]
            grab: None,
            #[cfg(not(target_os = "macos"))]
            sends_keys: false,
            is_keyboard_here: false,
            #[cfg(not(target_os = "macos"))]
            lock: None,
            is_locked_there: false,
            lock_choice: None,
            takes_distances: false,
            is_over_video: false,
            mode,
            allowed: Control::ALL,
            left_over: Control::ALL,
            offers_sound: false,
            loudness,
            is_muted,
            volume: Volume::new(f32::from(loudness) / 100.),
            open: None,
            shows_info,
            history: History::default(),
            keys,
            shortcuts,
            takes_attention: false,
            is_bar_wanted: false,
            has_system_frame,
            may_drag_window: false,
            _work: Task::ready(()),
            _pictures,
            _clock,
            _shortcuts,
            _subscriptions: vec![strokes, activation],
        };
        this.start(window, cx);
        this
    }

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.visit = None;
        self.takes_attention = false;
        self.state = State::Connecting;
        self.is_keyboard_here = false;
        (self.is_locked_there, self.lock_choice, self.takes_distances) = (false, None, false);
        self.offers_sound = false;
        (self.allowed, self.left_over) = (Control::ALL, Control::ALL);
        self.history = History::default();
        let (line, device) = (self.line.clone(), self.device);
        let player = self.screen.player();
        self._work = cx.spawn_in(window, async move |this, cx| {
            let (sender, mut events) = unbounded_channel();
            let way = line.find(device).await;
            let started = this.update_in(cx, |this, window, cx| match way {
                Ok(way) => this.visit = Some(way.visit(sender, player)),
                Err(error) => {
                    tracing::info!("no session: {error}");
                    this.end("Zestrel can't reach that computer right now.", window, cx);
                }
            });
            if started.is_err() {
                return;
            }
            while let Some(event) = events.recv().await {
                if this
                    .update_in(cx, |this, window, cx| this.follow(event, window, cx))
                    .is_err()
                {
                    return;
                }
            }
        });
        cx.notify();
    }

    fn follow(&mut self, event: Event, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            Event::Connected => {
                self.state = State::Connected;
                if let Some(visit) = &self.visit {
                    visit.use_only(self.mode);
                }
                // Full screen doesn't only begin with our own button.
                #[cfg(target_os = "linux")]
                std::thread::spawn(crate::hyprland::keep_hdr);
                self.follow_focus(window);
            }
            Event::Screens { screens, shown } => {
                self.monitors = screens;
                self.shown = shown;
            }
            // A new look would make a hidden pointer visible.
            Event::Cursor(cursor) if !self.has_lock() => self.cursor = pointer(cursor).unwrap_or(self.cursor),
            Event::Cursor(_) => {}
            Event::TakesAttention => self.takes_attention = true,
            Event::Offers { relative_mouse, sound } => {
                self.takes_distances = relative_mouse;
                // Macs can't play it yet.
                self.offers_sound = sound && cfg!(not(target_os = "macos"));
                self.listen();
                self.follow_focus(window);
            }
            Event::Lock(is_locked) => {
                self.is_locked_there = is_locked;
                self.lock_choice = None;
                self.follow_focus(window);
            }
            Event::Allowed(allowed) => {
                self.allowed = allowed;
                self.follow_focus(window);
            }
            Event::Paused(left_over) => self.left_over = left_over,
            Event::Ended(ended) => self.end(reason(ended), window, cx),
        }
        cx.notify();
    }

    fn end(&mut self, reason: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        self.visit = None;
        self.state = State::Ended(reason);
        self.follow_focus(window);
        if window.is_fullscreen() {
            window.toggle_fullscreen();
        }
        cx.notify();
    }

    /// Ends the session before the window closes.
    fn finish(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self._work = Task::ready(());
        self.visit = None;
        self.state = State::Ended("");
        self.follow_focus(window);
        self.show(None, window, cx);
        self.screen.finish();
    }

    fn show(&mut self, picture: Option<video::Picture>, window: &mut Window, cx: &mut Context<Self>) {
        let old = std::mem::replace(&mut self.picture, picture);
        #[cfg(not(target_os = "macos"))]
        if let Some(old) = old {
            // Every picture is a new one to the app, which would keep them all.
            window.drop_image(old).ok();
        }
        #[cfg(target_os = "macos")]
        let _ = (old, window);
        cx.notify();
    }

    fn is_live(&self) -> bool {
        matches!(self.state, State::Connected)
    }

    fn act(&self, input: Input) {
        if let Some(visit) = self.visit.as_ref().filter(|_| self.is_live()) {
            visit.act(input);
        }
    }

    /// What works on the other computer, as far as this window knows.
    fn uses(&self) -> Control {
        self.mode.and(self.allowed)
    }

    fn measure(&mut self, cx: &mut Context<Self>) {
        if let Some(info) = self.visit.as_ref().filter(|_| self.is_live()).and_then(Visit::info) {
            self.history.add(info, Instant::now());
            cx.notify();
        }
    }

    fn obey(&mut self, shortcut: Shortcut, window: &mut Window, cx: &mut Context<Self>) {
        match shortcut {
            Shortcut::Free => {
                self.is_keyboard_here = true;
                self.follow_focus(window);
            }
            Shortcut::Lock if self.takes_distances => {
                self.lock_choice = Some(!self.wants_lock());
                self.is_keyboard_here = false;
                self.follow_focus(window);
            }
            Shortcut::Lock => {}
            Shortcut::Info => self.toggle_info(cx),
        }
        cx.notify();
    }

    fn toggle_info(&mut self, cx: &mut Context<Self>) {
        self.shows_info ^= true;
        let shows_info = self.shows_info;
        self.remember(cx, move |settings| settings.shows_info = shows_info);
        cx.notify();
    }

    fn use_only(&mut self, mode: Control, window: &mut Window, cx: &mut Context<Self>) {
        (self.mode, self.open) = (mode, None);
        if let Some(visit) = &self.visit {
            visit.use_only(mode);
        }
        self.follow_focus(window);
        let device = self.device;
        self.remember(cx, move |settings| settings.set_mode(device, mode));
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn remember(&self, cx: &mut Context<Self>, change: impl FnOnce(&mut Settings)) {
        let saved = self.shell.update(cx, |shell, cx| {
            change(&mut shell.settings);
            shell.save_settings(cx);
        });
        if saved.is_err() {
            tracing::debug!("the app is ending, so nothing is remembered");
        }
    }

    fn wants_lock(&self) -> bool {
        self.lock_choice.unwrap_or(self.is_locked_there)
    }

    fn has_lock(&self) -> bool {
        #[cfg(not(target_os = "macos"))]
        return self.lock.is_some();
        #[cfg(target_os = "macos")]
        false
    }

    /// The other computer gets mouse and keyboard only while this window has them.
    fn follow_focus(&mut self, window: &Window) {
        let has_focus = window.is_window_active() && self.is_live() && !self.is_keyboard_here;
        let has_keyboard = has_focus && self.uses().keyboard;
        #[cfg(not(target_os = "macos"))]
        {
            // Without the keyboard, it still finds the shortcuts, also while the pointer is locked.
            if self.grab.is_some() && (!has_focus || self.sends_keys != has_keyboard) {
                self.grab = None;
            }
            if let Some(visit) = self.visit.as_ref().filter(|_| has_focus && self.grab.is_none()) {
                let (sender, shortcuts) = (visit.sender(), self.shortcuts.clone());
                let finder = std::sync::Mutex::new(Finder::new(*self.keys.borrow()));
                self.sends_keys = has_keyboard;
                self.grab = crate::keyboard::Grab::new(window, has_keyboard, move |key, is_down| {
                    let mut finder = finder.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                    match finder.look(key, is_down) {
                        Found::Nothing if !has_keyboard => return false,
                        Found::Nothing => sender.act(Input::Key { key, is_down }),
                        Found::Rest => {}
                        Found::Shortcut(shortcut) => {
                            let _ = shortcuts.send(shortcut);
                        }
                    }
                    true
                });
            }
            let is_locked =
                has_focus && self.uses().mouse && self.takes_distances && self.is_over_video && self.wants_lock();
            match (is_locked, &self.lock, &self.visit) {
                (true, None, Some(visit)) => {
                    let sender = visit.sender();
                    self.lock = crate::pointer::Lock::new(window, move |input| sender.act(input));
                }
                (false, Some(_), _) => self.lock = None,
                _ => {}
            }
        }
        #[cfg(target_os = "macos")]
        let _ = &self.shortcuts;
        if !has_keyboard {
            self.modifiers = Modifiers::default();
            self.act(Input::ReleaseAll);
        }
    }

    /// Whether keys come straight from the keyboard, and shortcuts with them.
    fn has_grab(&self) -> bool {
        #[cfg(not(target_os = "macos"))]
        return self.grab.is_some();
        #[cfg(target_os = "macos")]
        false
    }

    /// Whether the app has to pass on what it hears about keys.
    fn passes_keys(&self) -> bool {
        !self.has_grab() && !self.is_keyboard_here && self.uses().keyboard
    }

    /// Returns whether the other computer got the key.
    fn press(&mut self, name: &str, modifiers: Modifiers, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.is_live() {
            return false;
        }
        let shortcut = Keys::from_name(name, modifiers).and_then(|keys| self.keys.borrow().find(keys));
        if self.has_grab() {
            // Whoever listens there already has it, so the app must not react as well.
            return shortcut.is_some() || self.uses().keyboard;
        }
        if let Some(shortcut) = shortcut {
            self.obey(shortcut, window, cx);
            return true;
        }
        if !self.passes_keys() || !self.focus.is_focused(window) {
            return false;
        }
        self.hold(modifiers);
        let Some(key) = keys::from_name(name) else {
            return false;
        };
        self.act(Input::Key { key, is_down: true });
        if cfg!(target_os = "macos") && modifiers.platform {
            // Macs don't say when a key is let go while command is held.
            self.act(Input::Key { key, is_down: false });
        }
        true
    }

    fn release(&mut self, event: &KeyUpEvent) {
        if let Some(key) = keys::from_name(&event.keystroke.key).filter(|_| self.passes_keys()) {
            self.act(Input::Key { key, is_down: false });
        }
    }

    /// Presses and releases what changed about shift and its friends.
    fn hold(&mut self, new: Modifiers) {
        if !self.passes_keys() {
            return;
        }
        let old = std::mem::replace(&mut self.modifiers, new);
        // Command does what control does elsewhere, so copying works as usual.
        let control = |held: Modifiers| held.control || (cfg!(target_os = "macos") && held.platform);
        let system = |held: Modifiers| !cfg!(target_os = "macos") && held.platform;
        let all = [
            (control(old), control(new), keys::LEFT_CONTROL),
            (old.shift, new.shift, keys::LEFT_SHIFT),
            (old.alt, new.alt, keys::LEFT_ALT),
            (system(old), system(new), keys::LEFT_SYSTEM),
        ];
        for (was_down, is_down, key) in all {
            if was_down != is_down {
                self.act(Input::Key { key, is_down });
            }
        }
    }

    fn change_modifiers(&mut self, event: &ModifiersChangedEvent) {
        self.hold(event.modifiers);
        if !self.passes_keys() {
            return;
        }
        let had = self.has_caps_lock.replace(event.capslock.on);
        if had.is_some_and(|had| had != event.capslock.on) {
            for is_down in [true, false] {
                self.act(Input::Key {
                    key: keys::CAPS_LOCK,
                    is_down,
                });
            }
        }
    }

    fn move_to(&mut self, position: Point<Pixels>) {
        #[cfg(not(target_os = "macos"))]
        if let Some(lock) = &self.lock {
            // The distances say it all, and they have to arrive before a click does.
            lock.flush();
            return;
        }
        if !self.uses().mouse {
            return;
        }
        let Some(monitor) = self.monitors.iter().find(|monitor| monitor.id == self.shown) else {
            return;
        };
        if let Some((x, y)) = place_on(position, self.area, (monitor.width, monitor.height)) {
            self.act(Input::Move { x, y });
        }
    }

    fn click(&mut self, position: Point<Pixels>, button: MouseButton, is_down: bool) {
        self.move_to(position);
        if !self.uses().mouse {
            return;
        }
        let button = match button {
            MouseButton::Left => Button::Left,
            MouseButton::Right => Button::Right,
            MouseButton::Middle => Button::Middle,
            MouseButton::Navigate(NavigationDirection::Back) => Button::Back,
            MouseButton::Navigate(NavigationDirection::Forward) => Button::Forward,
        };
        self.act(Input::Button { button, is_down });
    }

    fn scroll(&mut self, event: &ScrollEvent) {
        self.move_to(event.position);
        if !self.uses().mouse {
            return;
        }
        let steps = match event.delta {
            ScrollDelta::Lines(lines) => point(lines.x / LINES_PER_STEP, lines.y / LINES_PER_STEP),
            ScrollDelta::Pixels(pixels) => point(
                f32::from(pixels.x) / PIXELS_PER_STEP,
                f32::from(pixels.y) / PIXELS_PER_STEP,
            ),
        };
        // The app counts to the left.
        self.scrolled.x -= steps.x * STEP;
        self.scrolled.y += steps.y * STEP;
        let (x, y) = (self.scrolled.x.trunc(), self.scrolled.y.trunc());
        if (x, y) != (0., 0.) {
            self.scrolled = point(self.scrolled.x - x, self.scrolled.y - y);
            self.act(Input::Scroll {
                x: x as i16,
                y: y as i16,
            });
        }
    }

    fn choose(&mut self, monitor: String, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(visit) = &self.visit {
            visit.choose(monitor);
        }
        self.focus.focus(window, cx);
    }

    fn ask_attention(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(visit) = &self.visit {
            visit.ask_attention();
        }
        self.focus.focus(window, cx);
    }

    fn toggle_fullscreen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.is_bar_wanted = false;
        #[cfg(target_os = "linux")]
        crate::hyprland::keep_hdr();
        window.toggle_fullscreen();
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn bar(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let quality = self.history.last().filter(|_| self.is_live()).map(|info| {
            let way = if info.is_relayed { ", through the relay" } else { "" };
            div()
                .flex_none()
                .text_size(px(12.))
                .text_color(theme::haze())
                .child(format!("{}{way}", info::short(info::milliseconds(info))))
        });
        // The choices need the room of everything else.
        let is_live = self.is_live() && self.open.is_none();
        let name = div()
            .pl(px(18.))
            .min_w_0()
            .truncate()
            .font_weight(gpui_kit::FontWeight::BOLD)
            .child(self.name.clone());
        let monitors = self
            .monitors
            .iter()
            .enumerate()
            .filter(|_| is_live && self.monitors.len() > 1);
        let monitors: Vec<_> = monitors
            .map(|(index, monitor)| {
                let id = monitor.id.clone();
                bar_button(("monitor", index), (index + 1).to_string())
                    .aria_label(format!("Screen {}", index + 1))
                    .when(monitor.id == self.shown, |button| {
                        button.bg(theme::sunrise()).text_color(theme::chalk())
                    })
                    .on_click(cx.listener(move |this, _, window, cx| this.choose(id.clone(), window, cx)))
                    .test_support()
            })
            .collect();
        let size = match window.is_fullscreen() {
            true => "Leave full screen",
            false => "Full screen",
        };
        let controls = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.))
            .px(px(10.))
            .children(self.modes(cx))
            .children(self.sound(cx))
            .children(monitors)
            .when(is_live && self.takes_attention, |controls| {
                controls.child(
                    bar_button("attention", "Ctrl+Alt+Del")
                        .on_click(cx.listener(|this, _, window, cx| this.ask_attention(window, cx)))
                        .test_support(),
                )
            })
            .when(is_live, |controls| {
                controls.child(
                    bar_button("info", "Info")
                        .when(self.shows_info, |button| button.bg(theme::sunrise()))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.toggle_info(cx);
                            this.focus.focus(window, cx);
                        }))
                        .test_support(),
                )
            })
            .when(is_live, |controls| {
                controls.child(
                    bar_button("full screen", size)
                        .on_click(cx.listener(|this, _, window, cx| this.toggle_fullscreen(window, cx)))
                        .test_support(),
                )
            })
            .child(
                bar_button("disconnect", if self.is_live() { "Disconnect" } else { "Close" })
                    .on_click(cx.listener(|this, _, window, cx| this.close(window, cx)))
                    .test_support(),
            );
        let hint = self.hint().filter(|_| self.is_live()).map(|hint| {
            div()
                .min_w_0()
                .truncate()
                .text_size(px(12.))
                .text_color(theme::haze())
                .child(hint)
        });
        let handle = div().gap(px(12.)).child(name).children(quality).children(hint);
        match self.has_system_frame || window.is_fullscreen() {
            true => div()
                .flex()
                .flex_none()
                .h(px(window_frame::HEIGHT))
                .child(handle.flex().flex_1().min_w_0().items_center())
                .child(controls),
            false => title_bar(handle, controls, window, cx),
        }
    }

    /// The most important thing to know right now.
    fn hint(&self) -> Option<SharedString> {
        let uses = self.uses();
        let waits = Control {
            mouse: uses.mouse && !self.left_over.mouse,
            keyboard: uses.keyboard && !self.left_over.keyboard,
        };
        let free = self.keys.borrow().keys(Shortcut::Free).label();
        let text = match waits {
            _ if self.is_keyboard_here => "Click the picture to go on over there",
            Control { keyboard: true, .. } => "Paused while someone uses the mouse there",
            Control { mouse: true, .. } => "Your mouse is paused while someone uses the one there",
            _ if self.has_lock() => return Some(format!("{free} gives your mouse back").into()),
            _ if self.allowed == Control::NOTHING => "The owner lets you watch",
            _ if !self.allowed.keyboard => "The owner lets you use the mouse",
            _ if !self.allowed.mouse => "The owner lets you use the keyboard",
            _ if cfg!(target_os = "linux") && uses.keyboard => {
                return Some(format!("{free} gives your keyboard back").into());
            }
            _ => return None,
        };
        Some(text.into())
    }

    /// Asks for sound, or for silence.
    fn listen(&self) {
        let Some(visit) = self.visit.as_ref().filter(|_| self.offers_sound) else {
            return;
        };
        let player = (!self.is_muted).then(|| zestrel_sound::Player::new(self.volume.clone()));
        let player = player
            .transpose()
            .inspect_err(|error| tracing::warn!("no sound can be played: {error:#}"));
        let ears = player
            .ok()
            .flatten()
            .map(|mut player| -> zestrel_session::Ears { Box::new(move |packet: &[u8]| player.hear(packet)) });
        visit.listen(ears);
    }

    /// Whoever turns it up wants to hear it, too.
    fn set_volume(&mut self, loudness: u8, is_muted: bool, cx: &mut Context<Self>) {
        self.loudness = loudness.min(100);
        self.volume.set(f32::from(self.loudness) / 100.);
        if std::mem::replace(&mut self.is_muted, is_muted) != is_muted {
            self.listen();
        }
        let loudness = self.loudness;
        self.remember(cx, move |settings| {
            (settings.volume, settings.is_muted) = (loudness, is_muted)
        });
        cx.notify();
    }

    fn sound(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let is_hidden = self.open.is_some_and(|open| open != Choice::Sound);
        if !self.is_live() || is_hidden || !self.offers_sound {
            return Vec::new();
        }
        let (loudness, is_muted) = (self.loudness, self.is_muted);
        if self.open.is_none() {
            let label = match is_muted {
                true => "Muted".to_owned(),
                false => format!("Sound {loudness} %"),
            };
            let button = modes::opener("sound", label, false)
                .px(px(10.))
                .py(px(2.))
                .text_size(px(12.))
                .line_height(px(16.))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.open = Some(Choice::Sound);
                    cx.notify();
                }))
                .test_support();
            return vec![button.into_any_element()];
        }
        let set = |id: &'static str, text: &'static str, label: &'static str, loudness: u8, is_muted: bool| {
            bar_button(id, text)
                .aria_label(label)
                .on_click(cx.listener(move |this, _, _, cx| this.set_volume(loudness, is_muted, cx)))
        };
        let mute = match is_muted {
            true => set("mute", "Muted", "Turn the sound on", loudness, false).bg(theme::sunrise()),
            false => set("mute", "Mute", "Mute", loudness, true),
        };
        let quieter = set("quieter", "−", "Quieter", loudness.saturating_sub(LOUDER), false);
        let louder = set("louder", "+", "Louder", loudness.saturating_add(LOUDER), false);
        let shown = div()
            .w(px(42.))
            .text_center()
            .text_size(px(12.))
            .child(format!("{loudness} %"));
        let done = bar_button("sound done", "Done").on_click(cx.listener(|this, _, window, cx| {
            this.open = None;
            this.focus.focus(window, cx);
            cx.notify();
        }));
        vec![
            mute.test_support().into_any_element(),
            quieter.test_support().into_any_element(),
            shown.into_any_element(),
            louder.test_support().into_any_element(),
            done.test_support().into_any_element(),
        ]
    }

    /// What to use of the other computer: one button, or all choices once it was clicked.
    fn modes(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let is_hidden = self.open.is_some_and(|open| open != Choice::Mode);
        if !self.is_live() || is_hidden || self.allowed == Control::NOTHING {
            return Vec::new();
        }
        let this = cx.weak_entity();
        let choose = move |mode, window: &mut Window, cx: &mut App| {
            this.update(cx, |this, cx| this.use_only(mode, window, cx)).ok();
        };
        match self.open.is_some() {
            true => modes::choices("there", self.uses(), self.allowed, choose)
                .map(IntoElement::into_any_element)
                .collect(),
            false => vec![
                modes::opener("mode", modes::name(self.uses()), false)
                    .px(px(10.))
                    .py(px(2.))
                    .text_size(px(12.))
                    .line_height(px(16.))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.open = Some(Choice::Mode);
                        cx.notify();
                    }))
                    .test_support()
                    .into_any_element(),
            ],
        }
    }

    fn info_panel(&self, window: &Window) -> gpui_kit::Stateful<Div> {
        let scale = window.scale_factor();
        let pixels = |length: Pixels| (f32::from(length) * scale).round() as u32;
        let monitor = self.monitors.iter().find(|monitor| monitor.id == self.shown);
        let sizes = Sizes {
            monitor: monitor.map(|monitor| (monitor.width, monitor.height)),
            here: (pixels(self.area.size.width), pixels(self.area.size.height)),
        };
        info::panel(&self.history, &sizes)
    }

    /// Puts the panel on the picture, and cuts it out of the window that covers it.
    fn info_place(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let this = cx.entity();
        let watch_area = canvas(
            move |area, window, cx| {
                let scale = window.scale_factor();
                this.read(cx).screen.open(Some(area), scale);
            },
            |_, (), _, _| {},
        );
        div().absolute().top(INFO_GAP).left(INFO_GAP).child(
            self.info_panel(window)
                .child(watch_area.absolute().inset_0().size_full()),
        )
    }

    /// The other computer's screen, which takes mouse and keyboard.
    fn video(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.entity();
        let watch_area = canvas(
            move |area, window, cx| {
                let scale = window.scale_factor();
                this.update(cx, |this, _| {
                    this.area = area;
                    let is_visible = this.is_live();
                    if !this.shows_info {
                        this.screen.open(None, scale);
                    }
                    if this.screen.place(is_visible.then_some(area), scale)
                        && let Some(visit) = &this.visit
                    {
                        visit.redraw();
                    }
                });
            },
            |_, (), _, _| {},
        );
        let pressed = cx.listener(|this, event: &MouseDownEvent, window, cx| {
            this.focus.focus(window, cx);
            if std::mem::take(&mut this.is_keyboard_here) {
                this.follow_focus(window);
                cx.notify();
            }
            if this.open.take().is_some() {
                cx.notify();
            }
            // The app doesn't always hear when shift or control is let go, for example while another window is active.
            this.hold(event.modifiers);
            this.click(event.position, event.button, true);
        });
        let released = |this: &mut Self, event: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>| {
            this.click(event.position, event.button, false);
        };
        let video = div()
            .id("video")
            .track_focus(&self.focus)
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .bg(rgb(0x000000))
            .cursor(if self.uses().mouse {
                self.cursor
            } else {
                CursorStyle::Arrow
            })
            .on_hover(cx.listener(|this, is_over, window, _| {
                this.is_over_video = *is_over;
                this.follow_focus(window);
            }))
            .on_any_mouse_down(pressed)
            .on_mouse_move(cx.listener(|this, event: &gpui_kit::MouseMoveEvent, _, _| this.move_to(event.position)))
            .on_scroll(cx.listener(|this, event, _, _| this.scroll(event)))
            .on_key_up(cx.listener(|this, event, _, _| this.release(event)))
            .on_modifiers_changed(cx.listener(|this, event, _, _| this.change_modifiers(event)))
            .child(watch_area.absolute().size_full())
            .children(self.picture.as_ref().map(video::draw))
            .children(self.shows_info.then(|| self.info_place(window, cx)));
        // Also when the pointer left the video while dragging.
        [
            MouseButton::Left,
            MouseButton::Right,
            MouseButton::Middle,
            MouseButton::Navigate(NavigationDirection::Back),
            MouseButton::Navigate(NavigationDirection::Forward),
        ]
        .into_iter()
        .fold(video, |video, button| {
            video
                .on_mouse_up(button, cx.listener(released))
                .on_mouse_up_out(button, cx.listener(released))
        })
        .into_any_element()
    }

    /// What there is to say while there is nothing to see.
    fn message(&self, cx: &mut Context<Self>) -> AnyElement {
        let (title, text, may_retry) = match self.state {
            State::Ended(reason) => ("Not connected", reason.to_owned(), true),
            _ => ("Connecting…", format!("Looking for the way to {}.", self.name), false),
        };
        self.screen.place(None, 1.);
        div()
            .flex()
            .flex_1()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(12.))
            .p(px(24.))
            .text_center()
            .child(heading(title, false))
            .child(lead(text, false))
            .when(may_retry, |message| {
                message.child(
                    main_button("connect again", "Connect again", false)
                        .on_click(cx.listener(|this, _, window, cx| this.start(window, cx)))
                        .test_support(),
                )
            })
            .into_any_element()
    }
}

fn bar_button(id: impl Into<gpui_kit::ElementId>, text: impl Into<SharedString>) -> gpui_kit::Stateful<Div> {
    small_button(id, text)
        .px(px(10.))
        .py(px(2.))
        .text_size(px(12.))
        .line_height(px(16.))
}

/// Turns a place in the window into one on the monitor, from 0 to 65535. Places beside the video count as its edge.
fn place_on(position: Point<Pixels>, area: Bounds<Pixels>, monitor: (u32, u32)) -> Option<(u16, u16)> {
    // Finer than pixels, so rounding doesn't matter.
    let fine = |length: Pixels| (f32::from(length) * 16.).max(0.) as u32;
    let area_size = (fine(area.size.width), fine(area.size.height));
    if area_size.0 == 0 || area_size.1 == 0 {
        return None;
    }
    let (left, top, width, height) = placed(monitor, area_size);
    let inside = position - area.origin;
    let along = |at: Pixels, start: u32, length: u32| {
        let share = (f32::from(at) * 16. - start as f32) / length as f32;
        (share.clamp(0., 1.) * 65535.).round() as u16
    };
    Some((along(inside.x, left, width), along(inside.y, top, height)))
}

/// `None` keeps the one from before.
fn pointer(cursor: Cursor) -> Option<CursorStyle> {
    Some(match cursor {
        Cursor::Hidden => return None,
        Cursor::Arrow => CursorStyle::Arrow,
        Cursor::Text => CursorStyle::IBeam,
        Cursor::Hand => CursorStyle::PointingHand,
        Cursor::Cross => CursorStyle::Crosshair,
        Cursor::Move => CursorStyle::OpenHand,
        Cursor::NotAllowed => CursorStyle::OperationNotAllowed,
        Cursor::ResizeHorizontal => CursorStyle::ResizeLeftRight,
        Cursor::ResizeVertical => CursorStyle::ResizeUpDown,
        Cursor::ResizeFalling => CursorStyle::ResizeUpLeftDownRight,
        Cursor::ResizeRising => CursorStyle::ResizeUpRightDownLeft,
    })
}

fn reason(ended: Ended) -> &'static str {
    match ended {
        Ended::Unreachable => "That computer doesn't answer. Is it still on?",
        Ended::NotExpected => "That computer didn't expect you. Try once more.",
        Ended::Busy => "Someone else is connected to that computer.",
        Ended::ByHost => "The session was ended on the other computer.",
        Ended::HostFailed => "That computer can't share its screen right now.",
        Ended::NoVideo => "This computer's graphics card can't show the video.",
        Ended::Lost => "The connection was lost.",
    }
}

impl Framed for SessionWindow {
    fn may_drag_window(&mut self) -> &mut bool {
        &mut self.may_drag_window
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.finish(window, cx);
        window.remove_window();
    }
}

impl Focusable for SessionWindow {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for SessionWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let has_bar = !window.is_fullscreen() || self.is_bar_wanted;
        let bar = has_bar.then(|| self.bar(window, cx));
        let content = match self.is_live() {
            true => self.video(window, cx),
            false => self.message(cx),
        };
        div()
            .id("session")
            .on_action(cx.listener(|this, _: &CloseSession, window, cx| this.close(window, cx)))
            .on_mouse_move(cx.listener(|this, event: &gpui_kit::MouseMoveEvent, window, cx| {
                let limit = if this.is_bar_wanted {
                    px(window_frame::HEIGHT)
                } else {
                    EDGE
                };
                let is_wanted = window.is_fullscreen() && event.position.y <= limit;
                if is_wanted != this.is_bar_wanted {
                    this.is_bar_wanted = is_wanted;
                    cx.notify();
                }
            }))
            .flex()
            .flex_col()
            .size_full()
            .bg(theme::night())
            .font_family(theme::TEXT)
            .text_size(px(14.))
            .line_height(px(20.))
            .text_color(theme::chalk())
            .children(bar)
            .child(content)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_match_the_video() {
        let area = Bounds::new(point(px(0.), px(44.)), size(px(1000.), px(1000.)));
        let at = |x: f32, y: f32| place_on(point(px(x), px(y)), area, (1920, 1080)).unwrap();
        // The video is 562.5 high, so there are bars of 218.75 above and below.
        assert_eq!(at(0., 44. + 218.75), (0, 0));
        assert_eq!(at(1000., 44. + 781.25), (65535, 65535));
        let (x, y) = at(500., 544.);
        assert!(x.abs_diff(32768) < 40 && y.abs_diff(32768) < 40, "{x} {y}");
        assert_eq!(at(-5., 0.), (0, 0));
        assert_eq!(place_on(point(px(1.), px(1.)), Bounds::default(), (1920, 1080)), None);
    }
}
