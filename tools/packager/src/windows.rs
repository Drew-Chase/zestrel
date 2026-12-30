use std::env;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::Result;

use crate::archive::{self, Entry};
use crate::files;
use crate::project::Project;

/// Builds the portable program and both installers.
pub fn package(project: &Project, licenses: &Path, out: &Path) -> Result<()> {
    let program = project.program("zestrel")?;
    let fonts = project.fonts();
    let mut entries = vec![Entry::program(&program), Entry::file(licenses)];
    entries.extend(fonts.iter().map(|font| Entry::file(font)));
    let folder = format!("zestrel-v{}", project.version);
    archive::zip(&out.join(project.file_name("portable.zip")), &folder, &entries)?;

    let staged = staged(project);
    files::empty_directory(&staged)?;
    files::copy_into(
        &[
            program,
            project.program("zestrel_service")?,
            project.program("zestrel_host")?,
            licenses.to_owned(),
        ],
        &staged,
    )?;
    files::copy_into(&fonts, &staged)?;
    files::copy_into(&[project.root.join("apps/desktop/assets/icon.ico")], &staged)?;
    nsis(project, &staged, &out.join(project.file_name("setup.exe")))?;
    // Not every developer has WiX. The release does.
    if env::var_os("SKIP_MSI").is_some() {
        return Ok(());
    }
    msi(project, &out.join(project.file_name("setup.msi")))
}

fn staged(project: &Project) -> PathBuf {
    project.staging().join("windows")
}

fn nsis(project: &Project, staged: &Path, out: &Path) -> Result<()> {
    let define = |name: &str, value: OsString| {
        let mut argument = OsString::from(format!("/D{name}="));
        argument.push(value);
        argument
    };
    files::run(
        Command::new(makensis())
            .args(["/V2", "/WX"])
            .arg(define("VERSION", project.version.as_str().into()))
            .arg(define("NUMERIC_VERSION", project.numeric_version().into()))
            .arg(define("SOURCE", staged.into()))
            .arg(define("OUT", out.into()))
            .arg(project.root.join("packaging/windows/installer.nsi")),
    )
}

/// Needs what `package` left behind. Every call makes a different product, as far as Windows is concerned.
pub fn msi(project: &Project, out: &Path) -> Result<()> {
    let mut source = OsString::from("Source=");
    source.push(staged(project));
    files::run(
        Command::new("wix")
            .args(["build", "-arch", "x64", "-pdbtype", "none", "-d"])
            .arg(format!("Version={}", project.numeric_version()))
            .arg("-d")
            .arg(source)
            .arg("-out")
            .arg(out)
            .arg(project.root.join("packaging/windows/installer.wxs")),
    )
}

fn makensis() -> PathBuf {
    env::var_os("ProgramFiles(x86)")
        .map(|folder| PathBuf::from(folder).join("NSIS/makensis.exe"))
        .filter(|path| path.is_file())
        .unwrap_or_else(|| PathBuf::from("makensis"))
}
