//! Lets the desktop draw a monitor into pictures on the graphics card, with the protocol `ext-image-copy-capture`.

use std::os::fd::AsFd;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::wl_buffer::WlBuffer;
use wayland_client::protocol::wl_output::{self, Transform, WlOutput};
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum, delegate_noop};
use wayland_protocols::ext::image_capture_source::v1::client::ext_image_capture_source_v1::ExtImageCaptureSourceV1;
use wayland_protocols::ext::image_capture_source::v1::client::ext_output_image_capture_source_manager_v1::ExtOutputImageCaptureSourceManagerV1;
use wayland_protocols::ext::image_copy_capture::v1::client::ext_image_copy_capture_frame_v1::{
    self, ExtImageCopyCaptureFrameV1,
};
use wayland_protocols::ext::image_copy_capture::v1::client::ext_image_copy_capture_manager_v1::{
    ExtImageCopyCaptureManagerV1, Options,
};
use wayland_protocols::ext::image_copy_capture::v1::client::ext_image_copy_capture_session_v1::{
    self, ExtImageCopyCaptureSessionV1,
};
use wayland_protocols::wp::linux_dmabuf::zv1::client::zwp_linux_buffer_params_v1::{Flags, ZwpLinuxBufferParamsV1};
use wayland_protocols::wp::linux_dmabuf::zv1::client::zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1;

use super::outputs::{Display, NAMED};
use crate::Changes;
use crate::vulkan::{Card, Differences, Gpu, Image, SharedImage, format_of};

/// What a desktop has to offer for this.
pub const CAPTURE_PROTOCOL: &str = "ext_image_copy_capture_manager_v1";

/// How long the desktop may take to say what it can do.
const PATIENCE: Duration = Duration::from_secs(2);

pub struct Change {
    /// The areas that are new.
    pub picture: Changes,
}

/// What the desktop said so far.
#[derive(Default)]
struct State {
    /// Each monitor's name, by its place in the list.
    names: Vec<(usize, String)>,
    size: (u32, u32),
    card: Option<(i64, i64)>,
    formats: Vec<(u32, Vec<u64>)>,
    /// How often it finished describing the pictures it wants.
    descriptions: u32,
    is_stopped: bool,
    transform: Option<Transform>,
    frame: Answer,
    has_other_monitors: bool,
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum Answer {
    #[default]
    Waiting,
    Ready,
    Failed,
}

/// Two pictures take turns, so the desktop never draws into the one being encoded.
struct Buffer {
    shared: SharedImage,
    handle: WlBuffer,
}

/// Watches one monitor. The pointer isn't in the pictures.
pub struct Capture {
    connection: Connection,
    queue: EventQueue<State>,
    state: State,
    session: ExtImageCopyCaptureSessionV1,
    frame: Option<ExtImageCopyCaptureFrameV1>,
    gpu: Gpu,
    buffers: [Buffer; 2],
    differences: Differences,
    /// Which of the buffers holds the newest picture. The desktop draws into the other one.
    newest: usize,
    has_picture: bool,
}

impl Capture {
    pub fn new(display: &Display) -> Result<Self> {
        let connection = Connection::connect_to_env().context("no Wayland desktop is running")?;
        let (globals, mut queue) = registry_queue_init::<State>(&connection)?;
        let handle = queue.handle();
        let missing = "this desktop doesn't offer its screen the way Zestrel needs it";
        let sources: ExtOutputImageCaptureSourceManagerV1 = globals.bind(&handle, 1..=1, ()).context(missing)?;
        let captures: ExtImageCopyCaptureManagerV1 = globals.bind(&handle, 1..=1, ()).context(missing)?;
        // Version 3 can still be told directly how a picture lies in memory, without asking first.
        let dmabuf: ZwpLinuxDmabufV1 = globals.bind(&handle, 3..=3, ()).context(missing)?;

        let mut state = State::default();
        let list = globals.contents().clone_list();
        let outputs: Vec<WlOutput> = list
            .iter()
            .filter(|global| global.interface == WlOutput::interface().name && global.version >= NAMED)
            .enumerate()
            .map(|(index, global)| globals.registry().bind(global.name, NAMED, &handle, index))
            .collect();
        queue.roundtrip(&mut state)?;
        let index = state.names.iter().find(|(_, name)| *name == display.name);
        let output = index
            .and_then(|(index, _)| outputs.get(*index))
            .context("that monitor is gone")?;

        let source = sources.create_source(output, &handle, ());
        let session = captures.create_session(&source, Options::empty(), &handle, ());
        let start = Instant::now();
        while state.descriptions == 0 && !state.is_stopped {
            ensure!(start.elapsed() < PATIENCE, "the desktop doesn't answer");
            pump(&connection, &mut queue, &mut state, Duration::from_millis(100))?;
        }
        ensure!(!state.is_stopped, "the desktop doesn't let this monitor be seen");

        let (major, minor) = state.card.context("the desktop doesn't use a graphics card")?;
        let gpu = Gpu::find(Card::File(major, minor))
            .context("the graphics card that draws the desktop can't be used for this")?;
        let (letters, format, modifiers) = state
            .formats
            .iter()
            .filter_map(|(letters, modifiers)| Some((*letters, format_of(*letters)?, modifiers.clone())))
            .next()
            .context("the desktop has no kind of picture that is understood here")?;
        let buffer = || -> Result<Buffer> {
            let shared = SharedImage::new(&gpu, format, state.size, &modifiers)?;
            let parameters = dmabuf.create_params(&handle, ());
            let (high, low) = ((shared.modifier >> 32) as u32, shared.modifier as u32);
            parameters.add(shared.file.as_fd(), 0, shared.offset, shared.stride, high, low);
            let (width, height) = (state.size.0 as i32, state.size.1 as i32);
            let buffer = parameters.create_immed(width, height, letters, Flags::empty(), &handle, ());
            parameters.destroy();
            Ok(Buffer { shared, handle: buffer })
        };
        let buffers = [buffer()?, buffer()?];
        let mut capture = Self {
            differences: Differences::new(&gpu, state.size)?,
            connection,
            queue,
            session,
            frame: None,
            gpu,
            buffers,
            newest: 0,
            has_picture: false,
            state,
        };
        capture.request();
        Ok(capture)
    }

