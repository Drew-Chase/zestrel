//! Streams of sound and pictures through PipeWire. Its library is opened while the app runs, so the app also starts on
//! computers without it.
#![cfg(target_os = "linux")]

pub mod pod;
mod raw;
mod stream;

pub use stream::{Buffer, Data, DataKind, Direction, Kept, Options, State, Stream, Update};
