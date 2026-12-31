//! Only what Vulkan can't do: reading the screen, here from a Wayland desktop.

mod card;
mod copy;
mod outputs;
mod stream;

use std::os::fd::OwnedFd;
use std::time::Duration;

use anyhow::Result;

use crate::Changes;
use crate::vulkan::{Gpu, Image};
pub use copy::CAPTURE_PROTOCOL;
use copy::Copy;
pub use outputs::{Display, displays};
use stream::Stream;

pub struct Change {
    /// The areas that are new.
    pub picture: Changes,
}

/// Where the pointer is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pointer {
    /// In the picture.
    pub x: i32,
    pub y: i32,
    /// Programs hide it, for example games.
    pub is_hidden: bool,
}

/// Watches one monitor. The pointer isn't in the pictures.
pub struct Capture(Source);

enum Source {
    Copy(Box<Copy>),
    Stream(Box<Stream>),
}

impl Capture {
    /// Asks the desktop itself, if it has [`CAPTURE_PROTOCOL`].
    pub fn new(display: &Display) -> Result<Self> {
        Ok(Self(Source::Copy(Box::new(Copy::new(display)?))))
    }

    /// Reads a stream that the user allowed: the connection to PipeWire, and the number of the stream there.
    pub fn from_stream(display: &Display, remote: OwnedFd, node: u32) -> Result<Self> {
        Ok(Self(Source::Stream(Box::new(Stream::new(display, remote, node)?))))
    }

    /// The card that draws the desktop, for encoding.
    pub fn gpu(&self) -> &Gpu {
        match &self.0 {
            Source::Copy(copy) => copy.gpu(),
            Source::Stream(stream) => stream.gpu(),
        }
    }

    /// The newest picture.
    pub fn picture(&self) -> &Image {
        match &self.0 {
            Source::Copy(copy) => copy.picture(),
            Source::Stream(stream) => stream.picture(),
        }
    }

    /// Whether monitors came or went since this was made.
    pub fn has_other_monitors(&self) -> bool {
        match &self.0 {
            Source::Copy(copy) => copy.has_other_monitors(),
            // Streams end when their monitor goes.
            Source::Stream(_) => false,
        }
    }

    /// `None` if the desktop doesn't tell, or if it is on another monitor.
    pub fn pointer(&self) -> Option<Pointer> {
        match &self.0 {
            Source::Copy(_) => None,
            Source::Stream(stream) => stream.pointer(),
        }
    }

    /// Waits for something to change. An error means the capture has to be made anew, for example because the
    /// resolution changed.
    pub fn wait(&mut self, limit: Duration) -> Result<Change> {
        match &mut self.0 {
            Source::Copy(copy) => copy.wait(limit),
            Source::Stream(stream) => stream.wait(limit),
        }
    }
}