    /// The card that draws the desktop, for encoding.
    pub fn gpu(&self) -> &Gpu {
        &self.gpu
    }

    /// The newest picture.
    pub fn picture(&self) -> &Image {
        &self.buffers[self.newest].shared.image
    }

    /// Whether monitors came or went since this was made.
    pub fn has_other_monitors(&self) -> bool {
        self.state.has_other_monitors
    }

    /// Asks for a picture as soon as something changes.
    fn request(&mut self) {
        // There may only be one at a time.
        if let Some(frame) = self.frame.take() {
            frame.destroy();
        }
        let frame = self.session.create_frame(&self.queue.handle(), ());
        frame.attach_buffer(&self.buffers[1 - self.newest].handle);
        // This buffer missed the last picture, so all of it may be outdated.
        frame.damage_buffer(0, 0, self.state.size.0 as i32, self.state.size.1 as i32);
        frame.capture();
        self.state.frame = Answer::Waiting;
        self.frame = Some(frame);
    }

    /// Waits for something to change. An error means the capture has to be made anew, for example because the
    /// resolution changed.
    pub fn wait(&mut self, limit: Duration) -> Result<Change> {
        let end = Instant::now() + limit;
        while self.state.frame == Answer::Waiting {
            let left = end.saturating_duration_since(Instant::now());
            pump(&self.connection, &mut self.queue, &mut self.state, left)?;
            ensure!(!self.state.is_stopped, "the monitor can't be seen any more");
            ensure!(self.state.descriptions == 1, "the monitor changed");
            if self.state.frame == Answer::Waiting && Instant::now() >= end {
                return Ok(Change {
                    picture: Changes::default(),
                });
            }
        }
        if self.state.frame == Answer::Failed {
            bail!("the desktop didn't deliver a picture");
        }
        let (old, new) = (self.newest, 1 - self.newest);
        let mut picture = self
            .differences
            .between(&self.buffers[old].shared.image, &self.buffers[new].shared.image)?;
        if !self.has_picture {
            picture = Changes::everything(self.state.size.0, self.state.size.1);
        }
        self.has_picture = true;
        self.newest = new;
        if let Some(transform) = self.state.transform {
            self.buffers[new].shared.image.turn(turns(transform));
        }
        self.request();
        Ok(Change { picture })
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        // The desktop may still draw into the pictures until it knows.
        if let Some(frame) = self.frame.take() {
            frame.destroy();
        }
        self.session.destroy();
        self.buffers.iter().for_each(|buffer| buffer.handle.destroy());
        let _ = self.queue.roundtrip(&mut self.state);
    }
}

/// How many quarters a picture has to be turned clockwise to stand upright.
fn turns(transform: Transform) -> u32 {
    match transform {
        Transform::_90 | Transform::Flipped90 => 1,
        Transform::_180 | Transform::Flipped180 => 2,
        Transform::_270 | Transform::Flipped270 => 3,
        _ => 0,
    }
}

/// Handles what the desktop says, and waits for it if there is nothing yet.
fn pump(connection: &Connection, queue: &mut EventQueue<State>, state: &mut State, limit: Duration) -> Result<()> {
    if queue.dispatch_pending(state)? > 0 {
        return Ok(());
    }
    connection.flush()?;
    if let Some(reading) = queue.prepare_read() {
        let file = reading.connection_fd();
        let mut files = [PollFd::new(&file, PollFlags::IN)];
        let limit = Timespec {
            tv_sec: limit.as_secs() as i64,
            tv_nsec: limit.subsec_nanos().into(),
        };
        match poll(&mut files, Some(&limit)) {
            Ok(0) | Err(rustix::io::Errno::INTR) => {}
            Ok(_) => {
                reading.read()?;
            }
            Err(error) => return Err(error).context("the connection to the desktop broke"),
        }
    }
    queue.dispatch_pending(state)?;
    Ok(())
}

impl Dispatch<WlRegistry, GlobalListContents> for State {
    fn event(
        state: &mut Self,
        _: &WlRegistry,
        event: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_registry::Event::Global { interface, .. } if interface == WlOutput::interface().name => {
                state.has_other_monitors = true;
            }
            // Something else going away is rare, and looking once too often does no harm.
            wl_registry::Event::GlobalRemove { .. } => state.has_other_monitors = true,
            _ => {}
        }
    }
}

