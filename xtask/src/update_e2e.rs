//! `cargo xtask update-e2e`: an installed 0.0.1 updates itself to 0.0.2, and refuses a package
//! whose signature or signed version is wrong (docs/updates.md). macOS and Windows.

use std::fs;
use std::io::{BufRead as _, BufReader, Write as _};
use std::net::{TcpListener, TcpStream};
use std::path::{Component, Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail, ensure};
use cargo_metadata::MetadataCommand;

use crate::package::{self, Build, Package};
use crate::version::set_workspace_version;

/// The end-to-end channel's endpoint port (`Channel::E2E` in `gargouille-update`).
const PORT: u16 = 38917;
const OLD: &str = "0.0.1";
const NEW: &str = "0.0.2";
/// How long the installer may take to replace the app (Windows runs it after the app exits).
const INSTALL_TIMEOUT: Duration = Duration::from_secs(180);
/// How long the app may take to open and download the update.
const READY_TIMEOUT: Duration = Duration::from_secs(120);

/// A built and signed version: its package, and the file an update downloads with its signature.
struct Version {
    package: Package,
    update: PathBuf,
    signature: String,
    format: &'static str,
}

/// Runs the whole test.
pub fn update_e2e() -> Result<()> {
    ensure!(
        cfg!(any(target_os = "macos", windows)),
        "the update test runs on macOS and Windows: dnf updates it on Linux"
    );
    let metadata = MetadataCommand::new().no_deps().exec().context("cargo metadata")?;
    let root = metadata.workspace_root.as_std_path();
    let target = metadata.target_directory.as_std_path();
    let work = target.join("update-e2e");
    if work.exists() {
        fs::remove_dir_all(&work)?;
    }

    let old = build(root, target, &work, OLD)?;
    let new = build(root, target, &work, NEW)?;

    let site = work.join("site");
    fs::create_dir_all(&site)?;
    let file_name = new.update.file_name().context("an update without a name")?;
    fs::copy(&new.update, site.join(file_name))?;
    let url = format!("http://127.0.0.1:{PORT}/{}", file_name.to_string_lossy());
    serve(site.clone())?;

    let app = install(&old.package, &work.join("installed"))?;
    expect_version(&app, OLD)?;

    // A valid signature, but of another file (and version): verification fails.
    manifest(&site, NEW, &url, &old.signature, new.format)?;
    expect_refused(
        &app,
        "a package whose signature is not its own",
        "signature verification failed",
    )?;

    // The right package and signature, but the manifest advertises another version than the
    // one signed: the downgrade the version binding stops.
    manifest(&site, "0.0.3", &url, &new.signature, new.format)?;
    expect_refused(
        &app,
        "a package signed as another version than advertised",
        "does not match the advertised version",
    )?;

    manifest(&site, NEW, &url, &new.signature, new.format)?;
    let output = Command::new(&app).args(["update", "--yes"]).output()?;
    println!("{}", String::from_utf8_lossy(&output.stdout).trim());
    ensure!(
        output.status.success(),
        "`gargouille update --yes` failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    wait_for_version(&app, NEW)?;
    println!("ok {OLD} updated itself to {NEW}");

    // Then the app itself, opened as the user does: it finds, downloads and installs it.
    let app = install_again(&app, &old.package, &work.join("installed-again"))?;
    expect_version(&app, OLD)?;
    updates_while_it_runs(&app, &work.join("home"))?;
    println!("ok {OLD}, opened, updated itself to {NEW}");
    Ok(())
}

/// Installs `package` in `dir`, what is installed at `app` gone first: Windows' installer keeps
/// one copy, and refuses to put an older version over a newer one.
fn install_again(app: &Path, package: &Package, dir: &Path) -> Result<PathBuf> {
    if let Package::WindowsInstaller(_) = package {
        let installed = std::path::absolute(app.parent().context("no folder")?)?;
        // `_?=` (last, unquoted): it runs from where it is, so that this waits for it to end.
        let status = Command::new(installed.join("uninstall.exe"))
            .arg("/S")
            .arg(format!("_?={}", installed.display()))
            .status()
            .context("running the uninstaller")?;
        ensure!(status.success(), "the uninstaller failed: {status}");
    }
    install(package, dir)
}

/// Opens the app, its files under `home`, and waits until it says the new version is ready; quits it
/// as the user does. The new version is then installed, and the app stays closed.
fn updates_while_it_runs(app: &Path, home: &Path) -> Result<()> {
    // Closing the window quits, without asking which.
    let config = if cfg!(windows) {
        home.join("gargouille/Gargouille/config")
    } else {
        home.join("Library/Preferences/dev.gargouille.Gargouille")
    };
    fs::create_dir_all(&config)?;
    fs::write(config.join("notifications.toml"), "version = 1\non_close = \"quit\"\n")?;

    let mut child = Command::new(app)
        .env("HOME", home)
        .env("APPDATA", home)
        .env("LOCALAPPDATA", home)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("starting {}", app.display()))?;
    let said = child.stderr.take().context("no stderr")?;
    let (lines, received) = mpsc::channel();
    thread::spawn(move || {
        for line in BufReader::new(said).lines().map_while(Result::ok) {
            eprintln!("app: {line}");
            // Read to its end: the app would block on a full pipe.
            let _ = lines.send(line);
        }
    });
    let mut waited = vec!["window opened".to_owned(), format!("{NEW} is ready")];
    let started = Instant::now();
    while !waited.is_empty() {
        let line = received
            .recv_timeout(READY_TIMEOUT.saturating_sub(started.elapsed()))
            .with_context(|| format!("the app did not say {waited:?} within {READY_TIMEOUT:?}"));
        match line {
            Ok(line) => waited.retain(|expected| !line.contains(expected.as_str())),
            Err(error) => {
                let _ = child.kill();
                return Err(error);
            }
        }
    }
    if cfg!(target_os = "macos") {
        // Replaced while it runs.
        expect_version(app, NEW)?;
    } else {
        expect_version(app, OLD)?;
    }

    close(&child)?;
    let status = child.wait()?;
    println!("the app quit: {status}");
    wait_for_version(app, NEW)?;
    // The installer would start it at its very end.
    thread::sleep(Duration::from_secs(5));
    ensure!(!runs()?, "the app was started again after a plain quit");
    Ok(())
}

