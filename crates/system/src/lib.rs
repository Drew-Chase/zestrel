//! What the app, the system host and the service have to agree on. Only Windows has a system host: it runs with every
//! right, so it can show the login screen and admin prompts to other computers of the same account.

#[cfg(windows)]
mod attention;
#[cfg(windows)]
mod registry;
#[cfg(windows)]
mod security;
#[cfg(windows)]
mod switch;
#[cfg(windows)]
mod talk;

#[cfg(windows)]
pub use attention::Attention;
#[cfg(windows)]
pub use registry::{Kept, forget, keep, linked_device, read};
#[cfg(windows)]
pub use switch::{Answer, turn_on};
#[cfg(windows)]
pub use talk::{FromApp, FromHost, HostTalk, answer_app, find_host, serve_app};

/// The program, beside the app and the service.
pub const PROGRAM: &str = "zestrel_host.exe";
/// Sets the host up with the ticket that follows. Needs an admin.
pub const ALLOW: &str = "--allow";
/// Forgets the host, for example because Zestrel gets removed. Needs an admin.
pub const FORGET: &str = "--forget";