impl Dispatch<WlOutput, usize> for State {
    fn event(
        state: &mut Self,
        _: &WlOutput,
        event: wl_output::Event,
        index: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_output::Event::Name { name } = event {
            state.names.push((*index, name));
        }
    }
}

impl Dispatch<ExtImageCopyCaptureSessionV1, ()> for State {
    fn event(
        state: &mut Self,
        _: &ExtImageCopyCaptureSessionV1,
        event: ext_image_copy_capture_session_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use ext_image_copy_capture_session_v1::Event;
        match event {
            Event::BufferSize { width, height } => state.size = (width, height),
            Event::DmabufDevice { device } => {
                state.card = device.try_into().ok().map(|number| {
                    let number = u64::from_ne_bytes(number);
                    (rustix::fs::major(number).into(), rustix::fs::minor(number).into())
                });
            }
            Event::DmabufFormat { format, modifiers } => {
                let modifiers = modifiers
                    .as_chunks()
                    .0
                    .iter()
                    .map(|modifier| u64::from_ne_bytes(*modifier))
                    .collect();
                state.formats.push((format, modifiers));
            }
            Event::Done => state.descriptions += 1,
            Event::Stopped => state.is_stopped = true,
            _ => {}
        }
    }
}

impl Dispatch<ExtImageCopyCaptureFrameV1, ()> for State {
    fn event(
        state: &mut Self,
        _: &ExtImageCopyCaptureFrameV1,
        event: ext_image_copy_capture_frame_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use ext_image_copy_capture_frame_v1::Event;
        match event {
            Event::Transform {
                transform: WEnum::Value(transform),
            } => state.transform = Some(transform),
            Event::Ready => state.frame = Answer::Ready,
            Event::Failed { .. } => state.frame = Answer::Failed,
            _ => {}
        }
    }
}

delegate_noop!(State: ExtOutputImageCaptureSourceManagerV1);
delegate_noop!(State: ExtImageCaptureSourceV1);
delegate_noop!(State: ExtImageCopyCaptureManagerV1);
delegate_noop!(State: ignore ZwpLinuxDmabufV1);
delegate_noop!(State: ignore ZwpLinuxBufferParamsV1);
delegate_noop!(State: ignore WlBuffer);
