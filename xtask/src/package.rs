//! `cargo xtask package`: the app's package for this OS, built with cargo-packager
//! (docs/packaging.md).

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context as _, Result, bail, ensure};
use cargo_metadata::{Metadata, MetadataCommand};

const PACKAGER_REPOSITORY: &str = "https://github.com/crabnebula-dev/cargo-packager";

/// What to build: a cargo profile and the app's features; where, and signed with what.
#[derive(Debug, Clone, Default)]
pub struct Build {
    /// `--profile`; `dev` when absent.
    pub profile: Option<String>,
    /// `--features` of the `gargouille` crate.
    pub features: Option<String>,
    /// `--formats` of cargo-packager: `app` on macOS (`app,dmg` for a release), `nsis` on
    /// Windows when absent.
    pub formats: Option<String>,
    /// The workspace to build; the current one when absent.
    pub workspace: Option<PathBuf>,
    /// The target directory; the workspace's when absent.
    pub target_dir: Option<PathBuf>,
    /// A minisign private key without password: cargo-packager signs the packages with it.
    /// Without one, the `CARGO_PACKAGER_SIGN_PRIVATE_KEY…` variables are used, if set.
    pub signing_key: Option<PathBuf>,
}

impl Build {
    /// Reads `--profile <name>`, `--features <list>` and `--formats <list>`.
    pub fn parse(args: &[&str]) -> Result<Self> {
        let mut build = Self::default();
        let mut args = args.iter();
        while let Some(arg) = args.next() {
            let value = args.next().with_context(|| format!("{arg} needs a value"));
            match *arg {
                "--profile" => build.profile = Some((*value?).to_owned()),
                "--features" => build.features = Some((*value?).to_owned()),
                "--formats" => build.formats = Some((*value?).to_owned()),
                other => bail!("unknown argument {other}: expected --profile, --features or --formats"),
            }
        }
        Ok(build)
    }

    /// A cargo command in the workspace and target directory to build.
    fn cargo(&self) -> Command {
        let mut cargo = Command::new(env!("CARGO"));
        if let Some(workspace) = &self.workspace {
            cargo.current_dir(workspace);
        }
        if let Some(target_dir) = &self.target_dir {
            cargo.env("CARGO_TARGET_DIR", target_dir);
        }
        cargo
    }

    fn profile(&self) -> &str {
        self.profile.as_deref().unwrap_or("dev")
    }

    /// The directory under `target/` cargo writes this profile's binaries to.
    pub fn output_dir(&self) -> &str {
        match self.profile() {
            "dev" | "test" => "debug",
            "release" | "bench" => "release",
            custom => custom,
        }
    }
}

/// The package built for this OS.
#[derive(Debug)]
pub enum Package {
    /// macOS: the `.app` bundle.
    MacApp(PathBuf),
    /// Windows: the NSIS installer.
    WindowsInstaller(PathBuf),
}

/// Builds the app and packages it for this OS; returns the package. Signing keys in the
/// environment (`CARGO_PACKAGER_SIGN_PRIVATE_KEY…`) make cargo-packager sign the outputs.
pub fn package(build: &Build) -> Result<Package> {
    let format = if cfg!(target_os = "macos") {
        "app"
    } else if cfg!(windows) {
        "nsis"
    } else {
        bail!("Linux ships as an RPM (docs/packaging.md)");
    };
    let format = build.formats.as_deref().unwrap_or(format);
    let mut metadata = MetadataCommand::new();
    if let Some(workspace) = &build.workspace {
        metadata.current_dir(workspace);
    }
    if let Some(target_dir) = &build.target_dir {
        metadata.env("CARGO_TARGET_DIR", target_dir);
    }
    let metadata = metadata.exec().context("cargo metadata")?;
    install_packager(&metadata)?;

    let mut cargo = build.cargo();
    cargo
        .args(["build", "--package", "gargouille", "--bin", "gargouille", "--locked"])
        .args(["--profile", build.profile()]);
    if let Some(features) = &build.features {
        cargo.args(["--features", features]);
    }
    ensure!(
        cargo.status().context("running cargo build")?.success(),
        "cargo build failed"
    );

    let target = metadata.target_directory.as_std_path();
    let out = target.join("packages").join(build.output_dir());
    if out.exists() {
        std::fs::remove_dir_all(&out)?;
    }
    let mut packager = build.cargo();
    packager
        .args(["packager", "--packages", "gargouille", "--formats", format])
        .arg("--binaries-dir")
        .arg(target.join(build.output_dir()))
        .arg("--out-dir")
        .arg(&out);
    if let Some(key) = &build.signing_key {
        packager
            .env("CARGO_PACKAGER_SIGN_PRIVATE_KEY", key)
            .env("CARGO_PACKAGER_SIGN_PRIVATE_KEY_PASSWORD", "");
    }
    let status = packager.status().context("running cargo packager")?;
    ensure!(status.success(), "cargo packager failed");

    let package = if cfg!(target_os = "macos") {
        Package::MacApp(find(&out, |path| {
            path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("app"))
        })?)
    } else {
        Package::WindowsInstaller(find(&out, |path| {
            path.file_name()
                .is_some_and(|name| name.to_string_lossy().to_lowercase().ends_with("-setup.exe"))
        })?)
    };
    println!("packaged {package:?}");
    Ok(package)
}

