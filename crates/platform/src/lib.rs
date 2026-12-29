//! What Gargouille knows about the operating system: its identity, where its files go, and where
//! programs are (`PATH`).
//!
//! The rest of the app asks this crate instead of the environment: it is the only crate allowed
//! to read environment variables (`clippy.toml`).

use std::path::{Path, PathBuf};

use etcetera::app_strategy::{AppStrategy as _, AppStrategyArgs, choose_native_strategy};

pub mod desktop;
mod install;
pub mod instance;
pub mod login;
mod programs;
mod secrets;
pub mod tray;

pub use install::Install;
#[cfg(target_os = "macos")]
pub use install::bundle_replaceable;
pub use programs::{ProgramPath, Programs, find_program};
pub use secrets::{Keychain, SecretsError};

/// The app's identity. One id names the app everywhere: the desktop file and icon,
/// the macOS bundle, the Windows `AppUserModelID`, notifications, the keyring service and the
/// data directories ([decision](https://github.com/gargouille-dev/gargouille/blob/main/docs/decisions/0002-app-id.md)).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AppIdentity {
    /// Reverse-DNS id: `qualifier.organization.name`.
    pub id: &'static str,
    /// Top-level domain of the id.
    pub qualifier: &'static str,
    /// Organization part of the id.
    pub organization: &'static str,
    /// The app's name, as shown to people.
    pub name: &'static str,
}

impl AppIdentity {
    /// Gargouille.
    pub const GARGOUILLE: Self = Self {
        id: "dev.gargouille.Gargouille",
        qualifier: "dev",
        organization: "gargouille",
        name: "Gargouille",
    };
}

/// Where the app keeps its files.
///
/// | | Linux (XDG) | macOS | Windows |
/// |---|---|---|---|
/// | data | `~/.local/share/gargouille` | `~/Library/Application Support/dev.gargouille.Gargouille` | `%APPDATA%\gargouille\Gargouille\data` |
/// | config | `~/.config/gargouille` | `~/Library/Preferences/dev.gargouille.Gargouille` | `%APPDATA%\gargouille\Gargouille\config` |
/// | state | `~/.local/state/gargouille` | `state` in the data directory | `state` in the data directory |
/// | cache | `~/.cache/gargouille` | `~/Library/Caches/dev.gargouille.Gargouille` | `%LOCALAPPDATA%\gargouille\Gargouille\cache` |
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paths {
    data: PathBuf,
    config: PathBuf,
    state: PathBuf,
    cache: PathBuf,
}

/// The paths could not be found.
#[derive(Debug, thiserror::Error)]
#[error("the home directory of the current user could not be found")]
pub struct NoHomeDir;

impl Paths {
    /// The platform's directories for `app`.
    ///
    /// # Errors
    ///
    /// When the current user has no home directory.
    pub fn detect(app: &AppIdentity) -> Result<Self, NoHomeDir> {
        let strategy = choose_native_strategy(AppStrategyArgs {
            top_level_domain: app.qualifier.to_owned(),
            author: app.organization.to_owned(),
            app_name: app.name.to_owned(),
        })
        .map_err(|_| NoHomeDir)?;
        Ok(Self {
            state: strategy.state_dir().unwrap_or_else(|| strategy.in_data_dir("state")),
            data: strategy.data_dir(),
            config: strategy.config_dir(),
            cache: strategy.cache_dir(),
        })
    }

    /// All directories under `root`, for tests and throwaway instances.
    pub fn in_root(root: impl Into<PathBuf>) -> Self {
        let root = root.into();
        Self {
            data: root.join("data"),
            config: root.join("config"),
            state: root.join("state"),
            cache: root.join("cache"),
        }
    }

    /// Files the app owns and keeps: its database, the clones it manages.
    #[must_use]
    pub fn data(&self) -> &Path {
        &self.data
    }

    /// Settings the user edits.
    #[must_use]
    pub fn config(&self) -> &Path {
        &self.config
    }

    /// Files the app keeps between runs but could lose: logs, window layout.
    #[must_use]
    pub fn state(&self) -> &Path {
        &self.state
    }

    /// Files the app can rebuild at any time.
    #[must_use]
    pub fn cache(&self) -> &Path {
        &self.cache
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_id_is_made_of_its_parts() {
        let app = AppIdentity::GARGOUILLE;
        assert_eq!(app.id, format!("{}.{}.{}", app.qualifier, app.organization, app.name));
    }

    #[test]
    fn in_root_keeps_every_directory_under_the_root() {
        let paths = Paths::in_root("/tmp/g");
        for dir in [paths.data(), paths.config(), paths.state(), paths.cache()] {
            assert!(dir.starts_with("/tmp/g"), "{}", dir.display());
        }
    }

    #[test]
    fn detected_directories_are_distinct_and_named_after_the_app() {
        let paths = Paths::detect(&AppIdentity::GARGOUILLE).unwrap();
        let dirs = [paths.data(), paths.config(), paths.state(), paths.cache()];
        for (i, dir) in dirs.iter().enumerate() {
            assert!(dir.is_absolute(), "{}", dir.display());
            assert!(
                dirs[i + 1..].iter().all(|other| other != dir),
                "{} twice",
                dir.display()
            );
        }

        let expected = if cfg!(target_os = "macos") {
            "dev.gargouille.Gargouille"
        } else if cfg!(windows) {
            "Gargouille"
        } else {
            "gargouille"
        };
        let named = |dir: &Path| dir.iter().any(|part| part == expected);
        assert!(dirs.iter().all(|dir| named(dir)), "{dirs:?} not under {expected}");
    }
}
