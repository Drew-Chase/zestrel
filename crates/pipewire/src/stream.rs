use std::ffi::{CString, c_char, c_int, c_void};
use std::os::fd::{IntoRawFd, OwnedFd};
use std::ptr::null_mut;
use std::sync::atomic::{AtomicPtr, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use anyhow::{Context, Result};

use crate::raw::{self, Functions, Opaque};

const AUTOCONNECT: u32 = 1;
const MAP_BUFFERS: u32 = 1 << 2;
const RT_PROCESS: u32 = 1 << 4;
const DONT_RECONNECT: u32 = 1 << 7;
/// Any other program.
const ANYONE: u32 = u32::MAX;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    /// From another program to this one.
    Input,
    Output,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    Working,
    /// Nothing comes any more. With the reason, if there is one.
    Ended(String),
}

pub struct Options<'a> {
    pub app: &'a str,
    /// Of the stream.
    pub name: &'a str,
    /// What PipeWire has to know about the stream, for example `media.type`.
    pub properties: &'a [(&'a str, &'a str)],
    pub direction: Direction,
    /// The connection from a portal, and which of its streams.
    pub remote: Option<(OwnedFd, u32)>,
    /// Works on PipeWire's own thread, which must never wait.
    pub is_hurried: bool,
    pub formats: &'a [Vec<u8>],
}

type Changed = Box<dyn FnMut(u32, &[u8], &Update) + Send>;
type Process = Box<dyn FnMut(Buffer) + Send>;

/// What the callbacks need. The library calls them on two threads, but each of them always on the same one.
struct Inside {
    library: &'static Functions,
    /// Known right after the stream was made.
    stream: AtomicPtr<c_void>,
    state: Arc<Mutex<State>>,
    changed: Changed,
    process: Process,
    wanted: Wanted,
    /// Where kept buffers go back to, as long as there is something.
    home: Arc<Mutex<Option<Home>>>,
}

struct Home {
    library: &'static Functions,
    thread: Opaque,
    stream: Opaque,
}

// Only used while PipeWire's own thread waits.
unsafe impl Send for Home {}

/// PipeWire writes into these how much it takes in each round.
#[derive(Default)]
struct Wanted {
    rate: AtomicPtr<raw::RateMatch>,
    position: AtomicPtr<raw::Position>,
}

/// Runs until it is dropped.
pub struct Stream {
    library: &'static Functions,
    thread: Opaque,
    context: Opaque,
    core: Opaque,
    stream: Opaque,
    state: Arc<Mutex<State>>,
    _hook: Box<raw::Hook>,
    _events: Box<raw::Events>,
    inside: *mut Inside,
}

// Used only to look at the state, and to end it.
unsafe impl Send for Stream {}

impl Stream {
    /// `changed` hears of parameters, first of all the format, and may answer with others. `process` gets every buffer.
    pub fn open(
        options: Options<'_>,
        changed: impl FnMut(u32, &[u8], &Update) + Send + 'static,
        process: impl FnMut(Buffer) + Send + 'static,
    ) -> Result<Self> {
        let library = raw::library().context("there is no PipeWire")?;
        let state = Arc::new(Mutex::new(State::Working));
        let inside = Box::into_raw(Box::new(Inside {
            library,
            stream: AtomicPtr::new(null_mut()),
            state: state.clone(),
            changed: Box::new(changed),
            process: Box::new(process),
            wanted: Wanted::default(),
            home: Arc::default(),
        }));
        // From here on, dropping it cleans up whatever there is.
        let mut this = Self {
            library,
            thread: null_mut(),
            context: null_mut(),
            core: null_mut(),
            stream: null_mut(),
            state,
            _hook: Box::new(raw::Hook::EMPTY),
            _events: Box::new(raw::Events {
                version: 0,
                destroy: None,
                state_changed: Some(on_state),
                control_info: None,
                io_changed: Some(on_io),
                param_changed: Some(on_param),
                add_buffer: None,
                remove_buffer: None,
                process: Some(on_process),
                drained: None,
            }),
            inside,
        };
        this.connect(options)?;
        Ok(this)
    }

