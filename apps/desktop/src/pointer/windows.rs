//! Windows: the mouse reports what it does, while the pointer is hidden and locked in.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use gpui_kit::Window;
use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::UI::WindowsAndMessaging::{ClipCursor, GetCursorPos, ShowCursor};
use zestrel_net::Input;
use zestrel_session::RawMouse;

use super::Distance;

/// Holds on to the pointer until it is dropped. Belongs on the thread of the window.
pub struct Lock {
    distance: Arc<Mutex<Distance>>,
    send: Arc<dyn Fn(Input) + Send + Sync>,
    _mouse: RawMouse,
}

impl Lock {
    /// `None` when Windows doesn't allow it.
    pub fn new(_: &Window, send: impl Fn(Input) + Send + Sync + 'static) -> Option<Self> {
        let distance = Arc::<Mutex<Distance>>::default();
        let send: Arc<dyn Fn(Input) + Send + Sync> = Arc::new(send);
        let (adding, sending) = (distance.clone(), send.clone());
        let listener = move |motion: zestrel_session::Motion| {
            if motion.is_injected {
                return;
            }
            let mut distance = adding.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some((x, y)) = distance.add(motion.x.into(), motion.y.into(), Instant::now()) {
                sending(Input::MoveBy { x, y });
            }
        };
        let mouse = RawMouse::listen(listener)
            .inspect_err(|error| tracing::warn!("the pointer can't be locked: {error:#}"))
            .ok()?;
        let mut place = POINT::default();
        unsafe {
            GetCursorPos(&mut place).ok()?;
            let only = RECT {
                left: place.x,
                top: place.y,
                right: place.x + 1,
                bottom: place.y + 1,
            };
            ClipCursor(Some(&only))
                .inspect_err(|error| tracing::warn!("the pointer can't be locked: {error}"))
                .ok()?;
            ShowCursor(false);
        }
        Some(Self {
            distance,
            send,
            _mouse: mouse,
        })
    }

    /// Sends what is left, before a click.
    pub fn flush(&self) {
        let mut distance = self.distance.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((x, y)) = distance.take(Instant::now()) {
            (self.send)(Input::MoveBy { x, y });
        }
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        unsafe {
            let _ = ClipCursor(None);
            ShowCursor(true);
        }
    }
}