/// Closes the app's window, as the user does (macOS: ends it, all being done by then).
fn close(child: &Child) -> Result<()> {
    let id = child.id().to_string();
    let status = if cfg!(windows) {
        Command::new("powershell")
            .args(["-NoProfile", "-Command"])
            .arg(format!(
                "if (-not (Get-Process -Id {id}).CloseMainWindow()) {{ exit 1 }}"
            ))
            .status()?
    } else {
        Command::new("kill").arg(id).status()?
    };
    ensure!(status.success(), "the app's window could not be closed: {status}");
    Ok(())
}

/// Whether a Gargouille runs.
fn runs() -> Result<bool> {
    let output = if cfg!(windows) {
        Command::new("tasklist")
            .args(["/FI", "IMAGENAME eq gargouille.exe", "/NH"])
            .output()?
    } else {
        Command::new("pgrep").args(["-xl", "gargouille"]).output()?
    };
    Ok(String::from_utf8_lossy(&output.stdout).contains("gargouille"))
}

/// Builds `version` of the app from a copy of the tracked files (the version is compiled in),
/// with the end-to-end channel, packaged and signed with the test key.
fn build(root: &Path, target: &Path, work: &Path, version: &str) -> Result<Version> {
    let source = work.join(format!("source-{version}"));
    copy_tracked_files(root, &source)?;
    set_workspace_version(&source.join("Cargo.toml"), version)?;
    let status = Command::new(env!("CARGO"))
        .args(["update", "--workspace", "--offline"])
        .current_dir(&source)
        .env("CARGO_TARGET_DIR", target)
        .status()?;
    ensure!(status.success(), "could not set the version in Cargo.lock");

    let build = Build {
        profile: Some("ci".to_owned()),
        features: Some("e2e-key".to_owned()),
        formats: None,
        signing_key: Some(source.join("crates/update/keys/e2e-test.key")),
        workspace: Some(source),
        target_dir: Some(target.to_owned()),
    };
    let package = package::package(&build)?;

    // Keep this version's outputs: the next build empties the packages directory.
    let kept = work.join(version);
    let packages = target.join("packages").join(build.output_dir());
    copy_dir(&packages, &kept)?;
    let kept_package = match &package {
        Package::MacApp(app) => Package::MacApp(kept.join(app.file_name().context("no name")?)),
        Package::WindowsInstaller(setup) => Package::WindowsInstaller(kept.join(setup.file_name().context("no name")?)),
    };
    // macOS updates download the bundle as a tarball; Windows runs the new installer.
    let (update, format) = match &kept_package {
        Package::MacApp(app) => (append(app, ".tar.gz"), "app"),
        Package::WindowsInstaller(setup) => (setup.clone(), "nsis"),
    };
    let signature = fs::read_to_string(append(&update, ".sig"))
        .with_context(|| format!("no signature next to {}", update.display()))?;
    Ok(Version {
        package: kept_package,
        update,
        signature,
        format,
    })
}

