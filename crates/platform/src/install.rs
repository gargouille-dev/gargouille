//! How the running app was installed, which decides who updates it.

#[cfg(any(target_os = "macos", all(test, unix)))]
use std::io;
use std::path::Path;

/// How the running app was installed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Install {
    /// A macOS `.app` bundle: the app replaces the bundle.
    MacApp,
    /// Installed by the Windows (NSIS) installer: the app runs the new installer.
    WindowsInstaller,
    /// The RPM: `dnf` updates it.
    Rpm,
    /// The RPM layered on a Fedora Atomic desktop (Silverblue, Kinoite): `rpm-ostree` updates it.
    LayeredRpm,
    /// Anything else, `cargo run` included: nobody updates it.
    Other,
}

impl Install {
    /// The running app's installation.
    #[must_use]
    pub fn detect() -> Self {
        let exe = std::env::current_exe().ok();
        let uninstaller = exe
            .as_deref()
            .and_then(Path::parent)
            .is_some_and(|dir| dir.join("uninstall.exe").is_file());
        classify(&Observed {
            exe: exe.as_deref(),
            uninstaller,
            ostree: cfg!(target_os = "linux") && Path::new("/run/ostree-booted").exists(),
        })
    }

    /// Whether the app updates itself (as opposed to a package manager, or nobody).
    #[must_use]
    pub fn updates_itself(self) -> bool {
        matches!(self, Self::MacApp | Self::WindowsInstaller)
    }

    /// The command that updates it, when a package manager does.
    #[must_use]
    pub fn update_command(self) -> Option<&'static str> {
        match self {
            Self::Rpm => Some("sudo dnf upgrade gargouille"),
            Self::LayeredRpm => Some("rpm-ostree upgrade"),
            Self::MacApp | Self::WindowsInstaller | Self::Other => None,
        }
    }
}

/// Whether the running app's bundle (macOS) can be replaced by this user, who is asked for nothing:
/// not run from its disk image, nor from the read-only copy macOS makes of an app just downloaded
/// (`AppTranslocation`), nor installed by someone else.
///
/// # Errors
///
/// [`io::ErrorKind::ReadOnlyFilesystem`] when it runs from a read-only place, another kind when
/// this user may not change it.
#[cfg(target_os = "macos")]
pub fn bundle_replaceable() -> io::Result<()> {
    let exe = std::env::current_exe()?;
    match exe.ancestors().nth(3) {
        Some(bundle) if in_app_bundle(&exe) => replaceable(bundle),
        _ => Err(io::Error::new(io::ErrorKind::NotFound, "not in a bundle")),
    }
}

/// Whether the folder `bundle` can be moved away and another put in its place: it and the one it
/// is in can be written.
#[cfg(any(target_os = "macos", all(test, unix)))]
fn replaceable(bundle: &Path) -> io::Result<()> {
    use rustix::fs::{Access, access};

    for folder in bundle.ancestors().take(2) {
        access(folder, Access::WRITE_OK)?;
    }
    Ok(())
}

/// What [`Install::detect`] looks at.
struct Observed<'a> {
    /// The running executable.
    exe: Option<&'a Path>,
    /// `uninstall.exe` sits next to the executable, as the NSIS installer leaves it.
    uninstaller: bool,
    /// The system is an `OSTree` one, whose `/usr` only `rpm-ostree` changes.
    ostree: bool,
}

fn classify(observed: &Observed<'_>) -> Install {
    if cfg!(target_os = "macos") && observed.exe.is_some_and(in_app_bundle) {
        Install::MacApp
    } else if cfg!(windows) && observed.uninstaller {
        Install::WindowsInstaller
    } else if cfg!(target_os = "linux") && observed.exe.is_some_and(in_usr_bin) {
        if observed.ostree {
            Install::LayeredRpm
        } else {
            Install::Rpm
        }
    } else {
        Install::Other
    }
}

/// Directly in `/usr/bin`, where only the RPM puts it. The file's name is left out: Linux adds
/// ` (deleted)` to it once `dnf` has replaced the running app.
fn in_usr_bin(exe: &Path) -> bool {
    exe.parent() == Some(Path::new("/usr/bin"))
}

