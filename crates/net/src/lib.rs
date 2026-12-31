//! Connects two computers: finds a way between them, and carries video, input and messages.

mod endpoint;
mod messages;
mod rate;
mod sound;
mod video;

pub use endpoint::{Network, read_message, write_message};
pub use iroh::SecretKey;
pub use iroh::endpoint::{Connection, ConnectionError, Incoming, RecvStream, SendStream};
pub use messages::{Cursor, Input, MouseButton, Numbers, Screen, ToHost, ToViewer};
pub use rate::{Link, link};
pub use sound::{Packet, send_sound, sort};
pub use video::{Assembler, Frame, FrameHeader, send_frame, waiting};

/// Error codes for closing a connection. The other side reads them.
pub mod close {
    /// The session ended normally.
    pub const DONE: u32 = 0;
    /// The host doesn't expect this computer.
    pub const NOT_EXPECTED: u32 = 1;
    /// Someone else is in a session with the host.
    pub const BUSY: u32 = 2;
    /// The host ended the session.
    pub const ENDED_BY_HOST: u32 = 3;
    /// Something broke on the host.
    pub const FAILED: u32 = 4;
}
