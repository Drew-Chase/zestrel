//! Lets the API and the relay go live by being uploaded. Supervisor starts them again whenever they exit, so a running
//! program only has to stop once a complete new version lies in its place.

mod relay_pass;

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use sha2::{Digest, Sha256};

pub use relay_pass::RelayPasses;

const CHECK_EVERY: Duration = Duration::from_secs(5);

/// Knows which version is running, by the checksum uploaded beside the program.
pub struct Upload {
    program: PathBuf,
    running: Option<String>,
}

impl Upload {
    /// Call it early: Linux forgets where a program was started from once its file is replaced.
    pub fn of_this_program() -> Option<Self> {
        Some(Self::of(std::env::current_exe().ok()?))
    }

    fn of(program: PathBuf) -> Self {
        let running = checksum_of(&program);
        Self { program, running }
    }

    /// Returns once a different, completely uploaded version has replaced the program. Never returns for programs
    /// without a checksum beside them, such as development builds.
    pub async fn replaced(self) {
        loop {
            tokio::time::sleep(CHECK_EVERY).await;
            if self.is_replaced() {
                tracing::info!("a new version was uploaded, stopping to let it start");
                return;
            }
        }
    }

    /// The checksum is uploaded last, but it is still compared with the file, so a damaged upload changes nothing.
    fn is_replaced(&self) -> bool {
        let Some(uploaded) = read_checksum(&self.program) else {
            return false;
        };
        self.running.as_ref() != Some(&uploaded) && checksum_of(&self.program).as_ref() == Some(&uploaded)
    }
}

fn read_checksum(program: &Path) -> Option<String> {
    let mut path = program.as_os_str().to_owned();
    path.push(".sha256");
    Some(fs::read_to_string(path).ok()?.trim().to_owned())
}

fn checksum_of(program: &Path) -> Option<String> {
    let digest = Sha256::digest(fs::read(program).ok()?);
    Some(digest.iter().map(|byte| format!("{byte:02x}")).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn upload(folder: &Path, content: &str, checksum_for: &str) -> PathBuf {
        let program = folder.join("program");
        fs::write(&program, content).unwrap();
        let digest = Sha256::digest(checksum_for);
        let checksum: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
        fs::write(folder.join("program.sha256"), checksum + "\n").unwrap();
        program
    }

    #[test]
    fn notices_a_new_version() {
        let folder = tempfile::tempdir().unwrap();
        let running = Upload::of(upload(folder.path(), "old", "old"));
        assert!(!running.is_replaced());
        upload(folder.path(), "new", "new");
        assert!(running.is_replaced());
    }

    #[test]
    fn ignores_half_an_upload() {
        let folder = tempfile::tempdir().unwrap();
        let running = Upload::of(upload(folder.path(), "old", "old"));
        upload(folder.path(), "new", "old");
        assert!(!running.is_replaced(), "the new checksum has not arrived");
        upload(folder.path(), "ne", "new");
        assert!(!running.is_replaced(), "the program is incomplete");
    }

    #[test]
    fn leaves_development_builds_alone() {
        let folder = tempfile::tempdir().unwrap();
        let program = folder.path().join("program");
        fs::write(&program, "old").unwrap();
        let running = Upload::of(program.clone());
        fs::write(&program, "new").unwrap();
        assert!(!running.is_replaced());
    }

    #[tokio::test(start_paused = true)]
    async fn waits_until_replaced() {
        let folder = tempfile::tempdir().unwrap();
        let running = Upload::of(upload(folder.path(), "old", "old"));
        let waiting = tokio::spawn(running.replaced());
        tokio::time::sleep(CHECK_EVERY * 3).await;
        assert!(!waiting.is_finished());
        upload(folder.path(), "new", "new");
        waiting.await.unwrap();
    }
}
