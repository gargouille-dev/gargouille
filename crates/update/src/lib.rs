//! Gargouille updating itself (docs/updates.md).
//!
//! [`UpdateState`] is what the UI shows and drives; it runs an [`Updater`] on a background
//! thread. The real one, [`PackagerUpdater`], is cargo-packager's, behind the `self-update`
//! feature; tests pass a fake.

mod after_quitting;
mod channel;
#[cfg(feature = "self-update")]
mod packager;
mod state;

use std::any::Any;
use std::fmt;
use std::sync::Arc;

pub use after_quitting::AfterQuitting;
pub use channel::Channel;
#[cfg(feature = "self-update")]
pub use packager::PackagerUpdater;
pub use state::{CHECK_EVERY, Checked, LastCheck, UpdateState, UpdateStatus};

/// How this copy of the app gets its new versions.
#[derive(Clone)]
pub enum Updates {
    /// It updates itself.
    Itself(Arc<dyn Updater>),
    /// It would, but can't be replaced where it is.
    Blocked(Blocked),
    /// A package manager does, with everything else: the command that does it now.
    Command(&'static str),
    /// Nobody does: it was built from source.
    Nobody,
}

/// Why the app can't replace itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Blocked {
    /// It runs from a read-only place: its disk image, or the copy macOS runs of an app just
    /// downloaded.
    ReadOnly,
    /// This user may not change it: someone else installed it.
    NotAllowed,
}

impl fmt::Debug for Updates {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Itself(_) => f.write_str("Itself"),
            Self::Blocked(why) => f.debug_tuple("Blocked").field(why).finish(),
            Self::Command(command) => f.debug_tuple("Command").field(command).finish(),
            Self::Nobody => f.write_str("Nobody"),
        }
    }
}

/// Checks for a newer version and installs it. Methods block: [`UpdateState`] calls them off
/// the UI thread.
pub trait Updater: Send + Sync {
    /// The newest release, when it is newer than the running app.
    ///
    /// # Errors
    ///
    /// When the manifest cannot be fetched or read.
    fn check(&self) -> anyhow::Result<Option<Release>>;

    /// Downloads `release` and verifies its signature. `progress` is told how much of it came, in
    /// percent, each time that changes; never when its size is not known.
    ///
    /// # Errors
    ///
    /// When the download fails, or the signature is not the release key's for that version.
    fn download(&self, release: &Release, progress: &dyn Fn(u8)) -> anyhow::Result<Package>;

    /// Installs `package`. On Windows its installer replaces the app, and this process exits: with
    /// its progress shown, then the app started, when `start_again`; unseen, nothing started,
    /// otherwise. Elsewhere the app is only replaced: what runs decides.
    ///
    /// # Errors
    ///
    /// When the installation fails.
    fn install(&self, package: Package, start_again: bool) -> anyhow::Result<()>;

    /// Whether the app can be replaced while it runs, what runs staying as it is until a restart.
    /// Otherwise it has to quit first.
    fn replaces_running_app(&self) -> bool;
}

/// A release downloaded, its signature verified. Not `Clone`: it holds the whole installer.
pub struct Package {
    release: Release,
    bytes: Vec<u8>,
}

impl Package {
    /// `release` as downloaded by the [`Updater`] that found it, once verified.
    #[must_use]
    pub fn new(release: Release, bytes: Vec<u8>) -> Self {
        Self { release, bytes }
    }

    /// The release it installs.
    #[must_use]
    pub fn release(&self) -> &Release {
        &self.release
    }

    /// The release and the package's content.
    #[must_use]
    pub fn into_parts(self) -> (Release, Vec<u8>) {
        (self.release, self.bytes)
    }
}

impl fmt::Debug for Package {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Package")
            .field("release", &self.release)
            .field("bytes", &self.bytes.len())
            .finish()
    }
}

/// A release newer than the running app.
#[derive(Clone)]
pub struct Release {
    /// Its version.
    pub version: String,
    /// Its notes, when the manifest has some.
    pub notes: Option<String>,
    /// What the [`Updater`] that found it needs to install it.
    handle: Arc<dyn Any + Send + Sync>,
}

impl Release {
    /// A release found by an [`Updater`], which keeps what it needs in `handle`.
    pub fn new(version: impl Into<String>, notes: Option<String>, handle: Arc<dyn Any + Send + Sync>) -> Self {
        Self {
            version: version.into(),
            notes,
            handle,
        }
    }

    /// What the [`Updater`] stored, when it is a `T`.
    #[must_use]
    pub fn handle<T: Any + Send + Sync>(&self) -> Option<&T> {
        self.handle.downcast_ref()
    }
}

impl fmt::Debug for Release {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Release")
            .field("version", &self.version)
            .field("notes", &self.notes)
            .finish_non_exhaustive()
    }
}
