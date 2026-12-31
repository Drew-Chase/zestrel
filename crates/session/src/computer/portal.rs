//! Asks the user, in a window of the desktop itself, whether this program may show the screen and use mouse and keyboard.
//! KDE only allows it this way. It remembers the answer with a token that is good for one time and brings the next one.

use std::collections::HashMap;
use std::os::fd::OwnedFd;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use zbus::blocking::{Connection, Proxy};
use zbus::zvariant::{ObjectPath, OwnedFd as BusFd, OwnedObjectPath, OwnedValue, Value};
use zestrel_media::Display;

const SERVICE: &str = "org.freedesktop.portal.Desktop";
const PATH: &str = "/org/freedesktop/portal/desktop";
const REMOTE_DESKTOP: &str = "org.freedesktop.portal.RemoteDesktop";
const SCREEN_CAST: &str = "org.freedesktop.portal.ScreenCast";
const REQUEST: &str = "org.freedesktop.portal.Request";
const SESSION: &str = "org.freedesktop.portal.Session";
const STORE: &str = "org.freedesktop.impl.portal.PermissionStore";

const KEYBOARD_AND_POINTER: u32 = 1 | 2;
const MONITORS: u32 = 1;
/// The pointer comes beside the pictures.
const POINTER_BESIDE: u32 = 4;
const UNTIL_TAKEN_BACK: u32 = 2;

/// For everything that needs no answer from the user.
const SOON: Duration = Duration::from_secs(10);
/// Somebody waits on the other side, and maybe nobody is here.
const WITH_VISITOR: Duration = Duration::from_secs(25);
const WITH_USER: Duration = Duration::from_secs(300);

/// The desktop has to be asked for permission first.
#[derive(Debug)]
pub struct NeedsPermission;

impl std::fmt::Display for NeedsPermission {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("the desktop has not allowed this yet")
    }
}

impl std::error::Error for NeedsPermission {}

type Keep = Box<dyn Fn(Option<&str>) + Send + Sync>;

/// What the user allowed. It outlives this program.
pub struct Permission {
    token: Mutex<Option<String>>,
    keep: Keep,
}

impl Permission {
    /// `keep` writes the next token down. `None` means that the user has to be asked again.
    pub fn new(token: Option<String>, keep: impl Fn(Option<&str>) + Send + Sync + 'static) -> Self {
        Self {
            token: Mutex::new(token),
            keep: Box::new(keep),
        }
    }

    pub fn is_given(&self) -> bool {
        self.token().is_some()
    }

    fn token(&self) -> Option<String> {
        self.token.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    fn change(&self, token: Option<String>) {
        (self.keep)(token.as_deref());
        *self.token.lock().unwrap_or_else(PoisonError::into_inner) = token;
    }

    /// Uses it for one session.
    pub fn use_once(&self) -> Result<Portal> {
        let token = self.token().ok_or(NeedsPermission)?;
        match Portal::open(Some(&token), WITH_VISITOR) {
            Ok((portal, next)) => {
                self.change(next);
                Ok(portal)
            }
            Err(error) => {
                // Other problems may go away by themselves.
                if error.is::<Refused>() {
                    self.change(None);
                }
                Err(error)
            }
        }
    }
}

/// Lets the user decide, and returns the token for the first time. Waits for the answer.
pub fn ask_permission() -> Result<String> {
    let (_portal, token) = Portal::open(None, WITH_USER)?;
    token.context("the desktop won't remember it. Leave the box about restoring this ticked")
}

/// Takes the token off the desktop's own list, so nothing is left of it.
pub fn forget_permission(token: &str) -> Result<()> {
    let bus = Connection::session()?;
    let path = "/org/freedesktop/impl/portal/PermissionStore";
    bus.call_method(Some(STORE), path, Some(STORE), "Delete", &("remote-desktop", token))?;
    Ok(())
}

/// Whether this desktop is one that is asked this way.
pub fn is_used() -> bool {
    let desktops = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    desktops.split(':').any(|desktop| desktop.eq_ignore_ascii_case("KDE"))
}

/// The user said no, or nothing.
#[derive(Debug)]
struct Refused;

impl std::fmt::Display for Refused {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("nobody allowed it")
    }
}

impl std::error::Error for Refused {}

type Results = HashMap<String, OwnedValue>;
type Wishes<'a> = HashMap<&'a str, Value<'a>>;

/// What the user allowed, for as long as this exists.
pub struct Portal {
    bus: Connection,
    session: OwnedObjectPath,
    monitors: Vec<Monitor>,
    is_over: Arc<AtomicBool>,
}

/// One of the monitors that may be seen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Monitor {
    /// The number of its stream.
    pub node: u32,
    /// On the desktop, which may be scaled.
    pub place: (i32, i32),
    pub size: (i32, i32),
}