    fn connect(&mut self, options: Options<'_>) -> Result<()> {
        let library = self.library;
        let name = CString::new(options.name)?;
        // Volume mixers show the first one.
        let names = [("application.name", options.app), ("node.name", options.name)];
        let properties = names.iter().chain(options.properties);
        let properties: String = properties.map(|(key, value)| format!("{key}=\"{value}\" ")).collect();
        let properties = CString::new(properties)?;
        let some = |what: Opaque, problem: &'static str| (!what.is_null()).then_some(what).context(problem);
        unsafe {
            self.thread = some(
                (library.pw_thread_loop_new)(name.as_ptr(), null_mut()),
                "no thread for PipeWire",
            )?;
            let main = (library.pw_thread_loop_get_loop)(self.thread);
            self.context = some((library.pw_context_new)(main, null_mut(), 0), "PipeWire can't be used")?;
            let mut target = ANYONE;
            let core = match options.remote {
                Some((file, node)) => {
                    target = node;
                    // It closes the file, also when this fails.
                    (library.pw_context_connect_fd)(self.context, file.into_raw_fd(), null_mut(), 0)
                }
                None => (library.pw_context_connect)(self.context, null_mut(), 0),
            };
            self.core = some(core, "PipeWire doesn't run")?;
            let properties = (library.pw_properties_new_string)(properties.as_ptr());
            self.stream = some(
                (library.pw_stream_new)(self.core, name.as_ptr(), properties),
                "PipeWire gives no stream",
            )?;
            (*self.inside).stream.store(self.stream, Ordering::Relaxed);
            *lock(&(*self.inside).home) = Some(Home {
                library,
                thread: self.thread,
                stream: self.stream,
            });
            let data = self.inside.cast();
            (library.pw_stream_add_listener)(self.stream, &mut *self._hook, &*self._events, data);
            let direction = match options.direction {
                Direction::Input => 0,
                Direction::Output => 1,
            };
            let mut flags = AUTOCONNECT | MAP_BUFFERS;
            if options.is_hurried {
                flags |= RT_PROCESS;
            }
            if target != ANYONE {
                // Nothing else than what the user allowed.
                flags |= DONT_RECONNECT;
            }
            let mut formats: Vec<*const u8> = options.formats.iter().map(|format| format.as_ptr()).collect();
            let count = formats.len() as u32;
            let result =
                (library.pw_stream_connect)(self.stream, direction, target, flags, formats.as_mut_ptr(), count);
            anyhow::ensure!(result >= 0, "PipeWire refuses the stream ({result})");
            let result = (library.pw_thread_loop_start)(self.thread);
            anyhow::ensure!(result >= 0, "PipeWire's thread doesn't start ({result})");
        }
        Ok(())
    }

    pub fn state(&self) -> State {
        lock(&self.state).clone()
    }
}

fn lock<T>(what: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    what.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Drop for Stream {
    fn drop(&mut self) {
        let library = self.library;
        unsafe {
            // Buffers that somebody still has can't go back any more.
            *lock(&(*self.inside).home) = None;
            if !self.thread.is_null() {
                // Afterwards nothing is called any more.
                (library.pw_thread_loop_stop)(self.thread);
            }
            if !self.stream.is_null() {
                (library.pw_stream_disconnect)(self.stream);
                (library.pw_stream_destroy)(self.stream);
            }
            if !self.core.is_null() {
                (library.pw_core_disconnect)(self.core);
            }
            if !self.context.is_null() {
                (library.pw_context_destroy)(self.context);
            }
            if !self.thread.is_null() {
                (library.pw_thread_loop_destroy)(self.thread);
            }
            drop(Box::from_raw(self.inside));
        }
    }
}

/// Answers PipeWire with other parameters.
pub struct Update<'a>(&'a Inside);

