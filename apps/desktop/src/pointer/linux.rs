//! Wayland: a window may ask the desktop to hold the pointer in place, and to tell how the mouse moves.

use std::ffi::c_void;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Instant;

use anyhow::{Context, Result};
use gpui_kit::Window;
use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
use wayland_client::backend::{Backend, ObjectId};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::wl_pointer::{self, WlPointer};
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::protocol::wl_seat::{self, Capability, WlSeat};
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum, delegate_noop};
use wayland_protocols::wp::cursor_shape::v1::client::wp_cursor_shape_device_v1::{Shape, WpCursorShapeDeviceV1};
use wayland_protocols::wp::cursor_shape::v1::client::wp_cursor_shape_manager_v1::WpCursorShapeManagerV1;
use wayland_protocols::wp::pointer_constraints::zv1::client::zwp_locked_pointer_v1::ZwpLockedPointerV1;
use wayland_protocols::wp::pointer_constraints::zv1::client::zwp_pointer_constraints_v1::{
    Lifetime, ZwpPointerConstraintsV1,
};
use wayland_protocols::wp::relative_pointer::zv1::client::zwp_relative_pointer_manager_v1::ZwpRelativePointerManagerV1;
use wayland_protocols::wp::relative_pointer::zv1::client::zwp_relative_pointer_v1::{self, ZwpRelativePointerV1};
use zestrel_net::Input;

use super::Distance;

type Send = Arc<dyn Fn(Input) + std::marker::Send + Sync>;

/// The app has one connection to the desktop, and this listens for as long as the app runs.
static MOUSE: OnceLock<Option<Mouse>> = OnceLock::new();

struct Mouse {
    connection: Connection,
    handle: QueueHandle<Events>,
    constraints: ZwpPointerConstraintsV1,
    shared: Arc<Mutex<Shared>>,
}

#[derive(Default)]
struct Shared {
    pointer: Option<WlPointer>,
    /// Says how the pointer looks, for when it comes back.
    shape: Option<WpCursorShapeDeviceV1>,
    /// Which event brought the pointer into one of the app's windows. Needed to change how it looks.
    entered: Option<u32>,
    target: Option<(Send, Distance)>,
}

/// Holds on to the pointer until it is dropped.
pub struct Lock {
    locked: ZwpLockedPointerV1,
    mouse: &'static Mouse,
}

impl Lock {
    /// `None` when the desktop can't do that.
    pub fn new(window: &Window, send: impl Fn(Input) + std::marker::Send + Sync + 'static) -> Option<Self> {
        let RawWindowHandle::Wayland(surface) = HasWindowHandle::window_handle(window).ok()?.as_raw() else {
            return None;
        };
        let mouse = MOUSE
            .get_or_init(|| {
                Mouse::new(window)
                    .inspect_err(|error| tracing::warn!("the pointer can't be locked: {error:#}"))
                    .ok()
            })
            .as_ref()?;
        mouse
            .lock(surface.surface.as_ptr(), Arc::new(send))
            .inspect_err(|error| tracing::warn!("the pointer can't be locked: {error:#}"))
            .ok()
    }

    /// Sends what is left, before a click.
    pub fn flush(&self) {
        if let Some((send, distance)) = &mut lock(&self.mouse.shared).target
            && let Some((x, y)) = distance.take(Instant::now())
        {
            send(Input::MoveBy { x, y });
        }
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        let mut shared = lock(&self.mouse.shared);
        shared.target = None;
        self.locked.destroy();
        if let (Some(shape), Some(serial)) = (&shared.shape, shared.entered) {
            shape.set_shape(serial, Shape::Default);
        }
        let _ = self.mouse.connection.flush();
    }
}

impl Mouse {
    fn new(window: &Window) -> Result<Self> {
        let display = HasDisplayHandle::display_handle(window).context("the window has no desktop")?;
        let RawDisplayHandle::Wayland(display) = display.as_raw() else {
            anyhow::bail!("this is no Wayland desktop");
        };
        // Surfaces belong to a connection, so it has to be the app's. The app keeps it until it ends.
        let backend = unsafe { Backend::from_foreign_display(display.display.as_ptr().cast()) };
        let connection = Connection::from_backend(backend);
        let (globals, mut queue) = registry_queue_init::<Events>(&connection)?;
        let handle = queue.handle();
        let constraints = globals.bind(&handle, 1..=1, ()).context("it doesn't offer that")?;
        let distances = globals
            .bind(&handle, 1..=1, ())
            .context("it doesn't tell how the mouse moves")?;
        let _seat: WlSeat = globals.bind(&handle, 1..=7, ())?;
        let shared = Arc::<Mutex<Shared>>::default();
        let mut events = Events {
            shared: shared.clone(),
            distances,
            shapes: globals.bind(&handle, 1..=1, ()).ok(),
            relative: None,
        };
        // Once for the seat to say that it has a mouse, and once for where the pointer is.
        queue.roundtrip(&mut events)?;
        queue.roundtrip(&mut events)?;
        std::thread::Builder::new().name("mouse".to_owned()).spawn(move || {
            if let Err(error) = follow(events, queue) {
                tracing::warn!("the mouse can't be heard any more: {error:#}");
            }
        })?;
        Ok(Self {
            connection,
            handle,
            constraints,
            shared,
        })
    }

