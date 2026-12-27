//! Gargouille updating itself (docs/updates.md).
//!
//! [`UpdateState`] is what the UI shows and drives; it runs an [`Updater`] on a background
//! thread. The real one, [`PackagerUpdater`], is cargo-packager's, behind the `self-update`
//! feature; tests pass a fake.

mod channel;
#[cfg(feature = "self-update")]
mod packager;
mod state;

use std::any::Any;
use std::fmt;
use std::sync::Arc;

pub use channel::Channel;
#[cfg(feature = "self-update")]
pub use packager::PackagerUpdater;
pub use state::{UpdateState, UpdateStatus};

/// How this copy of the app gets its new versions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Updates {
    /// It updates itself.
    Itself,
    /// A package manager does, with everything else: the command that does it now.
    Command(&'static str),
    /// Nobody does: it was built from source.
    Nobody,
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

    /// Downloads `release`, verifies its signature and installs it. On Windows the installer
    /// replaces the app, and this process exits.
    ///
    /// # Errors
    ///
    /// When the download, the signature or the installation fails.
    fn install(&self, release: &Release) -> anyhow::Result<()>;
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