impl Update<'_> {
    pub fn set(&self, parameters: &[Vec<u8>]) {
        let mut all: Vec<*const u8> = parameters.iter().map(|one| one.as_ptr()).collect();
        let stream = self.0.stream.load(Ordering::Relaxed);
        let result = unsafe { (self.0.library.pw_stream_update_params)(stream, all.as_mut_ptr(), all.len() as u32) };
        if result < 0 {
            tracing::debug!("PipeWire doesn't take the parameters ({result})");
        }
    }
}

/// Goes back to PipeWire after it was used.
pub struct Buffer<'a> {
    inside: &'a Inside,
    raw: *mut raw::Buffer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DataKind {
    Memory,
    /// On the graphics card.
    DmaBuf,
    Other,
}

/// One plane of a picture, or all of the sound.
pub struct Data<'a> {
    raw: &'a mut raw::Data,
}

impl Buffer<'_> {
    fn inner(&self) -> Option<&raw::SpaBuffer> {
        unsafe { (*self.raw).inner.as_ref() }
    }

    pub fn data(&mut self) -> impl Iterator<Item = Data<'_>> {
        let (datas, count) = self
            .inner()
            .map_or((null_mut(), 0), |inner| (inner.datas, inner.data_count as usize));
        let datas = match datas.is_null() {
            true => &mut [],
            false => unsafe { std::slice::from_raw_parts_mut(datas, count) },
        };
        datas.iter_mut().map(|raw| Data { raw })
    }

    /// Something that comes along with the picture.
    pub fn meta(&self, kind: u32) -> Option<&[u8]> {
        let inner = self.inner()?;
        if inner.metas.is_null() {
            return None;
        }
        let metas = unsafe { std::slice::from_raw_parts(inner.metas, inner.meta_count as usize) };
        let meta = metas.iter().find(|meta| meta.kind == kind && !meta.data.is_null())?;
        Some(unsafe { std::slice::from_raw_parts(meta.data, meta.size as usize) })
    }

    /// How many samples of sound PipeWire takes in this round, at this rate.
    pub fn wanted(&self, rate: u32) -> Option<usize> {
        let wanted = &self.inside.wanted;
        // They stay valid until PipeWire says something else.
        let matched = unsafe { wanted.rate.load(Ordering::Relaxed).as_ref() }.map(|matched| matched.size as usize);
        let round = unsafe { wanted.position.load(Ordering::Relaxed).as_ref() }.map(|round| {
            // The speakers may run at another rate.
            let [above, below] = round.rate.map(u64::from);
            let samples = round.duration.saturating_mul(u64::from(rate) * above) / below.max(1);
            samples as usize
        });
        matched.filter(|size| *size > 0).or(round).filter(|size| *size > 0)
    }

    /// Takes a newer one if there is one, and gives this one back.
    pub fn skip_to_newest(&mut self) {
        loop {
            let newer = self.inside.dequeue();
            if newer.is_null() {
                return;
            }
            self.inside.queue(std::mem::replace(&mut self.raw, newer));
        }
    }
}

impl Buffer<'_> {
    /// Keeps the picture as it is until the result is dropped. PipeWire only has a few of them.
    pub fn keep(self) -> Kept {
        let kept = Kept {
            raw: self.raw,
            home: self.inside.home.clone(),
        };
        std::mem::forget(self);
        kept
    }

    /// Gives an older one back. Here, because dropping it would wait for the thread that this runs on.
    pub fn give_back(&self, mut older: Kept) {
        self.inside.queue(std::mem::replace(&mut older.raw, null_mut()));
    }
}

/// A buffer that somebody still looks at.
pub struct Kept {
    raw: *mut raw::Buffer,
    home: Arc<Mutex<Option<Home>>>,
}

// Only a pointer that goes back to PipeWire.
unsafe impl Send for Kept {}

impl Drop for Kept {
    fn drop(&mut self) {
        if self.raw.is_null() {
            return;
        }
        if let Some(home) = &*lock(&self.home) {
            unsafe {
                (home.library.pw_thread_loop_lock)(home.thread);
                (home.library.pw_stream_queue_buffer)(home.stream, self.raw);
                (home.library.pw_thread_loop_unlock)(home.thread);
            }
        }
    }
}

impl Drop for Buffer<'_> {
    fn drop(&mut self) {
        self.inside.queue(self.raw);
    }
}

