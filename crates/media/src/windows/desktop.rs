//! Windows shows the login screen and admin prompts on desktops of their own.

use std::cell::Cell;

use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::StationsAndDesktops::*;

const EVERYTHING_ALLOWED: DESKTOP_ACCESS_FLAGS = DESKTOP_ACCESS_FLAGS(0x1000_0000);
const ORDINARY: &str = "Default";

thread_local! {
    /// The desktop this thread was moved to. It has to stay open while it is used.
    static CURRENT: Cell<Option<HDESK>> = const { Cell::new(None) };
}

/// Lets this thread see and use whichever desktop is in front: the user's, the login screen, or an admin prompt.
/// The last two only work for the system itself. Threads with windows can't be moved.
pub fn follow_desktop() -> bool {
    unsafe {
        let Ok(desktop) = OpenInputDesktop(DF_ALLOWOTHERACCOUNTHOOK, false, EVERYTHING_ALLOWED) else {
            return false;
        };
        if SetThreadDesktop(desktop).is_err() {
            let _ = CloseDesktop(desktop);
            return false;
        }
        if let Some(before) = CURRENT.replace(Some(desktop)) {
            let _ = CloseDesktop(before);
        }
    }
    true
}

/// The name of the desktop in front. `None` if this program may not know it.
pub fn desktop_in_front() -> Option<String> {
    unsafe {
        let desktop = OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_READOBJECTS).ok()?;
        let mut name = [0u16; 128];
        let size = size_of_val(&name) as u32;
        let found = GetUserObjectInformationW(HANDLE(desktop.0), UOI_NAME, Some(name.as_mut_ptr().cast()), size, None);
        let _ = CloseDesktop(desktop);
        found.ok()?;
        Some(String::from_utf16_lossy(&name).trim_end_matches('\0').to_owned())
    }
}

/// Whether the desktop in front is the one with the user's programs.
pub fn is_ordinary_desktop() -> bool {
    desktop_in_front().as_deref() == Some(ORDINARY)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_thread_can_follow_again_and_again() {
        // Nobody is in front of computers that only build.
        if desktop_in_front().is_none() {
            return;
        }
        assert!(follow_desktop());
        assert!(follow_desktop());
        assert!(desktop_in_front().is_some());
    }
}
