//! Finds newer versions of the app on GitHub and installs them.
//!
//! Every release has a list of its files with their checksums, and that list is signed. Nothing is installed unless
//! the signature matches the key in `key.pub`, no matter where it came from.

mod installation;
mod release;
#[cfg(windows)]
pub mod service;

pub use installation::{Installation, Next, forget_old_program, portable_folder};
pub use release::{Download, LIST, Release, SIGNATURE, Source};
pub use semver::Version;

/// The file beside the app that the Windows service lives in.
pub const SERVICE_PROGRAM: &str = "zestrel_service.exe";

/// The version that is running.
pub fn current_version() -> Version {
    Version::parse(env!("CARGO_PKG_VERSION")).expect("Cargo checks versions")
}
