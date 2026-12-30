//! Starting and ending the app for the people who are signed in to this computer.

use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::Result;
use windows::Win32::Foundation::{HANDLE, STILL_ACTIVE};
use windows::Win32::System::Diagnostics::ToolHelp::*;
use windows::Win32::System::Environment::{CreateEnvironmentBlock, DestroyEnvironmentBlock};
use windows::Win32::System::RemoteDesktop::*;
use windows::Win32::System::Threading::*;
use windows::core::{HSTRING, Owned, PWSTR, w};

const PROGRAM: &str = "zestrel.exe";

pub struct App {
    process: Owned<HANDLE>,
    pub started: Instant,
}

/// The sessions that somebody is signed in to, in front of this computer or not.
pub fn all() -> Vec<u32> {
    let (mut list, mut count) = (std::ptr::null_mut(), 0);
    if let Err(error) = unsafe { WTSEnumerateSessionsW(None, 0, 1, &mut list, &mut count) } {
        tracing::warn!("Windows doesn't say who is signed in: {error}");
        return Vec::new();
    }
    let sessions = unsafe { std::slice::from_raw_parts(list, count as usize) };
    let signed_in = [WTSActive, WTSDisconnected];
    // Services live in session 0.
    let found = (sessions.iter())
        .filter(|session| session.SessionId != 0 && signed_in.contains(&session.State))
        .map(|session| session.SessionId)
        .collect();
    unsafe { WTSFreeMemory(list.cast()) };
    found
}

impl App {
    /// Starts it without a window, as the user of that session and with no more rights than they have.
    pub fn start(session: u32, reason: &str) -> Result<Self> {
        let program = crate::service::home()?.join(PROGRAM);
        let line = format!(r#""{}" --background {reason}"#, program.display());
        let mut line: Vec<u16> = line.encode_utf16().chain([0]).collect();
        unsafe {
            let mut token = HANDLE::default();
            WTSQueryUserToken(session, &mut token)?;
            let token = Owned::new(token);
            let mut environment = std::ptr::null_mut();
            CreateEnvironmentBlock(&mut environment, Some(*token), false)?;
            let settings = STARTUPINFOW {
                cb: size_of::<STARTUPINFOW>() as u32,
                lpDesktop: PWSTR(w!("winsta0\\default").as_ptr().cast_mut()),
                ..Default::default()
            };
            let mut process = PROCESS_INFORMATION::default();
            let started = CreateProcessAsUserW(
                Some(*token),
                &HSTRING::from(program.as_path()),
                Some(PWSTR(line.as_mut_ptr())),
                None,
                None,
                false,
                CREATE_UNICODE_ENVIRONMENT,
                Some(environment),
                None,
                &settings,
                &mut process,
            );
            let _ = DestroyEnvironmentBlock(environment);
            started?;
            let _thread = Owned::new(process.hThread);
            Ok(Self {
                process: Owned::new(process.hProcess),
                started: Instant::now(),
            })
        }
    }

    /// `None` while it runs.
    pub fn exit_code(&self) -> Option<u32> {
        let mut code = 0;
        unsafe { GetExitCodeProcess(*self.process, &mut code) }.ok()?;
        (code != STILL_ACTIVE.0 as u32).then_some(code)
    }
}

/// Ends every copy of the installed app, and returns the sessions they were in.
pub fn end_all() -> Result<Vec<u32>> {
    let program = crate::service::home()?.join(PROGRAM);
    let mut sessions = Vec::new();
    unsafe {
        let all = Owned::new(CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)?);
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut found = Process32FirstW(*all, &mut entry);
        while found.is_ok() {
            if let Some(process) = open(entry.th32ProcessID, &program) {
                let mut session = 0;
                if ProcessIdToSessionId(entry.th32ProcessID, &mut session).is_ok() {
                    sessions.push(session);
                }
                TerminateProcess(*process, 0)?;
                // Its file stays locked until it is really gone.
                WaitForSingleObject(*process, 5000);
            }
            found = Process32NextW(*all, &mut entry);
        }
    }
    sessions.sort_unstable();
    sessions.dedup();
    Ok(sessions)
}

/// Opens a process if it runs this program. Its name alone could be anybody's.
unsafe fn open(process: u32, program: &Path) -> Option<Owned<HANDLE>> {
    let rights = PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE | PROCESS_SYNCHRONIZE;
    let process = unsafe { Owned::new(OpenProcess(rights, false, process).ok()?) };
    let mut path = [0u16; 1024];
    let mut length = path.len() as u32;
    unsafe { QueryFullProcessImageNameW(*process, PROCESS_NAME_WIN32, PWSTR(path.as_mut_ptr()), &mut length) }.ok()?;
    let path = PathBuf::from(String::from_utf16_lossy(&path[..length as usize]));
    let same = path.as_os_str().eq_ignore_ascii_case(program.as_os_str());
    same.then_some(process)
}
