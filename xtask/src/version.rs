//! `cargo xtask set-version <version> <date>`: the version of the next release, set where it is
//! recorded: `[workspace.package]` (every crate inherits it), `Cargo.lock`, and the metainfo's
//! `<releases>`. The release pull request runs it (docs/releasing.md).

use std::fs;
use std::path::Path;
use std::process::Command;

use anyhow::{Context as _, Result, ensure};
use cargo_metadata::MetadataCommand;

const METAINFO: &str = "linux/dev.gargouille.Gargouille.metainfo.xml";

/// Sets `version` (`1.2.3`), released on `date` (`2026-12-31`).
pub fn set_version(version: &str, date: &str) -> Result<()> {
    ensure!(is_version(version), "not a version (major.minor.patch): {version}");
    ensure!(is_date(date), "not a date (YYYY-MM-DD): {date}");
    let metadata = MetadataCommand::new().no_deps().exec().context("cargo metadata")?;
    let root = metadata.workspace_root.as_std_path();
    // Checked before anything is written: a version already released changes nothing.
    let path = root.join(METAINFO);
    let text = fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
    let metainfo = add_release(&text, version, date)?;

    set_workspace_version(&root.join("Cargo.toml"), version)?;
    let status = Command::new(env!("CARGO"))
        .args(["update", "--workspace"])
        .current_dir(root)
        .status()?;
    ensure!(status.success(), "could not set the version in Cargo.lock");
    fs::write(&path, metainfo)?;
    println!("version {version}");
    Ok(())
}

/// Sets `version` in `[workspace.package]`.
pub fn set_workspace_version(manifest: &Path, version: &str) -> Result<()> {
    let text = fs::read_to_string(manifest)?;
    let (head, rest) = text
        .split_once("[workspace.package]")
        .context("no [workspace.package]")?;
    let (line, _) = rest.split_once("version = ").context("no workspace version")?;
    let after = &rest[line.len()..];
    let end = after.find('\n').context("no end of line")?;
    let updated = format!(
        "{head}[workspace.package]{line}version = \"{version}\"{}",
        &after[end..]
    );
    fs::write(manifest, updated)?;
    Ok(())
}

/// The metainfo with `version` first in `<releases>` (newest first, as the spec wants).
fn add_release(metainfo: &str, version: &str, date: &str) -> Result<String> {
    ensure!(
        !metainfo.contains(&format!("<release version=\"{version}\"")),
        "{METAINFO} already lists {version}"
    );
    let (head, rest) = metainfo.split_once("<releases>\n").context("no <releases>")?;
    let indent: String = rest.chars().take_while(|c| *c == ' ').collect();
    Ok(format!(
        "{head}<releases>\n{indent}<release version=\"{version}\" date=\"{date}\"/>\n{rest}"
    ))
}

fn is_version(text: &str) -> bool {
    let parts: Vec<&str> = text.split('.').collect();
    parts.len() == 3 && parts.iter().all(|part| is_number(part))
}

fn is_date(text: &str) -> bool {
    let parts: Vec<&str> = text.split('-').collect();
    matches!(parts.as_slice(), [year, month, day]
        if year.len() == 4 && month.len() == 2 && day.len() == 2
            && parts.iter().all(|part| is_number(part)))
}

fn is_number(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_workspace_version_changes() {
        let dir = std::env::temp_dir().join(format!("xtask-version-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let manifest = dir.join("Cargo.toml");
        fs::write(
            &manifest,
            "[workspace]\nmembers = []\n\n[workspace.package]\nversion = \"0.0.0\"\nedition = \"2024\"\n\n[dependencies]\nfoo = { version = \"1\" }\n",
        )
        .unwrap();
        set_workspace_version(&manifest, "0.0.2").unwrap();
        let text = fs::read_to_string(&manifest).unwrap();
        fs::remove_dir_all(&dir).unwrap();
        assert!(
            text.contains("[workspace.package]\nversion = \"0.0.2\"\nedition"),
            "{text}"
        );
        assert!(text.contains("foo = { version = \"1\" }"), "{text}");
    }

    #[test]
    fn the_new_release_comes_first() {
        let metainfo = "<component>\n  <releases>\n    <release version=\"0.1.0\" date=\"2026-12-02\"/>\n  </releases>\n</component>\n";
        assert_eq!(
            add_release(metainfo, "0.2.0", "2026-12-31").unwrap(),
            "<component>\n  <releases>\n    <release version=\"0.2.0\" date=\"2026-12-31\"/>\n    <release version=\"0.1.0\" date=\"2026-12-02\"/>\n  </releases>\n</component>\n"
        );
    }

    #[test]
    fn a_release_is_listed_once() {
        let metainfo = "<releases>\n  <release version=\"0.1.0\" date=\"2026-12-02\"/>\n</releases>\n";
        assert!(add_release(metainfo, "0.1.0", "2026-12-03").is_err());
    }

    #[test]
    fn versions_and_dates_are_checked() {
        assert!(is_version("0.1.0"));
        assert!(is_version("10.20.30"));
        assert!(!is_version("v0.1.0"));
        assert!(!is_version("0.1"));
        assert!(!is_version("0.1.0-rc.1"));
        assert!(is_date("2026-12-02"));
        assert!(!is_date("2026-12-2"));
        assert!(!is_date("02-12-2026"));
    }
}