impl Portal {
    fn open(token: Option<&str>, patience: Duration) -> Result<(Self, Option<String>)> {
        let bus = Connection::session().context("there is no session bus")?;
        // Tells who is asking. Older desktops don't know it, and find out on their own.
        let name: (&str, Wishes) = (zestrel_brand::APP_ID, HashMap::new());
        let registry = Some("org.freedesktop.host.portal.Registry");
        if let Err(error) = bus.call_method(Some(SERVICE), PATH, registry, "Register", &name) {
            tracing::debug!("the desktop doesn't know this program by name: {error}");
        }
        let desk = Proxy::new(&bus, SERVICE, PATH, REMOTE_DESKTOP)?;
        let screens = Proxy::new(&bus, SERVICE, PATH, SCREEN_CAST)?;

        let made = ask(&bus, SOON, |mut wishes| {
            wishes.insert("session_handle_token", new_word().into());
            desk.call_method("CreateSession", &(wishes,))
        })?;
        let session: String = made
            .get("session_handle")
            .context("the desktop started nothing")?
            .try_clone()?
            .try_into()?;
        let session = OwnedObjectPath::try_from(session)?;
        let mut portal = Self {
            is_over: watch(&bus, &session)?,
            bus: bus.clone(),
            session: session.clone(),
            monitors: Vec::new(),
        };
        ask(&bus, SOON, |mut wishes| {
            wishes.insert("types", KEYBOARD_AND_POINTER.into());
            wishes.insert("persist_mode", UNTIL_TAKEN_BACK.into());
            if let Some(token) = token {
                wishes.insert("restore_token", token.to_owned().into());
            }
            desk.call_method("SelectDevices", &(&session, wishes))
        })?;
        ask(&bus, SOON, |mut wishes| {
            wishes.insert("types", MONITORS.into());
            wishes.insert("multiple", true.into());
            wishes.insert("cursor_mode", POINTER_BESIDE.into());
            screens.call_method("SelectSources", &(&session, wishes))
        })?;
        let started = ask(&bus, patience, |wishes| {
            desk.call_method("Start", &(&session, "", wishes))
        })?;
        let devices = started
            .get("devices")
            .and_then(|devices| u32::try_from(devices).ok())
            .unwrap_or(0);
        if devices & KEYBOARD_AND_POINTER != KEYBOARD_AND_POINTER {
            bail!(Refused);
        }
        portal.monitors = started
            .get("streams")
            .map(|streams| monitors(streams))
            .unwrap_or_default();
        if portal.monitors.is_empty() {
            bail!(Refused);
        }
        let next = started
            .get("restore_token")
            .and_then(|token| <&str>::try_from(token).ok())
            .map(ToOwned::to_owned);
        Ok((portal, next))
    }

    /// The stream that shows this monitor.
    pub fn monitor(&self, display: &Display) -> Option<Monitor> {
        let place = (display.left, display.top);
        self.monitors.iter().find(|monitor| monitor.place == place).copied()
    }

    /// Whether the user took it back.
    pub fn is_over(&self) -> bool {
        self.is_over.load(Ordering::Relaxed)
    }

    /// A connection to PipeWire on which only these monitors are.
    pub fn screens(&self) -> Result<OwnedFd> {
        self.connect(SCREEN_CAST, "OpenPipeWireRemote")
    }

    /// The way for mouse and keyboard. Only possible once.
    pub fn hands(&self) -> Result<OwnedFd> {
        self.connect(REMOTE_DESKTOP, "ConnectToEIS")
            .context("this version of the desktop doesn't let others use the mouse and the keyboard")
    }

    fn connect(&self, interface: &str, method: &str) -> Result<OwnedFd> {
        let proxy = Proxy::new(&self.bus, SERVICE, PATH, interface)?;
        let file: BusFd = proxy.call(method, &(&self.session, Wishes::new()))?;
        Ok(file.into())
    }
}

impl Drop for Portal {
    fn drop(&mut self) {
        let closed = self
            .bus
            .call_method(Some(SERVICE), &self.session, Some(SESSION), "Close", &());
        if let Err(error) = closed {
            tracing::debug!("the desktop had ended it already: {error}");
        }
        // Ends those who wait for a signal.
        let _ = self.bus.clone().close();
    }
}

/// Becomes true when the desktop ends the session.
fn watch(bus: &Connection, session: &OwnedObjectPath) -> Result<Arc<AtomicBool>> {
    let is_over = Arc::new(AtomicBool::new(false));
    let proxy = Proxy::new_owned(bus.clone(), SERVICE, session.clone(), SESSION)?;
    let mut closed = proxy.receive_signal("Closed")?;
    let known = is_over.clone();
    std::thread::Builder::new().name("portal".to_owned()).spawn(move || {
        // Also ends together with the connection.
        closed.next();
        known.store(true, Ordering::Relaxed);
    })?;
    Ok(is_over)
}

