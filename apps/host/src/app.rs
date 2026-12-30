//! Tells the app of whoever sits here who is connected.

use std::os::windows::io::AsRawHandle;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use tokio::net::windows::named_pipe::NamedPipeServer;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Pipes::GetNamedPipeClientProcessId;
use windows::Win32::System::Threading::*;
use windows::core::{Owned, PWSTR};
use zestrel_session::Host;
use zestrel_system::{FromApp, FromHost, answer_app, serve_app};

const RETRY_AFTER: Duration = Duration::from_secs(5);

/// Whether the app shows that somebody is connected.
static IS_SHOWN: AtomicBool = AtomicBool::new(false);

pub fn shows_guests() -> bool {
    IS_SHOWN.load(Ordering::Relaxed)
}

pub async fn talk(host: Arc<Host>) {
    let mut pipe = loop {
        match serve_app() {
            Ok(pipe) => break pipe,
            // The sign appears instead.
            Err(error) => tracing::warn!("the app can't be told who is connected: {error:#}"),
        }
        tokio::time::sleep(RETRY_AFTER).await;
    };
    loop {
        if let Err(error) = talk_once(&mut pipe, &host).await {
            tracing::debug!("the app is gone: {error:#}");
        }
        IS_SHOWN.store(false, Ordering::Relaxed);
        if let Err(error) = pipe.disconnect() {
            tracing::debug!("{error}");
            tokio::time::sleep(RETRY_AFTER).await;
        }
    }
}

async fn talk_once(pipe: &mut NamedPipeServer, host: &Host) -> Result<()> {
    let handle = HANDLE(pipe.as_raw_handle());
    let handle = handle.0 as isize;
    let (mut listener, mut speaker) = answer_app(pipe).await?.split();
    is_our_app(HANDLE(handle as *mut _))?;
    let mut guests = host.guests();
    guests.mark_changed();
    let speak = async {
        loop {
            guests.changed().await?;
            let names = guests
                .borrow_and_update()
                .iter()
                .map(|guest| guest.name.clone())
                .collect();
            speaker.say(&FromHost::Guests { names }).await?;
        }
        #[allow(unreachable_code)]
        anyhow::Ok(())
    };
    let listen = async {
        loop {
            match listener.hear().await? {
                FromApp::Shows { is_shown } => IS_SHOWN.store(is_shown, Ordering::Relaxed),
                FromApp::Dismiss => host.dismiss_everyone(),
                FromApp::Unknown => {}
            }
        }
        #[allow(unreachable_code)]
        anyhow::Ok(())
    };
    tokio::select! {
        result = speak => result,
        result = listen => result,
    }
}

/// Other programs could claim that they show who is connected.
fn is_our_app(pipe: HANDLE) -> Result<()> {
    let mut path = [0u16; 1024];
    let mut length = path.len() as u32;
    unsafe {
        let mut process = 0;
        GetNamedPipeClientProcessId(pipe, &mut process)?;
        let process = Owned::new(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process)?);
        QueryFullProcessImageNameW(*process, PROCESS_NAME_WIN32, PWSTR(path.as_mut_ptr()), &mut length)?;
    }
    let path = PathBuf::from(String::from_utf16_lossy(&path[..length as usize]));
    let here = std::env::current_exe()?;
    let ours = here.parent().context("the host has no folder")?.join("zestrel.exe");
    ensure!(
        path.as_os_str().eq_ignore_ascii_case(ours.as_os_str()),
        "that isn't the app"
    );
    Ok(())
}
