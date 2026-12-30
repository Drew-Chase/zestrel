//! What the app and the Windows service have to agree on.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use windows::Win32::System::Registry::*;
use windows::core::HSTRING;
use windows_service::service::{ServiceAccess, UserEventCode};
use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};
use zestrel_brand::NAME;

/// The service's name.
pub const SERVICE: &str = NAME;
/// The only thing that others can tell the service. It carries nothing, so there is nothing to forge.
pub const LOOK_FOR_UPDATE: u32 = 200;
/// The service starts the app with this. The app ends again if its user doesn't want that.
pub const BY_SERVICE: &str = "--by-service";

/// Which installer was used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Installer {
    Setup,
    Msi,
}

impl Installer {
    pub fn file_name(self, version: &semver::Version) -> String {
        let ending = match self {
            Self::Setup => "setup.exe",
            Self::Msi => "setup.msi",
        };
        format!("zestrel-v{version}-windows-x86_64-{ending}")
    }
}

/// Which installer put this program here, if one did. Only admins can write what this reads.
pub fn installed_as(program: &Path) -> Option<Installer> {
    let folder = PathBuf::from(read("InstallPath")?);
    // Installers write a backslash at the end, or don't.
    if program.parent()? != folder.components().as_path() {
        return None;
    }
    match read("InstalledBy")?.as_str() {
        "setup" => Some(Installer::Setup),
        "msi" => Some(Installer::Msi),
        _ => None,
    }
}

fn read(name: &str) -> Option<String> {
    let (key, name) = (HSTRING::from(format!(r"Software\{NAME}")), HSTRING::from(name));
    let mut text = [0u16; 1024];
    let mut size = size_of_val(&text) as u32;
    let data = Some(text.as_mut_ptr().cast());
    let flags = RRF_RT_REG_SZ | RRF_SUBKEY_WOW6464KEY;
    unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, &key, &name, flags, None, data, Some(&mut size)) }
        .ok()
        .ok()?;
    Some(String::from_utf16_lossy(&text[..(size as usize / 2).saturating_sub(1)]))
}

/// Windows lets signed-in users send such signals to services, but not change or stop them.
pub fn ask_for_update() -> Result<()> {
    let services = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)?;
    let service = services
        .open_service(SERVICE, ServiceAccess::USER_DEFINED_CONTROL)
        .context("the service is missing")?;
    let code = UserEventCode::from_raw(LOOK_FOR_UPDATE).expect("the number is in the allowed range");
    service.notify(code).context("the service doesn't run")?;
    Ok(())
}
