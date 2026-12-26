//! `cargo xtask install [--uninstall]`: a native build on a developer's Linux desktop
//! (docs/packaging.md). The release binary goes to `~/.local/bin`, the desktop entry
//! (with `Exec=` pointing at it) and icon under the XDG data directory. Fedora has an RPM:
//! this is a convenience, with no updater (re-run after pulling).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context as _, Result, bail, ensure};
use cargo_metadata::MetadataCommand;
use etcetera::BaseStrategy as _;

const APP_ID: &str = "dev.gargouille.Gargouille";
const DESKTOP_ENTRY: &str = "linux/dev.gargouille.Gargouille.desktop";
/// The icon the repository has, and the hicolor size directory it goes to.
const ICON: &str = "assets/icon/dev.gargouille.Gargouille.png";
const ICON_SIZE: &str = "512x512";
const BINARY: &str = "gargouille";

/// Where the files go: the user's XDG directories.
#[derive(Debug, PartialEq, Eq)]
struct Paths {
    binary: PathBuf,
    desktop_dir: PathBuf,
    desktop: PathBuf,
    icons_dir: PathBuf,
    icon: PathBuf,
}

impl Paths {
    /// Under `data` (the XDG data directory); the binary is in `<home>/.local/bin`.
    fn new(home: &Path, data: &Path) -> Self {
        let desktop_dir = data.join("applications");
        let icons_dir = data.join("icons/hicolor");
        Self {
            binary: home.join(".local/bin").join(BINARY),
            desktop: desktop_dir.join(format!("{APP_ID}.desktop")),
            desktop_dir,
            icon: icons_dir.join(ICON_SIZE).join("apps").join(format!("{APP_ID}.png")),
            icons_dir,
        }
    }

    /// The user's home and XDG data directory, as `etcetera` finds them (`XDG_DATA_HOME`,
    /// else `~/.local/share`), like the app does.
    fn from_environment() -> Result<Self> {
        let strategy = etcetera::choose_base_strategy().context("cannot find the home directory")?;
        Ok(Self::new(strategy.home_dir(), &strategy.data_dir()))
    }

    fn files(&self) -> [&Path; 3] {
        [&self.binary, &self.desktop, &self.icon]
    }
}

/// Builds `gargouille` in release and installs it, or removes what was installed.
pub fn install(args: &[&str]) -> Result<()> {
    ensure!(
        cfg!(target_os = "linux"),
        "`cargo xtask install` is for Linux desktops; macOS and Windows have `cargo xtask package`"
    );
    let uninstall = match args {
        [] => false,
        ["--uninstall"] => true,
        _ => bail!("usage: cargo xtask install [--uninstall]"),
    };
    let paths = Paths::from_environment()?;
    if uninstall {
        uninstall_files(&paths)?;
        refresh_caches(&paths);
        return Ok(());
    }
    let metadata = MetadataCommand::new().no_deps().exec().context("cargo metadata")?;
    let root = metadata.workspace_root.as_std_path();
    run(Command::new(env!("CARGO")).current_dir(root).args([
        "build",
        "--release",
        "--locked",
        "--package",
        "gargouille",
    ]))?;
    let built = metadata.target_directory.as_std_path().join("release").join(BINARY);
    install_files(&paths, root, &built)?;
    refresh_caches(&paths);
    Ok(())
}

/// Copies the binary, the desktop entry (rewritten) and the icon.
fn install_files(paths: &Paths, root: &Path, built: &Path) -> Result<()> {
    let entry = fs::read_to_string(root.join(DESKTOP_ENTRY)).with_context(|| format!("reading {DESKTOP_ENTRY}"))?;
    let entry = with_exec(&entry, &paths.binary)?;
    let create_parent = |path: &Path| -> Result<()> {
        let parent = path.parent().context("a path without a directory")?;
        fs::create_dir_all(parent).with_context(|| format!("creating {}", parent.display()))
    };
    for path in paths.files() {
        create_parent(path)?;
    }
    // Copied beside, then renamed over: a failed copy keeps the old binary, and replacing a
    // running one works (unlike writing into it).
    let staged = paths.binary.with_file_name(format!(".{BINARY}.new"));
    let swap = fs::copy(built, &staged)
        .with_context(|| format!("copying {}", built.display()))
        .and_then(|_| {
            fs::rename(&staged, &paths.binary).with_context(|| format!("replacing {}", paths.binary.display()))
        });
    if let Err(error) = swap {
        let _ = fs::remove_file(&staged);
        return Err(error);
    }
    fs::write(&paths.desktop, entry).with_context(|| format!("writing {}", paths.desktop.display()))?;
    fs::copy(root.join(ICON), &paths.icon).with_context(|| format!("copying {ICON}"))?;
    for path in paths.files() {
        println!("installed {}", path.display());
    }
    Ok(())
}

