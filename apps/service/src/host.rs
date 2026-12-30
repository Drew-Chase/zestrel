//! Starting the system host, once an admin allowed it, for whatever is in front of this computer.

use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use windows::Win32::Foundation::{HANDLE, STILL_ACTIVE};
use windows::Win32::Security::*;
use windows::Win32::System::JobObjects::*;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
use windows::Win32::System::RemoteDesktop::WTSGetActiveConsoleSessionId;
use windows::Win32::System::Threading::*;
use windows::core::{BOOL, HSTRING, Owned, PWSTR, s, w};
use zestrel_system::Attention;

/// A host that can't work, for example without a graphics card, shouldn't be tried all the time.
const RETRY_AFTER: Duration = Duration::from_secs(20);
const NOBODY: u32 = u32::MAX;

/// Ends when it is dropped, also when the service crashes.
struct Running {
    process: Owned<HANDLE>,
    _job: Owned<HANDLE>,
    session: u32,
}

#[derive(Default)]
pub struct HostKeeper {
    running: Option<Running>,
    last_start: Option<Instant>,
}

impl HostKeeper {
    /// Makes sure that the host runs where it should, or not at all.
    pub fn look(&mut self) {
        let session = unsafe { WTSGetActiveConsoleSessionId() };
        let is_wanted = zestrel_system::linked_device().is_some() && session != NOBODY;
        if let Some(running) = &self.running {
            let has_ended = unsafe { WaitForSingleObject(*running.process, 0) }.0 == 0;
            // It ends itself when it is turned off, after telling the others.
            if !has_ended && (!is_wanted || running.session == session) {
                return;
            }
            if has_ended {
                let mut code = STILL_ACTIVE.0 as u32;
                let _ = unsafe { GetExitCodeProcess(*running.process, &mut code) };
                tracing::info!("the host ended with {code:#x}");
            }
            self.running = None;
        }
        if !is_wanted || self.last_start.is_some_and(|at| at.elapsed() < RETRY_AFTER) {
            return;
        }
        self.last_start = Some(Instant::now());
        match start(session) {
            Ok(running) => {
                tracing::info!("the host started in session {session}");
                self.running = Some(running);
            }
            Err(error) => tracing::error!("the host doesn't start: {error:#}"),
        }
    }

    pub fn end(&mut self) {
        self.running = None;
        self.last_start = None;
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        unsafe {
            let _ = TerminateProcess(*self.process, 0);
            // An update can't replace the program before that.
            WaitForSingleObject(*self.process, 5000);
        }
    }
}

fn start(session: u32) -> Result<Running> {
    let program = crate::service::home()?.join(zestrel_system::PROGRAM);
    ensure!(program.is_file(), "{} is missing", program.display());
    unsafe {
        let token = system_token(session)?;
        let settings = JOBOBJECT_EXTENDED_LIMIT_INFORMATION {
            BasicLimitInformation: JOBOBJECT_BASIC_LIMIT_INFORMATION {
                LimitFlags: JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
                ..Default::default()
            },
            ..Default::default()
        };
        let job = Owned::new(CreateJobObjectW(None, None)?);
        SetInformationJobObject(
            *job,
            JobObjectExtendedLimitInformation,
            (&raw const settings).cast(),
            size_of_val(&settings) as u32,
        )?;
        let process = Owned::new(launch(*token, &program)?);
        if let Err(error) = AssignProcessToJobObject(*job, *process) {
            let _ = TerminateProcess(*process, 1);
            return Err(error.into());
        }
        Ok(Running {
            process,
            _job: job,
            session,
        })
    }
}

/// The service's own rights, but in the session with the screen.
unsafe fn system_token(session: u32) -> Result<Owned<HANDLE>> {
    unsafe {
        let mut own = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_DUPLICATE | TOKEN_QUERY, &mut own)?;
        let own = Owned::new(own);
        let mut token = HANDLE::default();
        DuplicateTokenEx(
            *own,
            TOKEN_ALL_ACCESS,
            None,
            SecurityImpersonation,
            TokenPrimary,
            &mut token,
        )?;
        let token = Owned::new(token);
        SetTokenInformation(*token, TokenSessionId, (&raw const session).cast(), 4)?;
        Ok(token)
    }
}

unsafe fn launch(token: HANDLE, program: &Path) -> Result<HANDLE> {
    let line = format!(r#""{}""#, program.display());
    let mut line: Vec<u16> = line.encode_utf16().chain([0]).collect();
    let settings = STARTUPINFOW {
        cb: size_of::<STARTUPINFOW>() as u32,
        lpDesktop: PWSTR(w!("winsta0\\default").as_ptr().cast_mut()),
        ..Default::default()
    };
    let mut process = PROCESS_INFORMATION::default();
    unsafe {
        CreateProcessAsUserW(
            Some(token),
            &HSTRING::from(program),
            Some(PWSTR(line.as_mut_ptr())),
            None,
            None,
            false,
            CREATE_NO_WINDOW,
            None,
            None,
            &settings,
            &mut process,
        )?;
        drop(Owned::new(process.hThread));
    }
    Ok(process.hProcess)
}

/// Presses Ctrl+Alt+Del whenever the host asks. Windows only listens to services.
pub fn answer_attention() -> Result<()> {
    type Send = unsafe extern "system" fn(BOOL);
    let attention = Attention::new()?;
    let send: Send = unsafe {
        let library = LoadLibraryExW(w!("sas.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32)?;
        let found = GetProcAddress(library, s!("SendSAS")).context("Windows has no SendSAS")?;
        std::mem::transmute::<unsafe extern "system" fn() -> isize, Send>(found)
    };
    std::thread::spawn(move || {
        while attention.wait() {
            unsafe { send(false.into()) };
        }
    });
    Ok(())
}
