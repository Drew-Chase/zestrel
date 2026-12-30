//! Linux: D-Bus tells copies of each other, panels show the icon, and desktops start what is in their autostart
//! folder.

use std::path::{Path, PathBuf};
use std::{fs, io};

use directories::BaseDirs;
use ksni::blocking::{Handle, TrayMethods};
use ksni::menu::StandardItem;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use zbus::blocking::Connection;
use zbus::blocking::connection::Builder;
use zestrel_brand::{APP_ID, NAME};

use super::{QUIETLY, Request, was_started_quietly};
use crate::assets;
use crate::identity::program_name;

const DOOR: &str = "/app/zestrel/desktop";

/// Where later copies knock.
struct Door(UnboundedSender<Request>);

#[zbus::interface(name = "app.zestrel.Desktop")]
impl Door {
    fn open(&self) {
        let _ = self.0.send(Request::Open);
    }
}

/// The right to be the only running copy.
pub struct Claim {
    /// Others find this copy as long as it exists.
    bus: Option<Connection>,
    sender: UnboundedSender<Request>,
    requests: UnboundedReceiver<Request>,
}

/// `None` when another copy runs already. That one shows its window instead.
pub fn claim() -> Option<Claim> {
    let (sender, requests) = unbounded_channel();
    let name = bus_name(&program_name());
    let open = || {
        Builder::session()?
            .serve_at(DOOR, Door(sender.clone()))?
            .name(name.as_str())?
            // By default a new copy would take the name away from the running one.
            .allow_name_replacements(false)
            .replace_existing_names(false)
            .build()
    };
    let bus = match open() {
        Ok(bus) => Some(bus),
        Err(zbus::Error::NameTaken) => {
            if !was_started_quietly()
                && let Err(error) = knock(&name)
            {
                tracing::error!("another copy runs, but doesn't answer: {error}");
            }
            return None;
        }
        Err(error) => {
            tracing::warn!("can't tell whether another copy runs: {error}");
            None
        }
    };
    Some(Claim { bus, sender, requests })
}

fn knock(name: &str) -> zbus::Result<()> {
    let bus = Connection::session()?;
    bus.call_method(Some(name), DOOR, Some("app.zestrel.Desktop"), "Open", &())?;
    Ok(())
}

/// Development builds have names of their own, which may contain anything.
fn bus_name(program: &str) -> String {
    let safe: String = program
        .chars()
        .map(|letter| if letter.is_ascii_alphanumeric() { letter } else { '_' })
        .collect();
    format!("{APP_ID}.{safe}")
}

struct Icon {
    sender: UnboundedSender<Request>,
    picture: Vec<ksni::Icon>,
    title: String,
}

impl ksni::Tray for Icon {
    fn id(&self) -> String {
        APP_ID.to_owned()
    }

    fn title(&self) -> String {
        self.title.clone()
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        self.picture.clone()
    }

    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip {
            title: self.title.clone(),
            ..Default::default()
        }
    }

    fn activate(&mut self, _: i32, _: i32, _: Option<String>) {
        let _ = self.sender.send(Request::Open);
    }

    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        let item = |label: String, request: Request| {
            let activate = move |icon: &mut Self, _: Option<String>| {
                let _ = icon.sender.send(request);
            };
            StandardItem {
                label,
                activate: Box::new(activate),
                ..Default::default()
            }
            .into()
        };
        vec![
            item(format!("Open {NAME}"), Request::Open),
            item(format!("Quit {NAME}"), Request::Quit),
        ]
    }
}

/// The icon in the panel. It goes away when this is dropped.
pub struct Presence {
    icon: Option<Handle<Icon>>,
    _bus: Option<Connection>,
}

impl Presence {
    /// The requests come from the icon, and from copies that were started later.
    pub fn new(claim: Claim) -> (Self, UnboundedReceiver<Request>) {
        let Claim { bus, sender, requests } = claim;
        let icon = icon(sender)
            .inspect_err(|error| tracing::warn!("no icon in the panel: {error}"))
            .ok();
        (Self { icon, _bus: bus }, requests)
    }