fn uninstall_files(paths: &Paths) -> Result<()> {
    let mut removed = false;
    for path in paths.files() {
        match fs::remove_file(path) {
            Ok(()) => {
                println!("removed {}", path.display());
                removed = true;
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error).with_context(|| format!("removing {}", path.display())),
        }
    }
    if !removed {
        println!("nothing installed");
    }
    Ok(())
}

/// The desktop entry with its `Exec=` line set to `binary`, quoted as the specification asks.
fn with_exec(entry: &str, binary: &Path) -> Result<String> {
    let binary = binary.to_str().context("the binary's path is not UTF-8")?;
    let mut found = false;
    let lines: Vec<String> = entry
        .lines()
        .map(|line| {
            if line.starts_with("Exec=") {
                found = true;
                format!("Exec={}", quote_exec(binary))
            } else {
                line.to_owned()
            }
        })
        .collect();
    ensure!(found, "{DESKTOP_ENTRY} has no Exec= line");
    Ok(lines.join("\n") + "\n")
}

/// An `Exec` argument, in two passes as the Desktop Entry specification reads it back: `Exec`'s
/// quoting (in double quotes, a backslash before `"`, `` ` ``, `$` and `\`, when the argument
/// holds a reserved character; `%` doubled), then a string value's escaping (backslash, newline,
/// tab and carriage return).
fn quote_exec(argument: &str) -> String {
    const RESERVED: &str = " \t\n\r\"'\\><~|&;$*?#()`";
    let argument = argument.replace('%', "%%");
    let mut exec = String::new();
    if argument.chars().any(|c| RESERVED.contains(c)) {
        exec.push('"');
        for c in argument.chars() {
            if "\"`$\\".contains(c) {
                exec.push('\\');
            }
            exec.push(c);
        }
        exec.push('"');
    } else {
        exec = argument;
    }
    let mut value = String::with_capacity(exec.len());
    for c in exec.chars() {
        match c {
            '\\' => value.push_str("\\\\"),
            '\n' => value.push_str("\\n"),
            '\t' => value.push_str("\\t"),
            '\r' => value.push_str("\\r"),
            c => value.push(c),
        }
    }
    value
}

/// Refreshes the desktop and icon caches with the tools that exist; their failure never fails
/// the task (the entry and the icon show up at the next login anyway).
fn refresh_caches(paths: &Paths) {
    let tools: [(&str, &Path, &[&str]); 2] = [
        ("update-desktop-database", &paths.desktop_dir, &[]),
        (
            "gtk-update-icon-cache",
            &paths.icons_dir,
            &["--force", "--quiet", "--ignore-theme-index"],
        ),
    ];
    for (tool, directory, flags) in tools {
        if !directory.is_dir() {
            continue;
        }
        match Command::new(tool).args(flags).arg(directory).status() {
            Ok(status) if status.success() => println!("refreshed with {tool}"),
            Ok(status) => println!("{tool} failed ({status}), skipped"),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => println!("{tool} not found, skipped"),
            Err(error) => println!("{tool} could not start ({error}), skipped"),
        }
    }
}