/// `…/Name.app/Contents/MacOS/binary`.
fn in_app_bundle(exe: &Path) -> bool {
    let mut parents = exe.ancestors().skip(1);
    let (Some(macos), Some(contents), Some(bundle)) = (parents.next(), parents.next(), parents.next()) else {
        return false;
    };
    macos.file_name().is_some_and(|name| name == "MacOS")
        && contents.file_name().is_some_and(|name| name == "Contents")
        && bundle.extension().is_some_and(|ext| ext == "app")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn observed(exe: &str) -> Observed<'_> {
        Observed {
            exe: Some(Path::new(exe)),
            uninstaller: false,
            ostree: false,
        }
    }

    #[test]
    fn a_binary_inside_a_bundle_is_a_mac_app() {
        let seen = observed("/Applications/Gargouille.app/Contents/MacOS/gargouille");
        let expected = if cfg!(target_os = "macos") {
            Install::MacApp
        } else {
            Install::Other
        };
        assert_eq!(classify(&seen), expected, "a bundle only means something on macOS");
        assert_eq!(
            classify(&observed("/Users/me/Gargouille.app/gargouille")),
            Install::Other
        );
    }

    #[test]
    fn an_uninstaller_next_to_the_binary_is_the_windows_installer() {
        let mut seen = observed(r"C:\Users\me\AppData\Local\Gargouille\gargouille.exe");
        seen.uninstaller = true;
        let expected = if cfg!(windows) {
            Install::WindowsInstaller
        } else {
            Install::Other
        };
        assert_eq!(classify(&seen), expected);
    }

    #[test]
    fn a_binary_in_usr_bin_is_the_rpm() {
        let expected = if cfg!(target_os = "linux") {
            Install::Rpm
        } else {
            Install::Other
        };
        assert_eq!(classify(&observed("/usr/bin/gargouille")), expected);
        assert_eq!(
            classify(&observed("/usr/bin/gargouille (deleted)")),
            expected,
            "dnf replaced the running app"
        );
        for elsewhere in ["/home/me/.local/bin/gargouille", "/usr/local/bin/gargouille"] {
            assert_eq!(classify(&observed(elsewhere)), Install::Other);
        }
    }

    #[test]
    fn on_an_atomic_desktop_the_rpm_is_layered() {
        let mut seen = observed("/usr/bin/gargouille");
        seen.ostree = true;
        let expected = if cfg!(target_os = "linux") {
            Install::LayeredRpm
        } else {
            Install::Other
        };
        assert_eq!(classify(&seen), expected);
        let mut built = observed("/home/me/.local/bin/gargouille");
        built.ostree = true;
        assert_eq!(classify(&built), Install::Other);
    }

    #[test]
    fn a_cargo_build_is_other() {
        assert_eq!(
            classify(&observed("/src/gargouille/target/debug/gargouille")),
            Install::Other
        );
    }

    #[test]
    fn only_packages_the_app_installs_update_themselves() {
        assert!(Install::MacApp.updates_itself());
        assert!(Install::WindowsInstaller.updates_itself());
        assert!(!Install::Rpm.updates_itself());
        assert!(!Install::LayeredRpm.updates_itself());
        assert!(!Install::Other.updates_itself());
    }

    #[test]
    fn only_the_rpm_is_updated_by_a_command() {
        assert_eq!(Install::Rpm.update_command(), Some("sudo dnf upgrade gargouille"));
        assert_eq!(Install::LayeredRpm.update_command(), Some("rpm-ostree upgrade"));
        for install in [Install::MacApp, Install::WindowsInstaller, Install::Other] {
            assert_eq!(install.update_command(), None);
        }
    }

    /// On every Unix: only a read-only file system cannot be made here. Not as root, whom
    /// permissions don't stop.
    #[cfg(unix)]
    #[test]
    fn a_bundle_is_replaceable_when_it_and_its_folder_can_be_written() {
        use std::fs::{self, Permissions};
        use std::os::unix::fs::PermissionsExt as _;
        use std::path::PathBuf;

        /// Writable again and removed, whatever the test asserted.
        struct Folder(PathBuf);
        impl Drop for Folder {
            fn drop(&mut self) {
                for path in [self.0.join("Gargouille.app"), self.0.clone()] {
                    let _ = fs::set_permissions(path, Permissions::from_mode(0o755));
                }
                let _ = fs::remove_dir_all(&self.0);
            }
        }

        if rustix::process::geteuid().is_root() {
            return;
        }
        let folder = Folder(std::env::temp_dir().join(format!("gargouille-bundle-{}", std::process::id())));
        let bundle = folder.0.join("Gargouille.app");
        fs::create_dir_all(&bundle).unwrap();
        replaceable(&bundle).unwrap();
        for locked in [&bundle, &folder.0] {
            fs::set_permissions(locked, Permissions::from_mode(0o555)).unwrap();
            let refused = replaceable(&bundle).map_err(|error| error.kind());
            fs::set_permissions(locked, Permissions::from_mode(0o755)).unwrap();
            assert_eq!(refused, Err(io::ErrorKind::PermissionDenied), "{}", locked.display());
        }
    }

    #[test]
    fn detecting_the_test_binary_says_other() {
        assert_eq!(Install::detect(), Install::Other);
    }
}