/// Installs `package` in `dir`; returns the installed binary.
pub(crate) fn install(package: &Package, dir: &Path) -> Result<PathBuf> {
    match package {
        Package::MacApp(app) => {
            let installed = dir.join(app.file_name().context("no name")?);
            copy_dir(app, &installed)?;
            Ok(installed.join("Contents/MacOS/gargouille"))
        }
        Package::WindowsInstaller(setup) => {
            let status = Command::new(setup)
                .arg("/S")
                .arg(format!("/D={}", std::path::absolute(dir)?.display()))
                .status()?;
            ensure!(status.success(), "the installer failed: {status}");
            Ok(dir.join("gargouille.exe"))
        }
    }
}

fn manifest(site: &Path, version: &str, url: &str, signature: &str, format: &str) -> Result<()> {
    let manifest = format!(
        r#"{{"version": "{version}", "url": "{url}", "signature": "{}", "format": "{format}"}}"#,
        signature.trim()
    );
    fs::write(site.join("latest.json"), manifest)?;
    Ok(())
}

/// The app refuses `what`, for `because` (any other failure, a crash or a 404, does not count).
fn expect_refused(app: &Path, what: &str, because: &str) -> Result<()> {
    let output = Command::new(app).args(["update", "--yes"]).output()?;
    ensure!(!output.status.success(), "the app installed {what}");
    expect_version(app, OLD)?;
    let reason = String::from_utf8_lossy(&output.stderr);
    ensure!(
        reason.contains(because),
        "the app refused {what}, but not because of it: {}",
        reason.trim()
    );
    println!("ok refused {what}: {}", reason.trim());
    Ok(())
}

fn expect_version(app: &Path, version: &str) -> Result<()> {
    let printed = installed_version(app)?;
    ensure!(printed == version, "the installed app is {printed}, expected {version}");
    Ok(())
}

fn installed_version(app: &Path) -> Result<String> {
    let output = Command::new(app).arg("--version").output()?;
    let printed = String::from_utf8_lossy(&output.stdout);
    printed
        .trim()
        .strip_prefix("gargouille ")
        .map(str::to_owned)
        .with_context(|| format!("unexpected --version output {printed:?}"))
}

