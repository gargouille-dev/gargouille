//! `cargo xtask release …`: the steps of the release workflow (`.github/workflows/release.yml`,
//! docs/releasing.md) that check, sign and describe a release's files.
//!
//! Every command checks that `--tag`, when given, is `v` and the workspace's version.

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context as _, Result, bail, ensure};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use cargo_metadata::MetadataCommand;
use serde_json::{Map, Value, json};

use crate::package::{Package, install_packager};
use crate::update_e2e::install;

/// The release key, committed: the one the app trusts (`gargouille-update`).
const RELEASE_KEY: &str = "crates/update/keys/release.pub";
/// The updater's manifest, a release asset: the app reads the latest release's.
const MANIFEST: &str = "latest.json";
/// The update packages a release must have, by the end of their file name: the updater's
/// platform (`<os>-<arch>`) and format.
const UPDATE_PACKAGES: [(&str, &str, &str); 2] = [
    ("_aarch64.app.tar.gz", "macos-aarch64", "app"),
    ("_x64-setup.exe", "windows-x86_64", "nsis"),
];

/// Runs `cargo xtask release <command> …`.
pub fn release(args: &[&str]) -> Result<()> {
    let (command, args) = args.split_first().context(USAGE)?;
    let options = Options::parse(args)?;
    if *command == "install-packager" {
        ensure!(options.positional.is_empty(), "{USAGE}");
        let metadata = MetadataCommand::new().exec().context("cargo metadata")?;
        return install_packager(&metadata);
    }
    let workspace = Workspace::read(options.tag.as_deref())?;
    let [path] = options.positional.as_slice() else {
        bail!("{USAGE}");
    };
    match *command {
        "check-package" => check_package(&workspace, Path::new(path), &options),
        "sign" => sign(&workspace, Path::new(path)),
        "verify" => verify(&workspace, Path::new(path), &options),
        "manifest" => write_manifest(&workspace, Path::new(path), &options),
        other => bail!("unknown release command {other}\n{USAGE}"),
    }
}

const USAGE: &str = "usage: cargo xtask release <command>
  install-packager
  check-package <package> --key-id <id> [--tag <tag>]
  sign <dir> [--tag <tag>]
  verify <dir> --key <public key> --key-id <id> [--tag <tag>]
  manifest <dir> [--notes <file>] [--repository <owner/name>] [--tag <tag>]";

/// The options of a release command, and its positional arguments.
#[derive(Debug, Default, PartialEq, Eq)]
struct Options {
    positional: Vec<String>,
    tag: Option<String>,
    key: Option<PathBuf>,
    key_id: Option<String>,
    notes: Option<PathBuf>,
    repository: Option<String>,
}

impl Options {
    fn parse(args: &[&str]) -> Result<Self> {
        let mut options = Self::default();
        let mut args = args.iter();
        while let Some(arg) = args.next() {
            if !arg.starts_with("--") {
                options.positional.push((*arg).to_owned());
                continue;
            }
            let value = (*args.next().with_context(|| format!("{arg} needs a value"))?).to_owned();
            match *arg {
                "--tag" => options.tag = Some(value),
                "--key" => options.key = Some(value.into()),
                "--key-id" => options.key_id = Some(value),
                "--notes" => options.notes = Some(value.into()),
                "--repository" => options.repository = Some(value),
                other => bail!("unknown option {other}\n{USAGE}"),
            }
        }
        Ok(options)
    }

    fn key_id(&self) -> Result<&str> {
        self.key_id.as_deref().context("--key-id is required")
    }
}

/// What a release is made from: the workspace's version and repository.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Workspace {
    root: PathBuf,
    target: PathBuf,
    version: String,
    /// `https://github.com/<owner>/<name>`.
    repository: String,
}

