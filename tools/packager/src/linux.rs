use std::path::Path;

use anyhow::Result;

use crate::archive::{self, Entry};
use crate::files;
use crate::project::Project;

/// Builds the archive that runs from anywhere and that `installer.sh` installs from.
pub fn package(project: &Project, licenses: &Path, out: &Path) -> Result<()> {
    let program = project.program("zestrel")?;
    let staged = project.staging().join("linux");
    let (icon, installer) = (staged.join("zestrel.svg"), project.root.join("installer.sh"));
    files::copy(&project.icon(), &icon)?;
    let fonts = project.fonts();
    let mut entries = vec![
        Entry::program(&program),
        Entry::program(&installer),
        Entry::file(&icon),
        Entry::file(licenses),
    ];
    entries.extend(fonts.iter().map(|font| Entry::file(font)));
    let folder = format!("zestrel-v{}", project.version);
    archive::tar_gz(&out.join(project.file_name("portable.tar.gz")), &folder, &entries)?;
    files::copy(&installer, &out.join("installer.sh"))
}
