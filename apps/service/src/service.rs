use std::collections::HashMap;
use std::ffi::OsString;
use std::fs::OpenOptions;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use windows_service::service::{
    ServiceControl, ServiceControlAccept, ServiceExitCode, ServiceState, ServiceStatus, ServiceType,
    SessionChangeReason,
};
use windows_service::service_control_handler::{self, ServiceControlHandlerResult};
use windows_service::{define_windows_service, service_dispatcher};
use zestrel_update::service::{BY_SERVICE, LOOK_FOR_UPDATE, SERVICE};

use crate::host::{self, HostKeeper};
use crate::sessions::{self, App};
use crate::update;

const LOOK_EVERY: Duration = Duration::from_secs(5);
/// An app that crashes sooner than this after its start probably does it again.
const TOO_SOON: Duration = Duration::from_secs(60);

pub enum Event {
    Stop,
    SignedIn(u32),
    LookForUpdate,
    /// Everybody else already left, and the installer comes next.
    Installing(Sender<()>),
    UpdateEnded,
    /// Another user is in front of the computer, or nobody.
    Switched,
}

define_windows_service!(entry, main);

pub fn run() -> Result<()> {
    service_dispatcher::start(SERVICE, entry).context("only Windows can start this, as a service")
}

fn main(_: Vec<OsString>) {
    if let Err(error) = serve() {
        tracing::error!("the service failed: {error:#}");
    }
}

/// Where the service was installed. Only admins can write there.
pub fn home() -> Result<PathBuf> {
    let program = std::env::current_exe()?;
    Ok(program.parent().context("the service has no folder")?.to_owned())
}

fn write_log() -> Result<()> {
    let folder = update::folder()?;
    // Every start begins a new one, so it can't grow forever.
    let old = folder.join("service.old.log");
    let _ = std::fs::rename(folder.join("service.log"), old);
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(folder.join("service.log"))?;
    tracing_subscriber::fmt()
        .with_ansi(false)
        .with_env_filter("warn,zestrel_service=info,zestrel_update=info")
        .with_writer(Mutex::new(file))
        .try_init()
        .ok();
    Ok(())
}

fn serve() -> Result<()> {
    let (sender, events) = channel();
    let status = service_control_handler::register(SERVICE, handler(sender.clone()))?;
    let state = |current_state| ServiceStatus {
        service_type: ServiceType::OWN_PROCESS,
        current_state,
        controls_accepted: match current_state {
            ServiceState::Running => {
                ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN | ServiceControlAccept::SESSION_CHANGE
            }
            _ => ServiceControlAccept::empty(),
        },
        exit_code: ServiceExitCode::Win32(0),
        checkpoint: 0,
        wait_hint: Duration::ZERO,
        process_id: None,
    };
    status.set_service_status(state(ServiceState::Running))?;
    // Without a log it still does its work.
    let _ = write_log();
    tracing::info!("version {} started", zestrel_update::current_version());

    let mut apps: HashMap<u32, App> = HashMap::new();
    let start = |session: u32, reason: &str, apps: &mut HashMap<u32, App>| match App::start(session, reason) {
        Ok(app) => {
            apps.insert(session, app);
        }
        // Nobody is signed in there yet, or any more.
        Err(error) => tracing::debug!("nothing started in session {session}: {error:#}"),
    };
    let interrupted = update::take_interrupted();
    for session in sessions::all() {
        // Whoever had the app open before an update gets it back.
        let reason = if interrupted.contains(&session) { "" } else { BY_SERVICE };
        start(session, reason, &mut apps);
    }
    if let Err(error) = host::answer_attention() {
        tracing::warn!("Ctrl+Alt+Del can't be pressed: {error:#}");
    }
    let mut keeper = HostKeeper::default();
    keeper.look();
    let mut is_updating = false;
    let mut is_installing = false;
    loop {
        match events.recv_timeout(LOOK_EVERY) {
            Ok(Event::Stop) | Err(RecvTimeoutError::Disconnected) => break,
            Ok(Event::SignedIn(session)) => start(session, BY_SERVICE, &mut apps),
            Ok(Event::LookForUpdate) if !is_updating => {
                is_updating = true;
                let sender = sender.clone();
                std::thread::spawn(move || {
                    // Usually the installer stops this service before that returns.
                    if let Err(error) = update::run(&sender) {
                        tracing::error!("no update was installed: {error:#}");
                    }
                    let _ = sender.send(Event::UpdateEnded);
                });
            }
            Ok(Event::LookForUpdate | Event::Switched) => {}
            Ok(Event::Installing(done)) => {
                is_installing = true;
                keeper.end();
                let _ = done.send(());
            }
            Ok(Event::UpdateEnded) => {
                is_updating = false;
                is_installing = false;
                for session in update::take_interrupted() {
                    start(session, "", &mut apps);
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
        }
        if !is_installing {
            keeper.look();
        }
        if is_updating {
            continue;
        }
        // Quitting is the user's choice, but a crash must not make the computer unreachable.
        let ended: Vec<_> = apps
            .iter()
            .filter_map(|(session, app)| Some((*session, app.exit_code()?, app.started)))
            .collect();
        for (session, code, started) in ended {
            apps.remove(&session);
            if code != 0 && Instant::now() - started > TOO_SOON {
                tracing::warn!("the app in session {session} ended with {code:#x}, starting it again");
                start(session, BY_SERVICE, &mut apps);
            }
        }
    }
    keeper.end();
    status.set_service_status(state(ServiceState::Stopped))?;
    Ok(())
}

fn handler(events: Sender<Event>) -> impl FnMut(ServiceControl) -> ServiceControlHandlerResult {
    move |control| {
        let event = match control {
            ServiceControl::Interrogate => return ServiceControlHandlerResult::NoError,
            ServiceControl::Stop | ServiceControl::Shutdown => Event::Stop,
            ServiceControl::SessionChange(change) => match change.reason {
                SessionChangeReason::SessionLogon => Event::SignedIn(change.notification.session_id),
                SessionChangeReason::ConsoleConnect | SessionChangeReason::ConsoleDisconnect => Event::Switched,
                _ => return ServiceControlHandlerResult::NoError,
            },
            ServiceControl::UserEvent(code) if code.to_raw() == LOOK_FOR_UPDATE => Event::LookForUpdate,
            _ => return ServiceControlHandlerResult::NotImplemented,
        };
        let _ = events.send(event);
        ServiceControlHandlerResult::NoError
    }
}
