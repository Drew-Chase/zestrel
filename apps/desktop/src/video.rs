//! Where the picture of another computer appears.
//!
//! On Windows the graphics card draws into a window of its own inside of ours, which is fastest. Linux has nothing
//! like that everywhere, so each picture goes through memory. Macs decode into something that the app can draw.

use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Result;
use gpui_kit::{Bounds, Pixels, Window};
use tokio::sync::{Mutex, watch};
use zestrel_net::Frame;
use zestrel_session::Show;

#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "macos")]
use mac as system;
#[cfg(not(target_os = "macos"))]
mod vulkan;
#[cfg(not(target_os = "macos"))]
use vulkan as system;

#[cfg(windows)]
mod child_window;

pub use system::{Picture, draw};

/// Longer than any picture takes.
const LONGEST_END: Duration = Duration::from_secs(1);

/// Shows one video at a time.
pub struct Screen {
    /// The newest picture, if the app has to draw it itself.
    picture: watch::Sender<Option<Picture>>,
    /// Held by whatever draws. The next one waits, and the window must not go away before.
    in_use: Arc<Mutex<()>>,
    #[cfg(windows)]
    window: Option<child_window::ChildWindow>,
}

impl Screen {
    pub fn new(window: &Window) -> Self {
        #[cfg(not(windows))]
        let _ = window;
        Self {
            picture: watch::Sender::default(),
            in_use: Arc::default(),
            // Development builds can pretend that this isn't possible.
            #[cfg(windows)]
            window: match cfg!(debug_assertions) && std::env::var_os("ZESTREL_THROUGH_MEMORY").is_some() {
                true => None,
                false => child_window::ChildWindow::new(window),
            },
        }
    }

    pub fn pictures(&self) -> watch::Receiver<Option<Picture>> {
        self.picture.subscribe()
    }

    /// Makes what draws the video, on the thread that will use it.
    pub fn player(&self) -> impl FnOnce() -> Result<Player> + Send + use<> {
        let (picture, in_use) = (self.picture.clone(), self.in_use.clone());
        #[cfg(windows)]
        let window = self.window.as_ref().map(child_window::ChildWindow::handle);
        move || {
            let in_use = in_use.blocking_lock_owned();
            picture.send_replace(None);
            let player = system::Player::new(
                picture,
                #[cfg(windows)]
                window,
            )?;
            Ok(Player {
                player,
                _in_use: in_use,
            })
        }
    }

    /// Moves the picture to its place in the window. Returns whether that is news. Without an area it is hidden.
    #[cfg(windows)]
    pub fn place(&self, area: Option<Bounds<Pixels>>, scale: f32) -> bool {
        // The app draws the picture itself if there is one.
        let area = area.filter(|_| self.picture.borrow().is_none());
        self.window.as_ref().is_some_and(|window| window.place(area, scale))
    }

    #[cfg(not(windows))]
    pub fn place(&self, _: Option<Bounds<Pixels>>, _: f32) -> bool {
        false
    }

    /// Lets what the app draws in this area show through the picture.
    pub fn open(&self, hole: Option<Bounds<Pixels>>, scale: f32) {
        #[cfg(windows)]
        if let Some(window) = &self.window {
            window.open(hole, scale);
        }
        #[cfg(not(windows))]
        let _ = (hole, scale);
    }

    /// Waits until nothing draws any more, so the window can go away. The video has to be stopped before.
    pub fn finish(&self) {
        let start = Instant::now();
        while self.in_use.try_lock().is_err() {
            if start.elapsed() > LONGEST_END {
                tracing::warn!("the video didn't end in time");
                return;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}

pub struct Player {
    // Goes first, and only then another one may start.
    player: system::Player,
    _in_use: tokio::sync::OwnedMutexGuard<()>,
}

impl Show for Player {
    fn show(&mut self, frame: &Frame, is_late: bool) -> Result<()> {
        self.player.show(frame, is_late)
    }

    fn again(&mut self) {
        self.player.again();
    }

    fn card(&self) -> String {
        self.player.card()
    }
}