fn new_word() -> String {
    static NEXT: AtomicU32 = AtomicU32::new(1);
    format!(
        "zestrel_{}_{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

/// The portal answers requests later, with a signal.
fn ask(
    bus: &Connection,
    patience: Duration,
    call: impl FnOnce(Wishes<'_>) -> zbus::Result<zbus::Message>,
) -> Result<Results> {
    let word = new_word();
    let me = bus.unique_name().context("the session bus gave no name")?;
    let me = me.trim_start_matches(':').replace('.', "_");
    let path = ObjectPath::try_from(format!("{PATH}/request/{me}/{word}"))?.into_owned();
    // Listens first, or the answer could be faster.
    let request = Proxy::new_owned(bus.clone(), SERVICE, path.clone(), REQUEST)?;
    let mut answers = request.receive_signal("Response")?;
    let (sender, answer) = mpsc::channel();
    std::thread::Builder::new().name("portal".to_owned()).spawn(move || {
        if let Some(message) = answers.next() {
            let _ = sender.send(message.body().deserialize::<(u32, Results)>());
        }
    })?;
    call(HashMap::from([("handle_token", word.into())])).context("the desktop doesn't offer this")?;
    match answer.recv_timeout(patience) {
        Ok(answer) => match answer? {
            (0, results) => Ok(results),
            (1, _) => bail!(Refused),
            (code, _) => bail!("the desktop couldn't do that ({code})"),
        },
        Err(_) => {
            // Takes the window away.
            let _ = bus.call_method(Some(SERVICE), &path, Some(REQUEST), "Close", &());
            bail!(Refused)
        }
    }
}

fn monitors(streams: &Value<'_>) -> Vec<Monitor> {
    let Value::Array(streams) = streams else {
        return Vec::new();
    };
    let pair = |about: &Value<'_>, name: &str| {
        let Value::Dict(about) = about else { return None };
        let (_, value) = about
            .iter()
            .find(|(key, _)| matches!(key, Value::Str(key) if key == name))?;
        let value = match value {
            Value::Value(inner) => inner,
            other => other,
        };
        match value {
            Value::Structure(pair) => match pair.fields() {
                [Value::I32(first), Value::I32(second)] => Some((*first, *second)),
                _ => None,
            },
            _ => None,
        }
    };
    let read = |stream: &Value<'_>| {
        let Value::Structure(stream) = stream else { return None };
        let [Value::U32(node), about] = stream.fields() else {
            return None;
        };
        Some(Monitor {
            node: *node,
            place: pair(about, "position").unwrap_or_default(),
            size: pair(about, "size")?,
        })
    };
    streams.inner().iter().filter_map(read).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn monitors_are_read() {
        let about = |x: i32| {
            HashMap::from([
                ("position", Value::from((x, 0_i32))),
                ("size", Value::from((1920_i32, 1080_i32))),
                ("source_type", Value::from(1_u32)),
            ])
        };
        let streams = Value::from(vec![(41_u32, about(0)), (42, about(1920))]);
        let found = monitors(&streams);
        assert_eq!(found.iter().map(|one| one.node).collect::<Vec<_>>(), [41, 42]);
        assert_eq!((found[1].place, found[1].size), ((1920, 0), (1920, 1080)));
        assert!(monitors(&Value::from(5_u32)).is_empty());
    }

    /// Opens a window of the desktop, then moves the pointer and types an "a". With a token from before in
    /// `ZESTREL_TOKEN` there should be no window.
    #[test]
    #[ignore = "needs KDE, and somebody who allows it"]
    fn the_desktop_can_be_used() {
        let token = std::env::var("ZESTREL_TOKEN").or_else(|_| ask_permission()).unwrap();
        let permission = Permission::new(Some(token), |next| println!("next: {next:?}"));
        let portal = permission.use_once().unwrap();
        println!("monitors: {:?}", portal.monitors);
        let (monitor, second) = (portal.monitors[0], Duration::from_secs(1));
        portal.screens().unwrap();
        let size = (monitor.size.0 as u32, monitor.size.1 as u32);
        let mut hands = crate::computer::emulated::Emulated::new(portal.hands().unwrap(), monitor, size).unwrap();
        for step in 0..8_u16 {
            hands.point(step * 8000, step * 4000).unwrap();
            std::thread::sleep(second / 2);
            hands.move_by(10, 5).unwrap();
            hands.press_button(0x110, true).unwrap();
            hands.press_button(0x110, false).unwrap();
            hands.press_key(30, true).unwrap();
            hands.press_key(30, false).unwrap();
            hands.scroll(0, 120).unwrap();
            std::thread::sleep(second / 2);
        }
        assert!(!portal.is_over());
    }

    /// The token from `ZESTREL_TOKEN` is of no use afterwards.
    #[test]
    #[ignore = "needs KDE, and a token"]
    fn permissions_can_be_forgotten() {
        let token = std::env::var("ZESTREL_TOKEN").unwrap();
        forget_permission(&token).unwrap();
        assert!(forget_permission(&token).is_err());
    }
}