    fn lock(&'static self, surface: *mut c_void, send: Send) -> Result<Lock> {
        let mut shared = lock(&self.shared);
        let pointer = shared.pointer.clone().context("there is no mouse")?;
        // The window exists, as it was just asked for its surface.
        let surface = unsafe { ObjectId::from_ptr(WlSurface::interface(), surface.cast()) }?;
        let surface = WlSurface::from_id(&self.connection, surface)?;
        let locked = self
            .constraints
            .lock_pointer(&surface, &pointer, None, Lifetime::Persistent, &self.handle, ());
        shared.target = Some((send, Distance::default()));
        if let Some(serial) = shared.entered {
            pointer.set_cursor(serial, None, 0, 0);
        }
        self.connection.flush()?;
        Ok(Lock { locked, mouse: self })
    }
}

fn lock(shared: &Mutex<Shared>) -> MutexGuard<'_, Shared> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

fn follow(mut events: Events, mut queue: EventQueue<Events>) -> Result<()> {
    loop {
        queue.blocking_dispatch(&mut events)?;
    }
}

struct Events {
    shared: Arc<Mutex<Shared>>,
    distances: ZwpRelativePointerManagerV1,
    shapes: Option<WpCursorShapeManagerV1>,
    relative: Option<ZwpRelativePointerV1>,
}

impl Dispatch<WlSeat, ()> for Events {
    fn event(
        events: &mut Self,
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
        let mut shared = lock(&events.shared);
        match (has.contains(Capability::Pointer), shared.pointer.is_some()) {
            (true, false) => {
                let pointer = seat.get_pointer(handle, ());
                events.relative = Some(events.distances.get_relative_pointer(&pointer, handle, ()));
                shared.shape = events
                    .shapes
                    .as_ref()
                    .map(|shapes| shapes.get_pointer(&pointer, handle, ()));
                shared.pointer = Some(pointer);
            }
            (false, true) => {
                if let Some(relative) = events.relative.take() {
                    relative.destroy();
                }
                if let Some(shape) = shared.shape.take() {
                    shape.destroy();
                }
                if let Some(pointer) = shared.pointer.take().filter(|pointer| pointer.version() >= 3) {
                    pointer.release();
                }
                shared.entered = None;
            }
            _ => {}
        }
    }
}

impl Dispatch<WlPointer, ()> for Events {
    fn event(
        events: &mut Self,
        pointer: &WlPointer,
        event: wl_pointer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_pointer::Event::Enter { serial, .. } => {
                let mut shared = lock(&events.shared);
                shared.entered = Some(serial);
                if shared.target.is_some() {
                    pointer.set_cursor(serial, None, 0, 0);
                }
            }
            wl_pointer::Event::Leave { .. } => lock(&events.shared).entered = None,
            _ => {}
        }
    }
}

impl Dispatch<ZwpRelativePointerV1, ()> for Events {
    fn event(
        events: &mut Self,
        _: &ZwpRelativePointerV1,
        event: zwp_relative_pointer_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let zwp_relative_pointer_v1::Event::RelativeMotion {
            dx_unaccel, dy_unaccel, ..
        } = event
        else {
            return;
        };
        // The other computer makes the pointer faster itself, so this is what the mouse measured.
        if let Some((send, distance)) = &mut lock(&events.shared).target
            && let Some((x, y)) = distance.add(dx_unaccel, dy_unaccel, Instant::now())
        {
            send(Input::MoveBy { x, y });
        }
    }
}

impl Dispatch<WlRegistry, GlobalListContents> for Events {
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

delegate_noop!(Events: ZwpPointerConstraintsV1);
delegate_noop!(Events: ZwpRelativePointerManagerV1);
delegate_noop!(Events: WpCursorShapeManagerV1);
delegate_noop!(Events: WpCursorShapeDeviceV1);
delegate_noop!(Events: ignore ZwpLockedPointerV1);
