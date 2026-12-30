use std::path::PathBuf;
use std::process::Command;
use std::sync::mpsc::{Sender, channel};

use anyhow::{Context, Result, ensure};
use zestrel_update::service::{Installer, installed_as};
use zestrel_update::{Source, current_version};

use crate::service::Event;
use crate::{service, sessions};

/// Which sessions had the app running when an update began.
const INTERRUPTED: &str = "sessions";

/// Beside the program, because only admins can change anything there. Anywhere else, somebody could exchange the
/// installer between checking and running it.
pub fn folder() -> Result<PathBuf> {
    let folder = service::home()?.join("update");
    std::fs::create_dir_all(&folder)?;
    Ok(folder)
}

/// Looks for a newer version and installs it. Only comes back if that didn't work, or there is none.
pub fn run(events: &Sender<Event>) -> Result<()> {
    let folder = folder()?;
    let installer = installed_as(&std::env::current_exe()?).context("no installer put this service here")?;
    let source = Source::official().context("this version has no key for updates")?;
    let Some(release) = source.newer_than(&current_version())? else {
        tracing::info!("this is the newest version");
        return Ok(());
    };
    forget_downloads(&folder);
    tracing::info!("installing version {}", release.version);
    let download = source.download(&release, &installer.file_name(&release.version), &folder)?;
    let (done, is_done) = channel();
    events.send(Event::Installing(done))?;
    is_done.recv()?;
    let open = sessions::end_all()?;
    let list: Vec<_> = open.iter().map(u32::to_string).collect();
    std::fs::write(folder.join(INTERRUPTED), list.join("\n"))?;
    let mut command = match installer {
        Installer::Setup => {
            let mut command = Command::new(&download.path);
            command.arg("/S");
            command
        }
        Installer::Msi => {
            let mut command = Command::new("msiexec.exe");
            command.arg("/i").arg(&download.path).args(["/qn", "/norestart"]);
            command
        }
    };
    // It goes on when it stops this service.
    let status = command.status()?;
    ensure!(status.success(), "the installer failed: {status}");
    Ok(())
}

/// Reads and forgets who has to get the app back.
pub fn take_interrupted() -> Vec<u32> {
    let Ok(folder) = folder() else { return Vec::new() };
    forget_downloads(&folder);
    let path = folder.join(INTERRUPTED);
    let list = std::fs::read_to_string(&path).unwrap_or_default();
    let _ = std::fs::remove_file(path);
    list.lines().filter_map(|line| line.parse().ok()).collect()
}

fn forget_downloads(folder: &std::path::Path) {
    let files = std::fs::read_dir(folder).into_iter().flatten().flatten();
    for file in files.filter(|file| file.file_name().to_string_lossy().starts_with("zestrel-v")) {
        // The installer that is still finishing can't be removed. The next start does it.
        let _ = std::fs::remove_file(file.path());
    }
}
