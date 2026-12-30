//! How this copy of the app came to this computer, which decides how it is replaced.

use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use anyhow::{Context, Result};
use semver::Version;

use crate::Source;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Installation {
    /// By an installer for Windows. The service replaces it, because users can't.
    Managed,
    /// By `installer.sh`, which also replaces it.
    Home(PathBuf),
    /// A program that somebody put somewhere.
    Portable(PathBuf),
}

/// What makes the new version run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Next {
    /// The service ends this copy and starts the new one.
    Wait,
    /// This copy has to end and start its successor.
    Restart,
}

impl Installation {
    /// `None` when it can't be replaced.
    pub fn detect() -> Option<Self> {
        let program = std::env::current_exe().ok()?;
        if let Some(installed) = Self::installed(&program) {
            return Some(installed);
        }
        let folder = program.parent()?;
        tempfile::tempfile_in(folder).ok()?;
        Some(Self::Portable(program))
    }

    /// `None` when no installer put this program here.
    fn installed(program: &Path) -> Option<Self> {
        #[cfg(windows)]
        if crate::service::installed_as(program).is_some() {
            return Some(Self::Managed);
        }
        home_program().filter(|home| home == program).map(Self::Home)
    }

    /// The program to start after an update.
    pub fn program(&self) -> Option<&Path> {
        match self {
            Self::Managed => None,
            Self::Home(program) | Self::Portable(program) => Some(program),
        }
    }

    /// Downloads and installs the newest version. Blocks.
    pub fn update(&self, source: &Source, current: &Version) -> Result<Next> {
        #[cfg(windows)]
        if *self == Self::Managed {
            // It looks for the update itself, and trusts nobody's word.
            crate::service::ask_for_update()?;
            return Ok(Next::Wait);
        }
        let release = source.newer_than(current)?.context("there is no newer version")?;
        let folder = tempfile::tempdir()?;
        let download = source.download(&release, &portable_name(&release.version), folder.path())?;
        match self {
            #[cfg(target_os = "linux")]
            Self::Home(_) => linux::run_installer(&download.path, folder.path())?,
            Self::Portable(program) => replace(program, &unpack(&download.path, folder.path())?)?,
            _ => anyhow::bail!("this copy can't be replaced"),
        }
        Ok(Next::Restart)
    }
}

/// The folder of a copy that somebody just put somewhere, even where it can't be replaced. `None` for installed ones.
/// Ask early: during an update, the running program loses its place.
pub fn portable_folder() -> Option<&'static Path> {
    static FOLDER: LazyLock<Option<PathBuf>> = LazyLock::new(|| {
        let program = std::env::current_exe().ok()?;
        match Installation::installed(&program) {
            Some(_) => None,
            None => program.parent().map(Path::to_owned),
        }
    });
    FOLDER.as_deref()
}

/// Cleans up after an update that replaced the running program.
pub fn forget_old_program() {
    if let Ok(program) = std::env::current_exe() {
        let _ = std::fs::remove_file(old(&program));
    }
}

fn portable_name(version: &Version) -> String {
    match cfg!(windows) {
        true => format!("zestrel-v{version}-windows-x86_64-portable.zip"),
        false => format!("zestrel-v{version}-linux-x86_64-portable.tar.gz"),
    }
}

/// Where `installer.sh` puts the app.
fn home_program() -> Option<PathBuf> {
    let home = PathBuf::from(std::env::var_os("HOME").filter(|_| cfg!(target_os = "linux"))?);
    home.join(".local/lib/zestrel/zestrel").canonicalize().ok()
}

fn old(program: &Path) -> PathBuf {
    program.with_extension("old")
}

/// Windows doesn't let anybody write to a running program, but it may be renamed.
fn replace(program: &Path, new: &Path) -> Result<()> {
    let folder = program.parent().context("the program has no folder")?;
    // On the same disk, so the last step can't stop halfway.
    let beside = tempfile::NamedTempFile::new_in(folder)?.into_temp_path();
    std::fs::copy(new, &beside)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&beside, std::fs::Permissions::from_mode(0o755))?;
    }
    let old = old(program);
    let _ = std::fs::remove_file(&old);
    std::fs::rename(program, &old)?;
    if let Err(error) = beside.persist(program) {
        std::fs::rename(&old, program)?;
        return Err(error.into());
    }
    if cfg!(unix) {
        let _ = std::fs::remove_file(&old);
    }
    Ok(())
}

#[cfg(windows)]
fn unpack(archive: &Path, folder: &Path) -> Result<PathBuf> {
    let mut archive = zip::ZipArchive::new(std::fs::File::open(archive)?)?;
    let name = archive
        .file_names()
        .flatten()
        .find(|name| name.ends_with("/zestrel.exe"));
    let name = name.context("the download holds no program")?.into_owned();
    let program = folder.join("zestrel.exe");
    std::io::copy(&mut archive.by_name(&name)?, &mut std::fs::File::create(&program)?)?;
    Ok(program)
}

#[cfg(target_os = "linux")]
use linux::unpack;

#[cfg(target_os = "linux")]
mod linux {
    use std::process::{Command, Stdio};

    use anyhow::ensure;
    use flate2::read::GzDecoder;

    use super::*;

    pub fn unpack(archive: &Path, folder: &Path) -> Result<PathBuf> {
        take(archive, "zestrel", folder)
    }

    fn take(archive: &Path, name: &str, folder: &Path) -> Result<PathBuf> {
        let mut archive = tar::Archive::new(GzDecoder::new(std::fs::File::open(archive)?));
        for entry in archive.entries()? {
            let mut entry = entry?;
            if entry.path()?.file_name().is_some_and(|found| found == name) {
                let target = folder.join(name);
                std::io::copy(&mut entry, &mut std::fs::File::create(&target)?)?;
                return Ok(target);
            }
        }
        anyhow::bail!("the download holds no {name}")
    }

    /// The new version's own installer knows best what belongs where.
    pub fn run_installer(archive: &Path, folder: &Path) -> Result<()> {
        let installer = take(archive, "installer.sh", folder)?;
        let done = Command::new("sh")
            .arg(installer)
            .arg("--file")
            .arg(archive)
            .arg("--update")
            .stdin(Stdio::null())
            .output()?;
        let errors = String::from_utf8_lossy(&done.stderr);
        ensure!(done.status.success(), "the installer failed: {errors}");
        Ok(())
    }
}

#[cfg(target_os = "macos")]
fn unpack(_: &Path, _: &Path) -> Result<PathBuf> {
    anyhow::bail!("there are no downloads for Macs yet")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn programs_are_replaced() {
        let folder = tempfile::tempdir().unwrap();
        let (program, new) = (folder.path().join("zestrel.exe"), folder.path().join("new"));
        std::fs::write(&program, "1").unwrap();
        for version in ["2", "3"] {
            std::fs::write(&new, version).unwrap();
            replace(&program, &new).unwrap();
            assert_eq!(std::fs::read_to_string(&program).unwrap(), version);
        }
        assert!(replace(&program, &folder.path().join("missing")).is_err());
        assert_eq!(std::fs::read_to_string(&program).unwrap(), "3");
    }
}
