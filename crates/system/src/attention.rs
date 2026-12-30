use anyhow::Result;
use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
use windows::Win32::System::Threading::*;
use windows::core::{HSTRING, Owned};

use crate::security::Security;

const NAME: &str = r"Global\ZestrelAttention";
/// Otherwise any program could press Ctrl+Alt+Del.
const ONLY_THE_SYSTEM: &str = "D:P(A;;GA;;;SY)";

/// Lets the host ask the service for Ctrl+Alt+Del, which only services may press.
pub struct Attention(Owned<HANDLE>);

// Any thread may use an event.
unsafe impl Send for Attention {}
unsafe impl Sync for Attention {}

impl Attention {
    /// For the service.
    pub fn new() -> Result<Self> {
        let security = Security::new(ONLY_THE_SYSTEM)?;
        let attributes = security.attributes();
        let event = unsafe { CreateEventW(Some(&attributes), false, false, &HSTRING::from(NAME))? };
        Ok(Self(unsafe { Owned::new(event) }))
    }

    /// For the host.
    pub fn open() -> Result<Self> {
        let event = unsafe { OpenEventW(EVENT_MODIFY_STATE, false, &HSTRING::from(NAME))? };
        Ok(Self(unsafe { Owned::new(event) }))
    }

    pub fn ask(&self) {
        let _ = unsafe { SetEvent(*self.0) };
    }

    /// Returns `false` if waiting is impossible.
    pub fn wait(&self) -> bool {
        unsafe { WaitForSingleObject(*self.0, INFINITE) == WAIT_OBJECT_0 }
    }
}
