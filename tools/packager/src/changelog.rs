//! Finds the notes of a version in `CHANGELOG.md`, and gives new ones their version.

use anyhow::{Context, Result, ensure};

const UNRELEASED: &str = "Unreleased";

/// What changed in a version. Sentences are put back on one line, because GitHub shows every line break.
pub fn notes(changelog: &str, version: &str) -> Result<String> {
    let start = format!("## [{version}]");
    let mut lines = changelog.lines();
    lines
        .find(|line| line.starts_with(&start))
        .with_context(|| format!("CHANGELOG.md has no section for {version}"))?;
    let mut notes = String::new();
    for line in lines.take_while(|line| !line.starts_with("## ") && !is_link(line)) {
        let text = line.trim();
        let continues = !text.is_empty() && !text.starts_with(['-', '#']);
        match continues && !notes.is_empty() && !notes.ends_with('\n') {
            true => notes.push(' '),
            false if notes.is_empty() => {}
            false => notes.push('\n'),
        }
        // Blank lines end what came before them.
        notes.push_str(if continues { text } else { line.trim_end() });
        if text.is_empty() || text.starts_with('#') {
            notes.push('\n');
        }
    }
    let notes = tidy(&notes);
    ensure!(
        notes.lines().any(|line| !line.is_empty() && !line.starts_with('#')),
        "CHANGELOG.md says nothing about {version}. Write down what changed first."
    );
    Ok(notes)
}

/// Turns the unreleased notes into those of a version.
pub fn release(changelog: &str, version: &str, date: &str) -> Result<String> {
    notes(changelog, UNRELEASED)?;
    ensure!(
        !changelog.contains(&format!("## [{version}]")),
        "CHANGELOG.md already has {version}"
    );
    let changelog = changelog.replace("\r\n", "\n");
    let link = changelog
        .lines()
        .find(|line| line.starts_with("[Unreleased]: "))
        .context("CHANGELOG.md has no link for what is unreleased")?;
    let (address, _) = link.split_once("...").context("that link compares nothing")?;
    let (address, old) = address.rsplit_once('/').context("that link compares nothing")?;
    let repository = address.trim_start_matches("[Unreleased]: ");
    let links = format!("[Unreleased]: {repository}/v{version}...HEAD\n[{version}]: {repository}/{old}...v{version}");
    let heading = format!("## [{UNRELEASED}]\n\n## [{version}] - {date}");
    Ok(changelog
        .replacen(link, &links, 1)
        .replacen(&format!("## [{UNRELEASED}]"), &heading, 1))
}

fn is_link(line: &str) -> bool {
    line.starts_with('[') && line.contains("]: ")
}

/// One blank line at most.
fn tidy(text: &str) -> String {
    let mut lines: Vec<&str> = text.trim().lines().collect();
    lines.dedup_by(|one, before| one.is_empty() && before.is_empty());
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHANGELOG: &str = "# Changelog\n\nAbout.\n\n## [Unreleased]\n\n### Added\n\n- One thing that\n  is long.\n- \
        Another.\n\n### Fixed\n\n- A bug.\n\n## [0.1.0] - 2026-12-30\n\nThe first\nrelease.\n\n### Added\n\n- All.\n\n\
        [Unreleased]: https://example.com/compare/v0.1.0...HEAD\n[0.1.0]: https://example.com/releases/tag/v0.1.0\n";

    #[test]
    fn notes_are_found() {
        let expected = "### Added\n\n- One thing that is long.\n- Another.\n\n### Fixed\n\n- A bug.";
        assert_eq!(notes(CHANGELOG, "Unreleased").unwrap(), expected);
        assert_eq!(notes(&CHANGELOG.replace('\n', "\r\n"), "Unreleased").unwrap(), expected);
        assert_eq!(
            notes(CHANGELOG, "0.1.0").unwrap(),
            "The first release.\n\n### Added\n\n- All."
        );
        assert!(notes(CHANGELOG, "0.1").is_err());
    }

    #[test]
    fn versions_need_notes() {
        let new = release(CHANGELOG, "0.2.0-beta.1", "2027-01-02").unwrap();
        assert!(
            new.contains("## [Unreleased]\n\n## [0.2.0-beta.1] - 2027-01-02\n\n### Added\n"),
            "{new}"
        );
        assert!(new.contains(
            "[Unreleased]: https://example.com/compare/v0.2.0-beta.1...HEAD\n\
             [0.2.0-beta.1]: https://example.com/compare/v0.1.0...v0.2.0-beta.1\n[0.1.0]: "
        ));
        assert_eq!(
            notes(&new, "0.2.0-beta.1").unwrap(),
            notes(CHANGELOG, "Unreleased").unwrap()
        );
        // Nothing was written since.
        assert!(release(&new, "0.2.0-beta.2", "2027-01-03").is_err());
        assert!(release(CHANGELOG, "0.1.0", "2027-01-03").is_err());
    }
}