impl Workspace {
    fn read(tag: Option<&str>) -> Result<Self> {
        let metadata = MetadataCommand::new().no_deps().exec().context("cargo metadata")?;
        let app = metadata
            .workspace_packages()
            .into_iter()
            .find(|package| package.name.as_str() == "gargouille")
            .context("no gargouille package")?;
        let workspace = Self {
            root: metadata.workspace_root.clone().into_std_path_buf(),
            target: metadata.target_directory.clone().into_std_path_buf(),
            version: app.version.to_string(),
            repository: app.repository.clone().context("no repository in Cargo.toml")?,
        };
        if let Some(tag) = tag {
            workspace.check_tag(tag)?;
        }
        Ok(workspace)
    }

    fn tag(&self) -> String {
        format!("v{}", self.version)
    }

    fn check_tag(&self, tag: &str) -> Result<()> {
        ensure!(
            tag == self.tag(),
            "the tag {tag} is not the workspace's version {} (Cargo.toml)",
            self.version
        );
        Ok(())
    }

    /// Where the app looks for updates: the latest release's manifest.
    fn endpoint(&self) -> String {
        format!("{}/releases/latest/download/{MANIFEST}", self.repository)
    }

    /// Where this release's file `name` is downloaded from.
    fn download_url(&self, name: &str) -> String {
        format!("{}/releases/download/{}/{name}", self.repository, self.tag())
    }
}

/// Installs the package (macOS: the `.app` from its update tarball; Windows: the NSIS installer,
/// silently) and checks what the installed app says: its version, the release key `key_id`, the
/// update endpoint of this repository's releases, and the updater compiled in.
fn check_package(workspace: &Workspace, package: &Path, options: &Options) -> Result<()> {
    let key_id = options.key_id()?;
    check_key_file(&workspace.root.join(RELEASE_KEY), key_id)?;
    let name = file_name(package)?;
    let work = workspace.target.join("release-check");
    if work.exists() {
        fs::remove_dir_all(&work)?;
    }
    fs::create_dir_all(&work)?;
    let (app, installation) = if name.ends_with(".app.tar.gz") {
        let status = Command::new("tar")
            .arg("-xzf")
            .arg(package)
            .arg("-C")
            .arg(&work)
            .status()
            .context("running tar")?;
        ensure!(status.success(), "could not extract {name}");
        let bundle = fs::read_dir(&work)?
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .find(|path| path.extension().is_some_and(|ext| ext == "app"))
            .with_context(|| format!("no .app in {name}"))?;
        (install(&Package::MacApp(bundle), &work.join("installed"))?, "MacApp")
    } else if name.ends_with("-setup.exe") {
        let setup = Package::WindowsInstaller(package.to_owned());
        (install(&setup, &work.join("installed"))?, "WindowsInstaller")
    } else {
        bail!("{name}: not a package the app updates itself from");
    };

    let output = |args: &[&str]| -> Result<String> {
        let output = Command::new(&app)
            .args(args)
            .output()
            .with_context(|| format!("running {}", app.display()))?;
        ensure!(
            output.status.success(),
            "`gargouille {}` failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr)
        );
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    };
    let version = output(&["--version"])?;
    let expected = format!("gargouille {}", workspace.version);
    ensure!(
        version.trim() == expected,
        "{name}: `--version` printed {version:?}, expected {expected:?}"
    );
    check_update_info(
        &output(&["update", "--info"])?,
        key_id,
        &workspace.endpoint(),
        installation,
    )
    .with_context(|| format!("{name}: `update --info`"))?;
    println!("ok {name}: {expected}, key {key_id}, endpoint {}", workspace.endpoint());
    Ok(())
}

/// `gargouille update --info` names the release key, the release endpoint, the installation
/// (one that updates itself: an unrecognised layout is `Other`, never updated), and the updater on.
fn check_update_info(info: &str, key_id: &str, endpoint: &str, installation: &str) -> Result<()> {
    for line in [
        format!("key {key_id}"),
        format!("endpoint {endpoint}"),
        format!("install {installation}"),
        "updater on".to_owned(),
    ] {
        ensure!(info.lines().any(|l| l == line), "printed {info:?}, expected {line:?}");
    }
    Ok(())
}

/// The key variable cargo-packager reads.
const SIGNING_KEY: &str = "CARGO_PACKAGER_SIGN_PRIVATE_KEY";