impl Inside {
    fn dequeue(&self) -> *mut raw::Buffer {
        unsafe { (self.library.pw_stream_dequeue_buffer)(self.stream.load(Ordering::Relaxed)) }
    }

    fn queue(&self, buffer: *mut raw::Buffer) {
        unsafe { (self.library.pw_stream_queue_buffer)(self.stream.load(Ordering::Relaxed), buffer) };
    }
}

impl Data<'_> {
    pub fn kind(&self) -> DataKind {
        match self.raw.kind {
            1 | 2 => DataKind::Memory,
            3 => DataKind::DmaBuf,
            _ => DataKind::Other,
        }
    }

    /// The file behind it. Belongs to PipeWire.
    pub fn file(&self) -> i32 {
        self.raw.file as i32
    }

    fn chunk(&self) -> raw::Chunk {
        let empty = raw::Chunk {
            offset: 0,
            size: 0,
            stride: 0,
            flags: 0,
        };
        unsafe { self.raw.chunk.as_ref() }.copied().unwrap_or(empty)
    }

    /// Where the plane begins, and the bytes from one line to the next.
    pub fn layout(&self) -> (u32, i32) {
        let chunk = self.chunk();
        (chunk.offset, chunk.stride)
    }

    pub fn is_damaged(&self) -> bool {
        self.chunk().flags & 1 != 0
    }

    /// What the other program wrote.
    pub fn read(&self) -> &[u8] {
        if self.raw.data.is_null() {
            return &[];
        }
        let all = unsafe { std::slice::from_raw_parts(self.raw.data, self.raw.max_size as usize) };
        let chunk = self.chunk();
        let start = (chunk.offset as usize).min(all.len());
        let end = start.saturating_add(chunk.size as usize).min(all.len());
        &all[start..end]
    }

    /// `write` gets all of the room, and returns how much of it is used.
    pub fn write(&mut self, stride: usize, write: impl FnOnce(&mut [u8]) -> usize) {
        if self.raw.data.is_null() || self.raw.chunk.is_null() {
            return;
        }
        let (size, chunk) = unsafe {
            let all = std::slice::from_raw_parts_mut(self.raw.data, self.raw.max_size as usize);
            (write(all).min(all.len()), &mut *self.raw.chunk)
        };
        *chunk = raw::Chunk {
            offset: 0,
            size: size as u32,
            stride: stride as i32,
            flags: 0,
        };
    }
}

unsafe extern "C" fn on_state(data: *mut c_void, _: c_int, new: c_int, error: *const c_char) {
    let inside = unsafe { &*data.cast::<Inside>() };
    // An error, or not connected any more.
    if new <= 0 {
        *lock(&inside.state) = State::Ended(raw::text(error));
    }
}

unsafe extern "C" fn on_io(data: *mut c_void, id: u32, area: *mut c_void, _: u32) {
    let wanted = unsafe { &(*data.cast::<Inside>()).wanted };
    match id {
        raw::IO_RATE_MATCH => wanted.rate.store(area.cast(), Ordering::Relaxed),
        raw::IO_POSITION => wanted.position.store(area.cast(), Ordering::Relaxed),
        _ => {}
    }
}

unsafe extern "C" fn on_param(data: *mut c_void, id: u32, object: *const u32) {
    let inside = data.cast::<Inside>();
    if object.is_null() {
        return;
    }
    // The first number is the size, without itself and the type.
    let bytes = unsafe { std::slice::from_raw_parts(object.cast::<u8>(), *object as usize + 8) };
    // Nothing else uses this one, and only this thread calls it.
    let changed = unsafe { &mut (*inside).changed };
    changed(id, bytes, &Update(unsafe { &*inside }));
}

unsafe extern "C" fn on_process(data: *mut c_void) {
    let inside = data.cast::<Inside>();
    let process = unsafe { &mut (*inside).process };
    let inside = unsafe { &*inside };
    let raw = inside.dequeue();
    if !raw.is_null() {
        process(Buffer { inside, raw });
    }
}