fn run(command: &mut Command) -> Result<()> {
    let status = command.status().with_context(|| format!("running {command:?}"))?;
    ensure!(status.success(), "{command:?} failed: {status}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A directory removed on drop, standing for `$HOME`.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("xtask-install-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn the_files_go_under_the_data_directory() {
        let paths = Paths::new(Path::new("/home/me"), Path::new("/home/me/.local/share"));
        assert_eq!(paths.binary, Path::new("/home/me/.local/bin/gargouille"));
        assert_eq!(
            paths.desktop,
            Path::new("/home/me/.local/share/applications/dev.gargouille.Gargouille.desktop")
        );
        assert_eq!(
            paths.icon,
            Path::new("/home/me/.local/share/icons/hicolor/512x512/apps/dev.gargouille.Gargouille.png")
        );
    }

    #[test]
    fn another_data_directory_moves_the_data_but_not_the_binary() {
        let paths = Paths::new(Path::new("/home/me"), Path::new("/data"));
        assert_eq!(paths.binary, Path::new("/home/me/.local/bin/gargouille"));
        assert_eq!(
            paths.desktop,
            Path::new("/data/applications/dev.gargouille.Gargouille.desktop")
        );
        assert!(paths.icon.starts_with("/data/icons/hicolor/512x512/apps"));
    }

    #[test]
    fn exec_is_rewritten_and_the_rest_kept() {
        let entry = "[Desktop Entry]\nName=Gargouille\nExec=gargouille\nIcon=x\n";
        let out = with_exec(entry, Path::new("/home/me/.local/bin/gargouille")).unwrap();
        assert_eq!(
            out,
            "[Desktop Entry]\nName=Gargouille\nExec=/home/me/.local/bin/gargouille\nIcon=x\n"
        );
    }

    #[test]
    fn exec_with_a_space_is_quoted() {
        let out = with_exec("Exec=gargouille\n", Path::new("/home/me x/bin/gargouille")).unwrap();
        assert_eq!(out, "Exec=\"/home/me x/bin/gargouille\"\n");
    }

    #[test]
    fn exec_escapes_in_two_passes() {
        let exec = |path: &str| with_exec("Exec=x\n", Path::new(path)).unwrap();
        // Exec's quoting (`\\` before `\`), then the string's escaping (each backslash doubled).
        assert_eq!(exec("/a\\b"), "Exec=\"/a\\\\\\\\b\"\n");
        assert_eq!(exec("/a\"b"), "Exec=\"/a\\\\\"b\"\n");
        assert_eq!(exec("/a$b"), "Exec=\"/a\\\\$b\"\n");
        assert_eq!(exec("/a`b"), "Exec=\"/a\\\\`b\"\n");
        assert_eq!(exec("/a%b"), "Exec=/a%%b\n");
        // Never a raw control character: the entry stays one line per key.
        assert_eq!(exec("/a\tb"), "Exec=\"/a\\tb\"\n");
        assert_eq!(exec("/a\nb"), "Exec=\"/a\\nb\"\n");
        assert_eq!(exec("/a\rb"), "Exec=\"/a\\rb\"\n");
    }

    #[test]
    fn a_failed_copy_keeps_the_installed_binary() {
        let home = TempDir::new("keep");
        let root = TempDir::new("keep-root");
        fs::create_dir_all(root.0.join("linux")).unwrap();
        fs::create_dir_all(root.0.join("assets/icon")).unwrap();
        fs::write(root.0.join(DESKTOP_ENTRY), "Exec=gargouille\n").unwrap();
        fs::write(root.0.join(ICON), b"png").unwrap();
        let paths = Paths::new(&home.0, &home.0.join(".local/share"));
        fs::create_dir_all(paths.binary.parent().unwrap()).unwrap();
        fs::write(&paths.binary, b"old").unwrap();
        assert!(install_files(&paths, &root.0, &root.0.join("missing")).is_err());
        assert_eq!(fs::read(&paths.binary).unwrap(), b"old");
        let left: Vec<_> = fs::read_dir(paths.binary.parent().unwrap()).unwrap().collect();
        assert_eq!(left.len(), 1, "no temporary file is left behind");
    }

    #[test]
    fn an_entry_without_exec_is_an_error() {
        assert!(with_exec("[Desktop Entry]\nName=x\n", Path::new("/b")).is_err());
    }

    #[test]
    fn the_committed_entry_has_one_exec_line() {
        let entry = include_str!("../../linux/dev.gargouille.Gargouille.desktop");
        let out = with_exec(entry, Path::new("/b/gargouille")).unwrap();
        assert_eq!(out.lines().filter(|line| line.starts_with("Exec=")).count(), 1);
        assert!(out.contains("Exec=/b/gargouille\n"));
    }

    #[test]
    fn install_then_uninstall_in_a_temporary_home() {
        let home = TempDir::new("home");
        let root = TempDir::new("root");
        fs::create_dir_all(root.0.join("linux")).unwrap();
        fs::create_dir_all(root.0.join("assets/icon")).unwrap();
        fs::write(root.0.join(DESKTOP_ENTRY), "[Desktop Entry]\nExec=gargouille\n").unwrap();
        fs::write(root.0.join(ICON), b"png").unwrap();
        let built = root.0.join("gargouille");
        fs::write(&built, b"binary").unwrap();

        let paths = Paths::new(&home.0, &home.0.join(".local/share"));
        install_files(&paths, &root.0, &built).unwrap();
        // Again: replaces what is there.
        install_files(&paths, &root.0, &built).unwrap();
        assert_eq!(fs::read(&paths.binary).unwrap(), b"binary");
        assert_eq!(fs::read(&paths.icon).unwrap(), b"png");
        let entry = fs::read_to_string(&paths.desktop).unwrap();
        assert_eq!(
            entry,
            format!("[Desktop Entry]\nExec={}\n", quote_exec(paths.binary.to_str().unwrap()))
        );

        uninstall_files(&paths).unwrap();
        assert!(paths.files().iter().all(|path| !path.exists()));
        // Nothing left to remove is not an error.
        uninstall_files(&paths).unwrap();
    }
}