/// Signs every file of `dir` with cargo-packager's CLI (the key in `CARGO_PACKAGER_SIGN_PRIVATE_KEY`
/// and its password), the signature naming the release's version. The CLI is run directly, not
/// through cargo: nothing is built while the key is in the environment.
fn sign(workspace: &Workspace, dir: &Path) -> Result<()> {
    let files = release_files(dir)?;
    ensure!(!files.is_empty(), "nothing to sign in {}", dir.display());
    #[expect(
        clippy::disallowed_methods,
        reason = "cargo-packager's own variable, passed on to it trimmed, not a configuration of ours"
    )]
    let key = std::env::var(SIGNING_KEY)
        .ok()
        .map(|key| signing_key(&key, Path::new(&key).is_file()).to_owned());
    for file in files {
        let mut packager = Command::new("cargo-packager");
        packager.args(["packager", "signer", "sign", "--app-version", &workspace.version]);
        if let Some(key) = &key {
            packager.env(SIGNING_KEY, key);
        }
        let status = packager
            .arg(&file)
            .status()
            .context("running cargo packager signer sign")?;
        ensure!(status.success(), "could not sign {}", file.display());
    }
    Ok(())
}

/// The signing key as cargo-packager must get it: a path as it is, an inline key without the
/// whitespace a pasted secret often ends with (cargo-packager cannot decode it otherwise).
fn signing_key(value: &str, is_file: bool) -> &str {
    if is_file { value } else { value.trim() }
}

/// Every file of `dir` has a signature by `--key`, whose key id is `--key-id`, naming the
/// release's version; there is no other signature.
fn verify(workspace: &Workspace, dir: &Path, options: &Options) -> Result<()> {
    let key_file = options.key.as_deref().context("--key is required")?;
    let key_id = options.key_id()?;
    let key = check_key_file(key_file, key_id)?;
    let files = release_files(dir)?;
    ensure!(!files.is_empty(), "no files in {}", dir.display());
    for file in &files {
        let name = file_name(file)?;
        let signature = fs::read_to_string(append(file, ".sig")).with_context(|| format!("{name} has no signature"))?;
        let data = fs::read(file)?;
        verify_signature(&data, &signature, &key, &workspace.version)
            .with_context(|| format!("{name}: its signature"))?;
        println!("ok {name}: signed by {key_id} as version {}", workspace.version);
    }
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if let Some(signed) = file_name(&path)?.strip_suffix(".sig") {
            ensure!(
                files
                    .iter()
                    .any(|file| file_name(file).is_ok_and(|name| name == signed)),
                "{} signs no file of the release",
                path.display()
            );
        }
    }
    Ok(())
}

/// Writes `dir/latest.json`, the updater's manifest, from the update packages of `dir` and their
/// signatures. With `--repository`, that repository must be the workspace's: the app only looks
/// for updates there.
fn write_manifest(workspace: &Workspace, dir: &Path, options: &Options) -> Result<()> {
    if let Some(repository) = &options.repository {
        let expected = format!("https://github.com/{repository}");
        ensure!(
            expected == workspace.repository,
            "the release is in {expected}, but the app looks for updates at {}",
            workspace.endpoint()
        );
    }
    let notes = options
        .notes
        .as_deref()
        .map(fs::read_to_string)
        .transpose()
        .context("reading the notes")?;
    let mut packages = Vec::new();
    for file in release_files(dir)? {
        let signature = fs::read_to_string(append(&file, ".sig"))
            .with_context(|| format!("{} has no signature", file.display()))?;
        packages.push((file_name(&file)?.to_owned(), signature.trim().to_owned()));
    }
    let manifest = manifest(workspace, &packages, notes.as_deref())?;
    let path = dir.join(MANIFEST);
    fs::write(&path, serde_json::to_string_pretty(&manifest)? + "\n")?;
    println!(
        "wrote {} for {}, read at {}",
        path.display(),
        workspace.tag(),
        workspace.endpoint()
    );
    Ok(())
}

