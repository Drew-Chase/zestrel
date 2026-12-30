use std::path::Path;

use anyhow::{Context, Result, bail};
use windows::Win32::Foundation::{ERROR_CANCELLED, WAIT_OBJECT_0};
use windows::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject};
use windows::Win32::UI::Shell::{SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW};
use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;
use windows::core::{HRESULT, HSTRING, Owned, PCWSTR, w};

/// Setting up needs one request to the server.
const LIMIT_MS: u32 = 60_000;

/// What came of asking for an admin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    Done,
    Refused,
}

/// Asks for an admin and lets the host set itself up. Blocks until the question is answered.
pub fn turn_on(ticket: &str) -> Result<Answer> {
    let app = std::env::current_exe()?;
    let program = app.parent().context("the app has no folder")?.join(crate::PROGRAM);
    run(&program, &format!("{} {ticket}", crate::ALLOW))
}

fn run(program: &Path, arguments: &str) -> Result<Answer> {
    let (program, arguments) = (HSTRING::from(program), HSTRING::from(arguments));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        // Development builds keep everything for the user, so they need no admin.
        lpVerb: if cfg!(debug_assertions) {
            w!("open")
        } else {
            w!("runas")
        },
        lpFile: PCWSTR(program.as_ptr()),
        lpParameters: PCWSTR(arguments.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    unsafe {
        if let Err(error) = ShellExecuteExW(&mut info) {
            if error.code() == HRESULT::from_win32(ERROR_CANCELLED.0) {
                return Ok(Answer::Refused);
            }
            return Err(error.into());
        }
        let process = Owned::new(info.hProcess);
        if WaitForSingleObject(*process, LIMIT_MS) != WAIT_OBJECT_0 {
            bail!("the host takes too long to set up");
        }
        let mut code = 1;
        GetExitCodeProcess(*process, &mut code)?;
        match code {
            0 => Ok(Answer::Done),
            _ => bail!("the host couldn't be set up"),
        }
    }
}