    pub fn describe(&self, state: Option<&str>) {
        let title = match state {
            Some(state) => format!("{NAME}: {state}"),
            None => NAME.to_owned(),
        };
        if let Some(icon) = &self.icon {
            icon.update(|icon| icon.title = title);
        }
    }
}

impl Drop for Presence {
    fn drop(&mut self) {
        if let Some(icon) = &self.icon {
            icon.shutdown().wait();
        }
    }
}

fn icon(sender: UnboundedSender<Request>) -> anyhow::Result<Handle<Icon>> {
    let picture = image::load_from_memory(assets::ICON)?.into_rgba8();
    let (width, height) = picture.dimensions();
    let mut data = picture.into_raw();
    // Panels want opacity first.
    data.as_chunks_mut::<4>()
        .0
        .iter_mut()
        .for_each(|pixel| pixel.rotate_right(1));
    let icon = Icon {
        sender,
        picture: vec![ksni::Icon {
            width: width as i32,
            height: height as i32,
            data,
        }],
        title: NAME.to_owned(),
    };
    // When signing in, the panel may start after this app.
    Ok(icon.assume_sni_available(true).spawn()?)
}

/// Asks the desktop to start the app when the user signs in to the computer, or not to.
pub fn start_with_system(is_wanted: bool) {
    // The one that was built last isn't the one to start.
    if cfg!(debug_assertions) {
        return;
    }
    let Some(folder) = BaseDirs::new().map(|folders| folders.config_dir().join("autostart")) else {
        return;
    };
    let program = program().filter(|_| is_wanted);
    if let Err(error) = write(&folder, program.as_deref()) {
        tracing::warn!("the desktop wasn't told whether to start the app: {error}");
    }
}

fn program() -> Option<PathBuf> {
    // An AppImage runs from a folder that is gone next time.
    std::env::var_os("APPIMAGE")
        .map(PathBuf::from)
        .or_else(|| std::env::current_exe().ok())
}

fn write(folder: &Path, program: Option<&Path>) -> io::Result<()> {
    let file = folder.join(format!("{APP_ID}.desktop"));
    let Some(program) = program else {
        return match fs::remove_file(file) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        };
    };
    fs::create_dir_all(folder)?;
    fs::write(file, entry(program))
}

fn entry(program: &Path) -> String {
    // Inside quotes these need a backslash, and that needs one of its own. Percent signs stand for something else.
    let mut path = String::new();
    for letter in program.to_string_lossy().chars() {
        match letter {
            '\\' => path.push_str(r"\\\\"),
            '"' | '`' | '$' => path.extend([r"\\", letter.encode_utf8(&mut [0; 4])]),
            '%' => path.push_str("%%"),
            letter => path.push(letter),
        }
    }
    format!("[Desktop Entry]\nType=Application\nName={NAME}\nExec=\"{path}\" {QUIETLY}\nTerminal=false\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_desktop_remembers_what_to_start() {
        let folder = tempfile::tempdir().unwrap();
        let autostart = folder.path().join("autostart");
        write(&autostart, None).unwrap();
        write(&autostart, Some(Path::new("/home/ä b/100%/zestrel"))).unwrap();
        let file = autostart.join(format!("{APP_ID}.desktop"));
        let text = fs::read_to_string(&file).unwrap();
        assert!(
            text.contains("\nExec=\"/home/ä b/100%%/zestrel\" --background\n"),
            "{text}"
        );
        write(&autostart, None).unwrap();
        assert!(!file.exists());
    }

    #[test]
    fn special_letters_stay_what_they_are() {
        let text = entry(Path::new(r#"/a"$b\c"#));
        assert!(text.contains(r#"Exec="/a\\"\\$b\\\\c" --background"#), "{text}");
    }

    #[test]
    fn every_program_name_fits_the_bus() {
        assert_eq!(bus_name("Zestrel Dev ä-1"), format!("{APP_ID}.Zestrel_Dev___1"));
    }
}