/// Polls until the installed app reports `version`: on Windows, the installer replaces it after
/// `update --yes` has exited.
fn wait_for_version(app: &Path, version: &str) -> Result<()> {
    let started = Instant::now();
    loop {
        match installed_version(app) {
            Ok(printed) if printed == version => return Ok(()),
            Ok(_) | Err(_) if started.elapsed() < INSTALL_TIMEOUT => thread::sleep(Duration::from_secs(2)),
            outcome => bail!("the app is not {version} after {INSTALL_TIMEOUT:?}: {outcome:?}"),
        }
    }
}

/// Serves the files of `dir` on 127.0.0.1, for the rest of the process.
fn serve(dir: PathBuf) -> Result<()> {
    let listener = TcpListener::bind(("127.0.0.1", PORT)).with_context(|| format!("port {PORT}"))?;
    thread::spawn(move || {
        for stream in listener.incoming().map_while(Result::ok) {
            if let Err(error) = respond(&dir, stream) {
                eprintln!("server: {error:#}");
            }
        }
    });
    Ok(())
}

/// Answers one `GET /<file>` with the file, anything else with 404.
fn respond(dir: &Path, mut stream: TcpStream) -> Result<()> {
    let mut request = String::new();
    BufReader::new(&stream).read_line(&mut request)?;
    let path = request.split_whitespace().nth(1).unwrap_or("/");
    let file = Path::new(path.trim_start_matches('/'));
    let body = if file.components().all(|part| matches!(part, Component::Normal(_))) {
        fs::read(dir.join(file)).ok()
    } else {
        None
    };
    match body {
        Some(body) => {
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            )?;
            stream.write_all(&body)?;
        }
        None => write!(
            stream,
            "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        )?,
    }
    Ok(())
}

/// Copies the files git tracks (no `target/`, nothing ignored).
fn copy_tracked_files(root: &Path, to: &Path) -> Result<()> {
    let output = Command::new("git")
        .args(["ls-files", "-z"])
        .current_dir(root)
        .output()?;
    ensure!(output.status.success(), "git ls-files failed");
    for file in output.stdout.split(|byte| *byte == 0).filter(|file| !file.is_empty()) {
        let file = Path::new(std::str::from_utf8(file)?);
        let destination = to.join(file);
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::copy(root.join(file), destination)?;
    }
    Ok(())
}

fn copy_dir(from: &Path, to: &Path) -> Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let destination = to.join(entry.file_name());
        let kind = entry.file_type()?;
        if kind.is_dir() {
            copy_dir(&entry.path(), &destination)?;
        } else if kind.is_symlink() {
            copy_symlink(&entry.path(), &destination)?;
        } else {
            fs::copy(entry.path(), destination)?;
        }
    }
    Ok(())
}

#[cfg(unix)]
fn copy_symlink(from: &Path, to: &Path) -> Result<()> {
    std::os::unix::fs::symlink(fs::read_link(from)?, to)?;
    Ok(())
}

#[cfg(not(unix))]
fn copy_symlink(from: &Path, to: &Path) -> Result<()> {
    fs::copy(from, to)?;
    Ok(())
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

    #[test]
    fn the_server_refuses_paths_outside_its_directory() {
        let dir = std::env::temp_dir();
        let reply = |path: &str| {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let address = listener.local_addr().unwrap();
            let mut client = TcpStream::connect(address).unwrap();
            write!(client, "GET {path} HTTP/1.1\r\n\r\n").unwrap();
            let (server, _) = listener.accept().unwrap();
            respond(&dir, server).unwrap();
            let mut status = String::new();
            BufReader::new(client).read_line(&mut status).unwrap();
            status
        };
        assert!(reply("/../etc/passwd").contains("404"));
        assert!(reply("/no-such-file").contains("404"));
    }

    #[test]
    fn append_extends_the_file_name() {
        assert_eq!(
            append(Path::new("a/Gargouille.app"), ".tar.gz"),
            Path::new("a/Gargouille.app.tar.gz")
        );
    }
}