/// Installs the cargo-packager CLI from the revision the updater library is pinned to, unless
/// it is already installed: packages must be signed by the same code that verifies them. The
/// signing key's variables are kept from the build: its build scripts are not ours.
pub(crate) fn install_packager(metadata: &Metadata) -> Result<()> {
    let source = metadata
        .packages
        .iter()
        .find(|package| package.name.as_str() == "cargo-packager-updater")
        .and_then(|package| package.source.as_ref())
        .context("cargo-packager-updater is not a dependency")?
        .to_string();
    let rev = revision(&source).with_context(|| format!("no revision in {source}"))?;

    let installed = Command::new(env!("CARGO")).args(["install", "--list"]).output()?;
    if String::from_utf8_lossy(&installed.stdout).contains(&format!("?rev={rev}")) {
        return Ok(());
    }
    let status = Command::new(env!("CARGO"))
        .args([
            "install",
            "cargo-packager",
            "--locked",
            "--git",
            PACKAGER_REPOSITORY,
            "--rev",
            rev,
        ])
        // Its warnings are not ours to fix: CI denies warnings for our code
        // (`CARGO_BUILD_WARNINGS=deny` from the toolchain action).
        .env("CARGO_BUILD_WARNINGS", "allow")
        .env_remove("CARGO_PACKAGER_SIGN_PRIVATE_KEY")
        .env_remove("CARGO_PACKAGER_SIGN_PRIVATE_KEY_PASSWORD")
        .status()
        .context("running cargo install")?;
    ensure!(status.success(), "could not install cargo-packager {rev}");
    Ok(())
}

/// `rev` of a git source: `git+https://…?rev=<rev>#<commit>`.
fn revision(source: &str) -> Option<&str> {
    let (_, query) = source.split_once("?rev=")?;
    Some(query.split(['#', '&']).next().unwrap_or(query))
}

fn find(dir: &Path, matches: impl Fn(&Path) -> bool) -> Result<PathBuf> {
    std::fs::read_dir(dir)?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .find(|path| matches(path))
        .with_context(|| format!("no package in {}", dir.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_revision_comes_from_the_git_source() {
        let source = "git+https://github.com/crabnebula-dev/cargo-packager?rev=a028a9e#a028a9e9d38d";
        assert_eq!(revision(source), Some("a028a9e"));
        assert_eq!(revision("registry+https://github.com/rust-lang/crates.io-index"), None);
    }

    #[test]
    fn profiles_map_to_their_target_directory() {
        let dir = |profile: Option<&str>| {
            Build {
                profile: profile.map(str::to_owned),
                ..Build::default()
            }
            .output_dir()
            .to_owned()
        };
        assert_eq!(dir(None), "debug");
        assert_eq!(dir(Some("release")), "release");
        assert_eq!(dir(Some("ci")), "ci");
    }

    #[test]
    fn arguments_are_parsed_and_unknown_ones_refused() {
        let build = Build::parse(&["--profile", "ci", "--features", "e2e-key", "--formats", "app,dmg"]).unwrap();
        assert_eq!(build.profile.as_deref(), Some("ci"));
        assert_eq!(build.features.as_deref(), Some("e2e-key"));
        assert_eq!(build.formats.as_deref(), Some("app,dmg"));
        assert!(Build::parse(&["--release"]).is_err());
        assert!(Build::parse(&["--profile"]).is_err());
    }
}
