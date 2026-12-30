//! Keeps the host's key and sign-in where only the system and admins can read them. A folder in `ProgramData` could have
//! been made by anybody before; this part of the registry can't.

use anyhow::{Context, Result, ensure};
use data_encoding::HEXLOWER;
use uuid::Uuid;
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows::Win32::System::Registry::*;
use windows::core::{HSTRING, Owned};
use zestrel_protocol::Session;

use crate::security::Security;

/// Development builds have no installer, so they keep this for the user. Nothing there is worth protecting.
const IS_DEVELOPMENT: bool = cfg!(debug_assertions);
const ROOT: HKEY = if IS_DEVELOPMENT {
    HKEY_CURRENT_USER
} else {
    HKEY_LOCAL_MACHINE
};
const FOLDER: &str = if IS_DEVELOPMENT {
    r"Software\Zestrel Dev"
} else {
    r"Software\Zestrel"
};
const SECRET: &str = "Host";
/// Everybody may read this one.
const LINKED: &str = "SystemHost";
const SYSTEM_AND_ADMINS: &str = "D:P(A;;KA;;;SY)(A;;KA;;;BA)";

const POLICIES: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System";
/// Who may press Ctrl+Alt+Del by program: 1 for services, 2 for programs that help people use the computer, 3 for both.
const ATTENTION: &str = "SoftwareSASGeneration";
const ATTENTION_BEFORE: &str = "AttentionBefore";
const SERVICES: u32 = 1;

/// Who the host is.
#[derive(Clone)]
pub struct Kept {
    pub key: [u8; 32],
    pub session: Session,
}

fn secret() -> String {
    format!(r"{FOLDER}\{SECRET}")
}

/// Remembers the host instead of the one before. Needs an admin.
pub fn keep(kept: &Kept) -> Result<()> {
    let before = read_number(ROOT, &secret(), ATTENTION_BEFORE);
    unsafe {
        // Made anew, so its protection is certain.
        let removed = RegDeleteTreeW(ROOT, &HSTRING::from(secret()));
        ensure!(
            removed == ERROR_SUCCESS || removed == ERROR_FILE_NOT_FOUND,
            "{removed:?}"
        );
        let security = Security::new(SYSTEM_AND_ADMINS)?;
        let attributes = security.attributes();
        let mut key = HKEY::default();
        RegCreateKeyExW(
            ROOT,
            &HSTRING::from(secret()),
            None,
            None,
            REG_OPTION_NON_VOLATILE,
            KEY_ALL_ACCESS,
            (!IS_DEVELOPMENT).then_some(&raw const attributes),
            &mut key,
            None,
        )
        .ok()?;
        drop(Owned::new(key));
    }
    write_text(&secret(), "Key", &HEXLOWER.encode(&kept.key))?;
    write_text(&secret(), "Session", &serde_json::to_string(&kept.session)?)?;
    if !IS_DEVELOPMENT {
        let current = read_number(HKEY_LOCAL_MACHINE, POLICIES, ATTENTION).unwrap_or(0);
        if let Some(before) = before.or((current & SERVICES == 0).then_some(current)) {
            write_number(ROOT, &secret(), ATTENTION_BEFORE, before)?;
        }
        write_number(HKEY_LOCAL_MACHINE, POLICIES, ATTENTION, current | SERVICES)?;
    }
    // Last, because the service starts the host as soon as it sees this.
    write_text(FOLDER, LINKED, &kept.session.device.to_string())
}

pub fn read() -> Result<Kept> {
    let text = |name| read_text(&secret(), name).context("no host is set up");
    let key = HEXLOWER.decode(text("Key")?.as_bytes())?;
    Ok(Kept {
        key: key.try_into().ok().context("the key has another length")?,
        session: serde_json::from_str(&text("Session")?)?,
    })
}

/// The computer whose system host this PC has.
pub fn linked_device() -> Option<Uuid> {
    read_text(FOLDER, LINKED)?.parse().ok()
}

/// Undoes [`keep`].
pub fn forget() {
    let (folder, secret) = (HSTRING::from(FOLDER), secret());
    if let Some(before) = read_number(ROOT, &secret, ATTENTION_BEFORE) {
        let _ = write_number(HKEY_LOCAL_MACHINE, POLICIES, ATTENTION, before);
    }
    unsafe {
        let _ = RegDeleteKeyValueW(ROOT, &folder, &HSTRING::from(LINKED));
        let _ = RegDeleteTreeW(ROOT, &HSTRING::from(secret));
    }
}

fn read_text(folder: &str, name: &str) -> Option<String> {
    let mut text = [0u16; 4096];
    let mut size = size_of_val(&text) as u32;
    let flags = RRF_RT_REG_SZ | RRF_SUBKEY_WOW6464KEY;
    unsafe {
        RegGetValueW(
            ROOT,
            &HSTRING::from(folder),
            &HSTRING::from(name),
            flags,
            None,
            Some(text.as_mut_ptr().cast()),
            Some(&mut size),
        )
    }
    .ok()
    .ok()?;
    Some(String::from_utf16_lossy(&text[..(size as usize / 2).saturating_sub(1)]))
}

fn write_text(folder: &str, name: &str, text: &str) -> Result<()> {
    let text: Vec<u16> = text.encode_utf16().chain([0]).collect();
    let (data, size) = (text.as_ptr().cast(), size_of_val(text.as_slice()) as u32);
    let (folder, name) = (HSTRING::from(folder), HSTRING::from(name));
    unsafe { RegSetKeyValueW(ROOT, &folder, &name, REG_SZ.0, Some(data), size) }.ok()?;
    Ok(())
}

fn read_number(root: HKEY, folder: &str, name: &str) -> Option<u32> {
    let (mut number, mut size) = (0u32, 4);
    let (folder, name) = (HSTRING::from(folder), HSTRING::from(name));
    let data = Some((&raw mut number).cast());
    unsafe { RegGetValueW(root, &folder, &name, RRF_RT_REG_DWORD, None, data, Some(&mut size)) }
        .ok()
        .ok()?;
    Some(number)
}

fn write_number(root: HKEY, folder: &str, name: &str, number: u32) -> Result<()> {
    let (folder, name) = (HSTRING::from(folder), HSTRING::from(name));
    let data = Some((&raw const number).cast());
    unsafe { RegSetKeyValueW(root, &folder, &name, REG_DWORD.0, data, 4) }.ok()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use zestrel_protocol::Account;

    #[test]
    fn a_host_is_kept_and_forgotten() {
        // Only touches what development builds use. Leaves somebody's own alone.
        if linked_device().is_some() {
            return;
        }
        let kept = Kept {
            key: [7; 32],
            session: Session {
                token: "secret".to_owned(),
                device: Uuid::from_bytes([1; 16]),
                account: Account {
                    email: "ada@example.com".to_owned(),
                },
            },
        };
        keep(&kept).unwrap();
        assert_eq!(linked_device(), Some(kept.session.device));
        let found = read().unwrap();
        assert_eq!((found.key, found.session.token.as_str()), ([7; 32], "secret"));
        forget();
        assert!(read().is_err() && linked_device().is_none());
    }
}
