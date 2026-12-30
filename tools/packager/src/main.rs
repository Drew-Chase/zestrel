//! Builds the installers and signs releases. The `justfile` runs it.

mod archive;
mod changelog;
mod checksums;
mod files;
mod icon;
mod licenses;
mod linux;
mod project;
mod signing;
mod windows;

use std::fs;
use std::path::Path;

use anyhow::{Context, Result, bail};

use project::Project;

const HELP: &str = "packager package | msi FILE | icon | sign FOLDER PUBLIC_KEY | new-key PUBLIC PRIVATE | check-tag TAG | \
                    set-version VERSION | release-changelog VERSION | notes VERSION";

fn main() -> Result<()> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
    let project = Project::load()?;
    match arguments.as_slice() {
        ["package"] => package(&project, &project.root.join("dist")),
        ["msi", out] => windows::msi(&project, &std::path::absolute(out)?),
        ["icon"] => icon::write_ico(&project.icon(), &project.root.join("apps/desktop/assets/icon.ico")),
        ["sign", folder, public] => {
            checksums::write(Path::new(folder))?;
            signing::sign(Path::new(folder), Path::new(public))
        }
        ["new-key", public, private] => signing::new_key(Path::new(public), Path::new(private)),
        ["check-tag", tag] => {
            project.check_tag(tag)?;
            changelog::notes(&project.changelog()?, &project.version).map(drop)
        }
        ["release-changelog", version] => {
            let date = jiff::ZonedDateTime::now().date().to_string();
            let changelog = changelog::release(&project.changelog()?, version, &date)?;
            Ok(fs::write(project.root.join("CHANGELOG.md"), changelog)?)
        }
        ["notes", version] => {
            println!(
                "{}",
                changelog::notes(&project.changelog()?, version.trim_start_matches('v'))?
            );
            Ok(())
        }
        ["set-version", version] => set_version(&project, version),
        _ => bail!("{HELP}"),
    }
}

fn package(project: &Project, out: &Path) -> Result<()> {
    files::empty_directory(out)?;
    files::create_directory(&project.staging())?;
    let licenses = project.staging().join("THIRD-PARTY-LICENSES.txt");
    licenses::write(project, &licenses)?;
    match std::env::consts::OS {
        "windows" => windows::package(project, &licenses, out),
        "linux" => linux::package(project, &licenses, out),
        other => bail!("there are no packages for {other} yet"),
    }
}

fn set_version(project: &Project, version: &str) -> Result<()> {
    zestrel_update::Version::parse(version).with_context(|| format!("{version} is not a version like 1.2.3"))?;
    let path = project.root.join("Cargo.toml");
    let manifest = project::with_version(&fs::read_to_string(&path)?, version).context("Cargo.toml has no version")?;
    fs::write(path, manifest)?;
    Ok(())
}
