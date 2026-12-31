//! The part of PipeWire's library that is used here. Its interface has not changed since version 0.3.

use std::ffi::{CStr, c_char, c_int, c_void};
use std::sync::OnceLock;

use libloading::Library;

/// Things that only the library knows.
pub type Opaque = *mut c_void;

#[repr(C)]
pub struct Hook {
    _parts: [usize; 6],
}

impl Hook {
    pub const EMPTY: Self = Self { _parts: [0; 6] };
}

#[repr(C)]
pub struct Events {
    pub version: u32,
    pub destroy: Option<unsafe extern "C" fn(*mut c_void)>,
    pub state_changed: Option<unsafe extern "C" fn(*mut c_void, c_int, c_int, *const c_char)>,
    pub control_info: Option<unsafe extern "C" fn(*mut c_void, u32, *const c_void)>,
    pub io_changed: Option<unsafe extern "C" fn(*mut c_void, u32, *mut c_void, u32)>,
    pub param_changed: Option<unsafe extern "C" fn(*mut c_void, u32, *const u32)>,
    pub add_buffer: Option<unsafe extern "C" fn(*mut c_void, *mut Buffer)>,
    pub remove_buffer: Option<unsafe extern "C" fn(*mut c_void, *mut Buffer)>,
    pub process: Option<unsafe extern "C" fn(*mut c_void)>,
    pub drained: Option<unsafe extern "C" fn(*mut c_void)>,
}

#[repr(C)]
pub struct Buffer {
    pub inner: *mut SpaBuffer,
    pub user_data: *mut c_void,
    pub size: u64,
}

#[repr(C)]
pub struct SpaBuffer {
    pub meta_count: u32,
    pub data_count: u32,
    pub metas: *mut Meta,
    pub datas: *mut Data,
}

#[repr(C)]
pub struct Meta {
    pub kind: u32,
    pub size: u32,
    pub data: *mut u8,
}

#[repr(C)]
pub struct Data {
    pub kind: u32,
    pub flags: u32,
    pub file: i64,
    pub map_offset: u32,
    pub max_size: u32,
    pub data: *mut u8,
    pub chunk: *mut Chunk,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Chunk {
    pub offset: u32,
    pub size: u32,
    pub stride: i32,
    pub flags: i32,
}

pub const IO_POSITION: u32 = 7;
pub const IO_RATE_MATCH: u32 = 8;

#[repr(C)]
pub struct RateMatch {
    pub delay: u32,
    pub size: u32,
}

/// Only its beginning, which is the clock.
#[repr(C)]
pub struct Position {
    pub flags: u32,
    pub id: u32,
    pub name: [u8; 64],
    pub nanoseconds: u64,
    pub rate: [u32; 2],
    pub position: u64,
    pub duration: u64,
}

const _: () = {
    assert!(size_of::<Hook>() == 48);
    assert!(std::mem::offset_of!(Events, param_changed) == 40);
    assert!(std::mem::offset_of!(Events, process) == 64);
    assert!(size_of::<Data>() == 40);
    assert!(std::mem::offset_of!(Data, chunk) == 32);
    assert!(std::mem::offset_of!(Position, rate) == 80);
    assert!(std::mem::offset_of!(Position, duration) == 96);
};

macro_rules! functions {
    ($($name:ident($($argument:ty),*) $(-> $result:ty)?;)+) => {
        pub struct Functions {
            $(pub $name: unsafe extern "C" fn($($argument),*) $(-> $result)?,)+
        }

        impl Functions {
            fn load() -> Result<Self, libloading::Error> {
                // Never closed, because it leaves threads and settings behind.
                let library: &'static Library = Box::leak(Box::new(unsafe { Library::new("libpipewire-0.3.so.0")? }));
                Ok(Self {
                    $($name: unsafe { *library.get(concat!(stringify!($name), "\0").as_bytes())? },)+
                })
            }
        }
    };
}

functions! {
    pw_init(*mut c_int, *mut c_void);
    pw_thread_loop_new(*const c_char, *const c_void) -> Opaque;
    pw_thread_loop_destroy(Opaque);
    pw_thread_loop_start(Opaque) -> c_int;
    pw_thread_loop_stop(Opaque);
    pw_thread_loop_lock(Opaque);
    pw_thread_loop_unlock(Opaque);
    pw_thread_loop_get_loop(Opaque) -> Opaque;
    pw_context_new(Opaque, Opaque, usize) -> Opaque;
    pw_context_destroy(Opaque);
    pw_context_connect(Opaque, Opaque, usize) -> Opaque;
    pw_context_connect_fd(Opaque, c_int, Opaque, usize) -> Opaque;
    pw_core_disconnect(Opaque) -> c_int;
    pw_properties_new_string(*const c_char) -> Opaque;
    pw_stream_new(Opaque, *const c_char, Opaque) -> Opaque;
    pw_stream_destroy(Opaque);
    pw_stream_add_listener(Opaque, *mut Hook, *const Events, *mut c_void);
    pw_stream_connect(Opaque, c_int, u32, u32, *mut *const u8, u32) -> c_int;
    pw_stream_disconnect(Opaque) -> c_int;
    pw_stream_dequeue_buffer(Opaque) -> *mut Buffer;
    pw_stream_queue_buffer(Opaque, *mut Buffer) -> c_int;
    pw_stream_update_params(Opaque, *mut *const u8, u32) -> c_int;
}

/// `None` on computers without PipeWire.
pub fn library() -> Option<&'static Functions> {
    static LIBRARY: OnceLock<Option<Functions>> = OnceLock::new();
    LIBRARY
        .get_or_init(|| {
            let functions = Functions::load()
                .inspect_err(|error| tracing::info!("there is no PipeWire: {error}"))
                .ok()?;
            unsafe { (functions.pw_init)(std::ptr::null_mut(), std::ptr::null_mut()) };
            Some(functions)
        })
        .as_ref()
}

pub fn text(text: *const c_char) -> String {
    match text.is_null() {
        true => String::new(),
        false => unsafe { CStr::from_ptr(text) }.to_string_lossy().into_owned(),
    }
}
