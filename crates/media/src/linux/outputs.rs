//! The monitors of a Wayland desktop.

use anyhow::{Context, Result};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::wl_output::{self, Mode, Transform, WlOutput};
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, WEnum, delegate_noop};
use wayland_protocols::xdg::xdg_output::zv1::client::zxdg_output_manager_v1::ZxdgOutputManagerV1;
use wayland_protocols::xdg::xdg_output::zv1::client::zxdg_output_v1::{self, ZxdgOutputV1};

/// The first version in which monitors have names.
pub(super) const NAMED: u32 = 4;

/// A monitor that shows a part of the desktop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Display {
    /// The desktop's name for it, such as `DP-1`. Stays the same while the monitor is connected.
    pub name: String,
    /// On the desktop, which may be scaled.
    pub left: i32,
    pub top: i32,
    /// In real pixels.
    pub width: u32,
    pub height: u32,
    is_main: bool,
}

impl Display {
    /// Wayland has no main monitor, so it's the one at the start of the desktop.
    pub fn is_main(&self) -> bool {
        self.is_main
    }
}

#[derive(Default)]
struct Found {
    monitors: Vec<Monitor>,
}

#[derive(Default)]
struct Monitor {
    name: String,
    place: (i32, i32),
    size: (i32, i32),
    is_turned: bool,
}

/// All monitors, the main one first.
pub fn displays() -> Result<Vec<Display>> {
    let connection = Connection::connect_to_env().context("no Wayland desktop is running")?;
    let (globals, mut queue) = registry_queue_init::<Found>(&connection)?;
    let handle = queue.handle();
    let manager: Option<ZxdgOutputManagerV1> = globals.bind(&handle, 1..=3, ()).ok();
    let mut found = Found::default();
    let list = globals.contents().clone_list();
    let outputs = list
        .iter()
        .filter(|global| global.interface == WlOutput::interface().name && global.version >= NAMED);
    for (index, global) in outputs.enumerate() {
        let output: WlOutput = globals.registry().bind(global.name, NAMED, &handle, index);
        if let Some(manager) = &manager {
            manager.get_xdg_output(&output, &handle, index);
        }
        found.monitors.push(Monitor::default());
    }
    queue.roundtrip(&mut found)?;
    Ok(sorted(found.monitors))
}

fn sorted(monitors: Vec<Monitor>) -> Vec<Display> {
    let mut displays: Vec<_> = monitors
        .into_iter()
        // Monitors that are switched off have no size.
        .filter(|monitor| !monitor.name.is_empty() && monitor.size.0 > 0 && monitor.size.1 > 0)
        .map(|monitor| {
            let (width, height) = match monitor.is_turned {
                true => (monitor.size.1, monitor.size.0),
                false => monitor.size,
            };
            Display {
                name: monitor.name,
                left: monitor.place.0,
                top: monitor.place.1,
                width: width as u32,
                height: height as u32,
                is_main: false,
            }
        })
        .collect();
    displays.sort_by_key(|display| ((display.left, display.top) != (0, 0), display.left, display.top));
    if let Some(first) = displays.first_mut() {
        first.is_main = true;
    }
    displays
}

impl Dispatch<WlRegistry, GlobalListContents> for Found {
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

impl Dispatch<WlOutput, usize> for Found {
    fn event(
        found: &mut Self,
        _: &WlOutput,
        event: wl_output::Event,
        index: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(monitor) = found.monitors.get_mut(*index) else {
            return;
        };
        match event {
            wl_output::Event::Geometry { transform, .. } => {
                let sideways = [
                    Transform::_90,
                    Transform::_270,
                    Transform::Flipped90,
                    Transform::Flipped270,
                ];
                monitor.is_turned = sideways.map(WEnum::Value).contains(&transform);
            }
            wl_output::Event::Mode {
                flags: WEnum::Value(flags),
                width,
                height,
                ..
            } if flags.contains(Mode::Current) => monitor.size = (width, height),
            wl_output::Event::Name { name } => monitor.name = name,
            _ => {}
        }
    }
}

impl Dispatch<ZxdgOutputV1, usize> for Found {
    fn event(
        found: &mut Self,
        _: &ZxdgOutputV1,
        event: zxdg_output_v1::Event,
        index: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let (Some(monitor), zxdg_output_v1::Event::LogicalPosition { x, y }) =
            (found.monitors.get_mut(*index), event)
        {
            monitor.place = (x, y);
        }
    }
}

delegate_noop!(Found: ZxdgOutputManagerV1);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_monitor_at_the_start_is_the_main_one() {
        let monitor = |name: &str, place, size, is_turned| Monitor {
            name: name.to_owned(),
            place,
            size,
            is_turned,
        };
        let displays = sorted(vec![
            monitor("left", (-1280, 0), (1920, 1080), false),
            monitor("off", (9, 9), (0, 0), false),
            monitor("middle", (0, 0), (2560, 1440), true),
        ]);
        let names: Vec<_> = displays
            .iter()
            .map(|display| (display.name.as_str(), display.is_main()))
            .collect();
        assert_eq!(names, [("middle", true), ("left", false)]);
        assert_eq!((displays[0].width, displays[0].height), (1440, 2560));
    }
}