/// The manifest cargo-packager's updater reads (its "static" form): one entry per update
/// package, each with its download URL in this release and its signature.
fn manifest(workspace: &Workspace, packages: &[(String, String)], notes: Option<&str>) -> Result<Value> {
    let mut platforms = Map::new();
    for (suffix, platform, format) in UPDATE_PACKAGES {
        let mut found = packages.iter().filter(|(name, _)| name.ends_with(suffix));
        let (name, signature) = found
            .next()
            .with_context(|| format!("no update package for {platform} (`*{suffix}`)"))?;
        ensure!(found.next().is_none(), "two update packages for {platform}");
        platforms.insert(
            platform.to_owned(),
            json!({
                "url": workspace.download_url(name),
                "signature": signature,
                "format": format,
            }),
        );
    }
    let mut manifest = json!({ "version": workspace.version, "platforms": platforms });
    if let Some(notes) = notes {
        manifest["notes"] = json!(notes.trim());
    }
    Ok(manifest)
}

/// The files of a release in `dir`, sorted: everything but signatures and the manifest.
fn release_files(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for entry in fs::read_dir(dir).with_context(|| format!("reading {}", dir.display()))? {
        let entry = entry?;
        let path = entry.path();
        let signature = path.extension().is_some_and(|ext| ext == "sig");
        if entry.file_type()?.is_file() && !signature && entry.file_name() != MANIFEST {
            files.push(path);
        }
    }
    files.sort();
    Ok(files)
}

/// Reads a public key as cargo-packager writes it (the base64 of a minisign public key file),
/// and checks its key id is `key_id`.
fn check_key_file(path: &Path, key_id: &str) -> Result<String> {
    let key = fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let actual = minisign_key_id(&key)?;
    ensure!(
        actual == key_id,
        "{} has the key id {actual}, expected {key_id}",
        path.display()
    );
    Ok(key)
}

/// The key id of a cargo-packager public key, as minisign prints it (16 upper-case hex digits).
fn minisign_key_id(public_key: &str) -> Result<String> {
    let file = String::from_utf8(STANDARD.decode(public_key.trim()).context("the key is not base64")?)?;
    let line = file.lines().nth(1).context("the key file has no key line")?;
    let key = STANDARD.decode(line.trim()).context("the key line is not base64")?;
    ensure!(
        key.len() == 42 && key.starts_with(b"Ed"),
        "not a minisign Ed25519 public key"
    );
    Ok(key[2..10].iter().rev().fold(String::new(), |mut id, byte| {
        let _ = write!(id, "{byte:02X}");
        id
    }))
}

/// `signature` (a cargo-packager `.sig`: the base64 of a minisign signature) is `public_key`'s
/// signature of `data`, and its trusted comment names `version`, as the updater requires.
fn verify_signature(data: &[u8], signature: &str, public_key: &str, version: &str) -> Result<()> {
    let key = String::from_utf8(STANDARD.decode(public_key.trim()).context("the key is not base64")?)?;
    let key = minisign_verify::PublicKey::decode(&key).context("not a minisign public key")?;
    let signature = String::from_utf8(
        STANDARD
            .decode(signature.trim())
            .context("the signature is not base64")?,
    )?;
    let signature = minisign_verify::Signature::decode(&signature).context("not a minisign signature")?;
    key.verify(data, &signature, false)
        .context("it does not verify with the key")?;
    check_trusted_comment(signature.trusted_comment(), version)
}

/// A trusted comment as the updater reads it: a signing time, and the release's version.
fn check_trusted_comment(comment: &str, version: &str) -> Result<()> {
    let mut fields = comment.split('\t');
    ensure!(
        fields.clone().any(|field| field
            .strip_prefix("timestamp:")
            .is_some_and(|time| time.trim().parse::<i64>().is_ok())),
        "it has no signing timestamp: {comment:?}"
    );
    ensure!(
        fields.any(|field| field == format!("version:{version}")),
        "it names another version than {version}: {comment:?}"
    );
    Ok(())
}

fn file_name(path: &Path) -> Result<&str> {
    path.file_name()
        .and_then(|name| name.to_str())
        .with_context(|| format!("no file name in {}", path.display()))
}

