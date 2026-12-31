//! Asks Hyprland where the pointer is. Wayland itself doesn't tell.

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result};
use serde::Deserialize;

const LIMIT: Duration = Duration::from_millis(300);

pub struct Hyprland {
    socket: PathBuf,
    monitor: Monitor,
}

#[derive(Debug, Clone, Deserialize)]
struct Monitor {
    name: String,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    scale: f64,
    /// Odd ones stand upright.
    transform: u32,
}

#[derive(Deserialize)]
struct Place {
    x: f64,
    y: f64,
}

impl Hyprland {
    /// `None` on other desktops.
    pub fn find(monitor: &str) -> Option<Self> {
        let instance = std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE")?;
        let folder = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?);
        let socket = folder.join("hypr").join(instance).join(".socket.sock");
        let monitors: Vec<Monitor> = ask(&socket, "j/monitors")
            .inspect_err(|error| tracing::debug!("Hyprland doesn't answer: {error:#}"))
            .ok()?;
        let monitor = monitors.into_iter().find(|other| other.name == monitor)?;
        Some(Self { socket, monitor })
    }

    /// On the desktop, which may be scaled.
    pub fn pointer(&self) -> Result<(f64, f64)> {
        let place: Place = ask(&self.socket, "j/cursorpos")?;
        Ok((place.x, place.y))
    }

    /// Where a place on the monitor is on the desktop.
    pub fn across(&self, x: u16, y: u16) -> (f64, f64) {
        self.monitor.across(x, y)
    }
}

impl Monitor {
    fn across(&self, x: u16, y: u16) -> (f64, f64) {
        let (width, height) = match self.transform % 2 {
            0 => (self.width, self.height),
            _ => (self.height, self.width),
        };
        let along = |start: f64, length: f64, at: u16| start + length / self.scale * f64::from(at) / 65_536.;
        (along(self.x, width, x), along(self.y, height, y))
    }
}

fn ask<T: for<'a> Deserialize<'a>>(socket: &Path, request: &str) -> Result<T> {
    let mut stream = UnixStream::connect(socket)?;
    stream.set_read_timeout(Some(LIMIT))?;
    stream.set_write_timeout(Some(LIMIT))?;
    stream.write_all(request.as_bytes())?;
    let mut answer = String::new();
    stream.read_to_string(&mut answer)?;
    serde_json::from_str(&answer).context("the answer makes no sense")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_are_found_on_the_desktop() {
        let text = r#"{"id":0,"name":"DP-1","width":3840,"height":2160,"x":1920,"y":0,"scale":1.5,"transform":0}"#;
        let mut monitor: Monitor = serde_json::from_str(text).unwrap();
        assert_eq!(monitor.across(0, 0), (1920., 0.));
        assert_eq!(monitor.across(32_768, 32_768), (1920. + 1280., 720.));
        monitor.transform = 1;
        assert_eq!(monitor.across(32_768, 32_768), (1920. + 720., 1280.));
    }
}
