//! This computer as a host: its monitors, its mouse and its keyboard.

use std::ops::RangeInclusive;
use std::sync::{Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use zestrel_media::{Changes, Display, Encoder, Gpu, Image, VideoFormat};
use zestrel_net::{Cursor, FrameHeader, Input, Numbers, Screen, ToViewer, link, send_frame, waiting};
use zestrel_protocol::Control;

use crate::Ears;
use crate::held::Held;
use crate::host::{Desk, Stage, Wish};

#[cfg(target_os = "linux")]
mod emulated;
#[cfg(target_os = "linux")]
mod hyprland;
#[cfg(target_os = "linux")]
mod portal;
#[cfg_attr(windows, path = "windows.rs")]
#[cfg_attr(target_os = "linux", path = "linux.rs")]
mod system;

#[cfg(windows)]
pub use system::INJECTED;
use system::{Awake, Hands, Screens};

#[cfg(target_os = "linux")]
pub use portal::{NeedsPermission, Permission, ask_permission, forget_permission};

const FPS: u32 = 60;
const INTERVAL: Duration = Duration::from_nanos(1_000_000_000 / FPS as u64);
/// Pictures don't arrive that regularly. A little early is better than a whole picture late.
const EARLY: Duration = Duration::from_millis(2);
/// How long a wish may go unnoticed.
const LOOK_AFTER: Duration = Duration::from_millis(8);
const KEYFRAME_PAUSE: Duration = Duration::from_millis(100);
/// Pictures without a change follow the last one, each making it sharper. A slow network needs more of them.
const SHARPENING: RangeInclusive<u32> = 6..=60;
/// What a sharp picture needs altogether, per pixel.
const SHARP_BITS: f64 = 0.25;
/// Everything waits for a keyframe, so more of it may get lost than of others.
const KEYFRAME_EXTRA: f64 = 0.3;
/// Admin prompts and the login screen can't be captured. They go away again.
const RETRY_AFTER: Duration = Duration::from_millis(250);
/// Video that waits to be sent. More is late when it arrives.
const LONGEST_QUEUE: f64 = 0.04;
/// No mouse moves that far at once.
const FAR: i32 = 32_767;
/// Programs hide the pointer for a moment for many reasons. After this long they hold on to it.
const HOLDS_ON_AFTER: Duration = Duration::from_millis(150);

/// The computer that this program runs on.
pub struct ThisComputer {
    screens: Screens,
    hands: Hands,
    held: Mutex<Held>,
    attention: Option<Attention>,
}

/// Does what Ctrl+Alt+Del does. Windows doesn't let ordinary programs press that.
type Attention = Box<dyn Fn() + Send + Sync>;

impl ThisComputer {
    /// Fails if its screen can't be shown, or its mouse and keyboard can't be used.
    #[cfg(windows)]
    pub fn new() -> Result<Self> {
        Self::with(|| Ok(Screens))
    }

    /// Fails with [`NeedsPermission`] if the user has to allow it first.
    #[cfg(target_os = "linux")]
    pub fn new(permission: Permission) -> Result<Self> {
        Self::with(|| Screens::new(permission))
    }

    fn with(screens: impl FnOnce() -> Result<Screens>) -> Result<Self> {
        // Nobody should be asked for something that isn't possible.
        Gpu::new()?;
        Ok(Self {
            screens: screens()?,
            hands: Hands::default(),
            held: Mutex::default(),
            attention: None,
        })
    }

    /// For the system itself, which can press Ctrl+Alt+Del.
    #[cfg(windows)]
    pub fn with_attention(mut self, attention: impl Fn() + Send + Sync + 'static) -> Self {
        self.attention = Some(Box::new(attention));
        self
    }
}

impl ThisComputer {
    fn let_go(&self, held: &mut Held, what: Control) {
        if what.keyboard {
            for key in held.release_keys() {
                self.hands.press_key(key, false, false);
            }
        }
        if what.mouse {
            for button in held.release_buttons() {
                self.hands.press_button(button, false);
            }
        }
    }
}

impl Desk for ThisComputer {
    fn show(&self, stage: Stage) -> Result<()> {
        let _awake = Awake::new();
        let mut show = Showing {
            stage,
            chosen: None,
            next_frame: 1,
            cursor: None,
            held_since: None,
            is_locked: false,
            encode_ms: 0.,
            was_shown: false,
        };
        let _hands = Letting(self);
        if self.attention.is_some() {
            show.stage.tell(ToViewer::TakesAttention);
        }
        while !show.stage.is_over() {
            let started = Instant::now();
            match show.one_screen(self) {
                Ok(()) => {}
                Err(error) if self.screens.is_over() => return Err(error),
                Err(error) if show.stage.is_over() => tracing::debug!("stopped: {error:#}"),
                Err(error) if show.was_shown || system::is_blocked() => {
                    tracing::debug!("the screen can't be captured right now: {error:#}");
                    show.take_wishes(self);
                    thread::sleep(RETRY_AFTER.saturating_sub(started.elapsed()));
                }
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    fn act(&self, input: Input) {
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        held.hear(Instant::now());
        match input {
            Input::Move { x, y } => self.hands.point(x, y),
            Input::MoveBy { x, y } => self.hands.move_by(x.clamp(-FAR, FAR), y.clamp(-FAR, FAR)),
            Input::Button { button, is_down } => {
                held.buttons.retain(|held| *held != button);
                if is_down {
                    held.buttons.push(button);
                }
                self.hands.press_button(button, is_down);
            }
            Input::Scroll { x, y } => self.hands.scroll(x, y),
            Input::Key { key, is_down } => {
                if let Some(is_repeated) = held.key(key, is_down) {
                    self.hands.press_key(key, is_down, is_repeated);
                }
            }
            Input::StillHeld => {
                for key in held.still(Instant::now()) {
                    self.hands.press_key(key, true, false);
                }
            }
            Input::ReleaseAll => self.let_go(&mut held, Control::ALL),
            Input::Unknown => {}
        }
    }

    fn take_away(&self, what: Control) {
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        self.let_go(&mut held, what);
    }

    fn last_used(&self) -> Option<Instant> {
        self.hands.last_used()
    }

    fn has_sound(&self) -> bool {
        zestrel_sound::CAN_RECORD
    }

    fn listen(&self, send: Ears) -> Result<Box<dyn Send>> {
        Ok(Box::new(zestrel_sound::Recorder::start(send)?))
    }

    fn takes_relative_mouse(&self) -> bool {
        true
    }

    fn miss_viewer(&self) {
        // On Windows only the viewer repeats keys. Games don't type, and there keys are held on purpose.
        if system::REPEATS_KEYS && !self.hands.is_pointer_held() {
            let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
            for key in held.miss_viewer() {
                self.hands.press_key(key, false, false);
            }
        }
    }
}

/// Lets go of everything when nobody watches any more.
struct Letting<'a>(&'a ThisComputer);

impl Drop for Letting<'_> {
    fn drop(&mut self) {
        self.0.act(Input::ReleaseAll);
        // The next viewer may be an older one.
        self.0
            .held
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .forget_viewer();
        self.0.hands.stop();
        self.0.screens.stop();
    }
}

struct Showing {
    stage: Stage,
    /// The monitor that the viewer asked for.
    chosen: Option<String>,
    next_frame: u32,
    cursor: Option<Cursor>,
    /// Since when a program holds on to the pointer, and whether the viewer knows.
    held_since: Option<Instant>,
    is_locked: bool,
    encode_ms: f32,
    was_shown: bool,
}

impl Showing {
    /// Returns whether a keyframe is wanted. Other wishes are remembered.
    fn take_wishes(&mut self, computer: &ThisComputer) -> bool {
        let mut keyframe = false;
        for wish in self.stage.wishes() {
            match wish {
                Wish::Screen(screen) => self.chosen = Some(screen),
                Wish::Keyframe => keyframe = true,
                Wish::Attention => {
                    if let Some(attention) = &computer.attention {
                        attention();
                    }
                }
            }
        }
        keyframe
    }

    /// Shows a monitor until another one is wanted, or something about the monitors changes.
    fn one_screen(&mut self, computer: &ThisComputer) -> Result<()> {
        let monitors = computer.screens.displays()?;
        let chosen = monitors
            .iter()
            .find(|display| Some(&display.name) == self.chosen.as_ref());
        let display = chosen.or(monitors.first()).context("no monitor is connected")?.clone();
        self.chosen = Some(display.name.clone());
        let mut capture = computer.screens.capture(&display)?;
        let format = VideoFormat::fitting(display.width, display.height, FPS);
        let mut encoder = Encoder::new(capture.gpu(), format, 10_000_000)?;
        computer.act(Input::ReleaseAll);
        computer.hands.start(&computer.screens, &display)?;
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
        while !self.stage.is_over() {
            let now = Instant::now();
            let due = last_sent.map_or(now, |at| at + INTERVAL - EARLY);
            let is_waiting = !changes.is_empty() || wants_keyframe || to_sharpen > 0;
            let patience = match is_waiting {
                true => due.saturating_duration_since(now),
                false => LOOK_AFTER,
            };
            // Windows only counts whole milliseconds when waiting for the screen.
            if patience < Duration::from_millis(1) {
                thread::sleep(patience);
            }
            changes.add_all(&capture.wait(patience)?.picture);
            has_picture |= !changes.is_empty();
            computer.hands.look(&capture);
            self.tell_cursor(&computer.hands);
            wants_keyframe |= self.take_wishes(computer);
            if self.chosen.as_ref() != Some(&display.name) {
                return Ok(());
            }
            if capture.has_other_monitors() {
                return Ok(());
            }
            let is_keyframe = wants_keyframe && last_keyframe.is_none_or(|at| at.elapsed() > KEYFRAME_PAUSE);
            let is_due = Instant::now() >= due;
            if !has_picture || !is_due || (changes.is_empty() && !is_keyframe && to_sharpen == 0) {
                continue;
            }
            let was_empty = changes.is_empty();
            if !self.send(&mut encoder, capture.picture(), &changes, is_keyframe)? {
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
                false => sharpening(&encoder),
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
        let extra = if keyframe { extra.max(KEYFRAME_EXTRA) } else { extra };
        encoder.set_bits_per_second((f64::from(link.bits_per_second) * 0.9 / (1. + extra)) as u32);
        let start = Instant::now();
        let data = encoder.encode(picture, changes, keyframe)?;
        self.encode_ms += (start.elapsed().as_secs_f32() * 1000. - self.encode_ms) * 0.1;
        self.stage.report(Numbers {
            card: encoder.card().to_owned(),
            encode_ms: self.encode_ms,
            bits_per_second: link.bits_per_second,
        });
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

    fn tell_cursor(&mut self, hands: &Hands) {
        let cursor = hands.cursor();
        if self.cursor != Some(cursor) {
            self.cursor = Some(cursor);
            self.stage.tell(ToViewer::Cursor { cursor });
        }
        match hands.is_pointer_held() {
            true => drop(self.held_since.get_or_insert_with(Instant::now)),
            false => self.held_since = None,
        }
        let is_locked = self.held_since.is_some_and(|since| since.elapsed() >= HOLDS_ON_AFTER);
        if std::mem::replace(&mut self.is_locked, is_locked) != is_locked {
            self.stage.tell(ToViewer::Lock { is_locked });
        }
    }
}

/// How many pictures it takes until everything is sharp.
fn sharpening(encoder: &Encoder) -> u32 {
    let format = encoder.format();
    let needed = f64::from(format.width) * f64::from(format.height) * SHARP_BITS;
    let each = f64::from(encoder.bits_per_second()) / f64::from(format.fps);
    ((needed / each).ceil() as u32).clamp(*SHARPENING.start(), *SHARPENING.end())
}

fn describe(display: &Display) -> Screen {
    Screen {
        id: display.name.clone(),
        width: display.width,
        height: display.height,
        is_main: display.is_main(),
    }
}