/// `path` with `suffix` appended to its file name.
fn append(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    const E2E_KEY: &str = include_str!("../../crates/update/keys/e2e-test.pub");
    const RELEASE_PUBLIC_KEY: &str = include_str!("../../crates/update/keys/release.pub");
    /// `DATA` signed with `crates/update/keys/e2e-test.key` by `cargo packager signer sign
    /// --app-version 0.1.0` (cargo-packager at the updater's revision).
    const DATA: &[u8] = b"gargouille\n";
    const SIGNATURE: &str = include_str!("../tests/release/data.sig");

    fn workspace() -> Workspace {
        Workspace {
            root: PathBuf::from("/root"),
            target: PathBuf::from("/root/target"),
            version: "0.1.0".to_owned(),
            repository: "https://github.com/gargouille-dev/gargouille".to_owned(),
        }
    }

    #[test]
    fn key_ids_are_read_from_the_committed_keys() {
        assert_eq!(minisign_key_id(RELEASE_PUBLIC_KEY).unwrap(), "55495E00C5E4DEA7");
        assert_eq!(minisign_key_id(E2E_KEY).unwrap(), "12719E2CC679EAA0");
        assert!(minisign_key_id("bm90IGEga2V5").is_err());
    }

    #[test]
    fn a_signature_verifies_with_its_key_and_version() {
        verify_signature(DATA, SIGNATURE, E2E_KEY, "0.1.0").unwrap();
    }

    #[test]
    fn a_signature_naming_another_version_is_refused() {
        let error = verify_signature(DATA, SIGNATURE, E2E_KEY, "0.1.1").unwrap_err();
        assert!(error.to_string().contains("another version"), "{error:#}");
    }

    #[test]
    fn a_signature_of_other_data_is_refused() {
        assert!(verify_signature(b"gargouille 2\n", SIGNATURE, E2E_KEY, "0.1.0").is_err());
    }

    #[test]
    fn a_signature_by_another_key_is_refused() {
        assert!(verify_signature(DATA, SIGNATURE, RELEASE_PUBLIC_KEY, "0.1.0").is_err());
    }

    #[test]
    fn the_tag_must_be_the_workspace_version() {
        assert!(workspace().check_tag("v0.1.0").is_ok());
        assert!(workspace().check_tag("v0.1.1").is_err());
        assert!(workspace().check_tag("0.1.0").is_err());
    }

    #[test]
    fn the_endpoint_is_the_latest_release_of_the_repository() {
        assert_eq!(
            workspace().endpoint(),
            "https://github.com/gargouille-dev/gargouille/releases/latest/download/latest.json"
        );
    }

    #[test]
    fn the_manifest_points_at_this_release() {
        let packages = [
            ("Gargouille_0.1.0_aarch64.app.tar.gz", "mac-sig"),
            ("Gargouille_0.1.0_aarch64.dmg", "dmg-sig"),
            ("Gargouille_0.1.0_x64-setup.exe", "win-sig"),
        ]
        .map(|(name, signature)| (name.to_owned(), signature.to_owned()));
        let manifest = manifest(&workspace(), &packages, Some("Notes\n")).unwrap();
        assert_eq!(
            manifest,
            json!({
                "version": "0.1.0",
                "notes": "Notes",
                "platforms": {
                    "macos-aarch64": {
                        "url": "https://github.com/gargouille-dev/gargouille/releases/download/v0.1.0/Gargouille_0.1.0_aarch64.app.tar.gz",
                        "signature": "mac-sig",
                        "format": "app",
                    },
                    "windows-x86_64": {
                        "url": "https://github.com/gargouille-dev/gargouille/releases/download/v0.1.0/Gargouille_0.1.0_x64-setup.exe",
                        "signature": "win-sig",
                        "format": "nsis",
                    },
                },
            })
        );
    }

    #[test]
    fn the_manifest_needs_every_platform_once() {
        let only_mac = [("Gargouille_0.1.0_aarch64.app.tar.gz".to_owned(), "sig".to_owned())];
        let error = manifest(&workspace(), &only_mac, None).unwrap_err();
        assert!(error.to_string().contains("windows-x86_64"), "{error:#}");

        let twice = [
            ("A_aarch64.app.tar.gz".to_owned(), "sig".to_owned()),
            ("B_aarch64.app.tar.gz".to_owned(), "sig".to_owned()),
            ("C_x64-setup.exe".to_owned(), "sig".to_owned()),
        ];
        assert!(manifest(&workspace(), &twice, None).is_err());
    }

    #[test]
    fn update_info_must_name_the_release_key_and_endpoint() {
        let endpoint = workspace().endpoint();
        let info = format!("key 55495E00C5E4DEA7\nendpoint {endpoint}\ninstall MacApp\nupdater on\n");
        check_update_info(&info, "55495E00C5E4DEA7", &endpoint, "MacApp").unwrap();
        assert!(check_update_info(&info, "12719E2CC679EAA0", &endpoint, "MacApp").is_err());
        assert!(
            check_update_info(
                &info,
                "55495E00C5E4DEA7",
                "http://127.0.0.1:38917/latest.json",
                "MacApp"
            )
            .is_err()
        );
        let off = info.replace("updater on", "updater off");
        assert!(check_update_info(&off, "55495E00C5E4DEA7", &endpoint, "MacApp").is_err());
    }

    #[test]
    fn update_info_must_name_an_installation_that_updates_itself() {
        let endpoint = workspace().endpoint();
        let info =
            |install: &str| format!("key 55495E00C5E4DEA7\nendpoint {endpoint}\ninstall {install}\nupdater on\n");
        check_update_info(
            &info("WindowsInstaller"),
            "55495E00C5E4DEA7",
            &endpoint,
            "WindowsInstaller",
        )
        .unwrap();
        // A layout the app does not recognise: it would never update itself.
        let error = check_update_info(&info("Other"), "55495E00C5E4DEA7", &endpoint, "MacApp").unwrap_err();
        assert!(error.to_string().contains("install MacApp"), "{error:#}");
    }

    #[test]
    fn the_trusted_comment_needs_a_timestamp_and_the_version() {
        check_trusted_comment("timestamp:1796807113\tfile:data\tversion:0.1.0", "0.1.0").unwrap();
        let error = check_trusted_comment("timestamp:1796807113\tfile:data\tversion:0.1.1", "0.1.0").unwrap_err();
        assert!(error.to_string().contains("another version"), "{error:#}");
        let error = check_trusted_comment("file:data\tversion:0.1.0", "0.1.0").unwrap_err();
        assert!(error.to_string().contains("timestamp"), "{error:#}");
        assert!(check_trusted_comment("timestamp:soon\tfile:data\tversion:0.1.0", "0.1.0").is_err());
    }

    #[test]
    fn an_inline_signing_key_is_trimmed_a_key_file_is_not() {
        assert_eq!(signing_key("not-a-key\n", false), "not-a-key");
        assert_eq!(signing_key("  not-a-key \r\n", false), "not-a-key");
        assert_eq!(signing_key("/keys/a key ", true), "/keys/a key ");
    }

    #[test]
    fn options_are_parsed_and_unknown_ones_refused() {
        let options = Options::parse(&["dist", "--tag", "v0.1.0", "--key-id", "ABC"]).unwrap();
        assert_eq!(options.positional, ["dist"]);
        assert_eq!(options.tag.as_deref(), Some("v0.1.0"));
        assert_eq!(options.key_id().unwrap(), "ABC");
        assert!(Options::parse(&["--force", "yes"]).is_err());
        assert!(Options::parse(&["--tag"]).is_err());
    }

    #[test]
    fn release_files_leave_out_signatures_and_the_manifest() {
        let dir = std::env::temp_dir().join(format!("xtask-release-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        for name in ["b.exe", "b.exe.sig", "a.dmg", MANIFEST] {
            fs::write(dir.join(name), "").unwrap();
        }
        let names: Vec<_> = release_files(&dir)
            .unwrap()
            .iter()
            .map(|file| file_name(file).unwrap().to_owned())
            .collect();
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(names, ["a.dmg", "b.exe"]);
    }
}
