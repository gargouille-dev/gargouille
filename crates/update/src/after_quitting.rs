//! Installing a version once the app has quit, where it can't be replaced while it runs (Windows).

use std::sync::{Arc, Mutex, PoisonError};

use crate::{Package, Updater};

/// What the app leaves to install once it has quit: put by the app as it quits
/// ([`AfterQuitting::leave`]), done by `main` when its event loop has ended
/// ([`AfterQuitting::install`]), everything written by then.
///
/// Where the system ends the app (the session closing), the event loop never hands back: nothing is
/// installed, and nothing holds the shutdown up. The next start downloads it again.
#[derive(Clone, Default)]
pub struct AfterQuitting(Arc<Mutex<Option<Left>>>);

struct Left {
    updater: Arc<dyn Updater>,
    package: Package,
    start_again: bool,
}

impl std::fmt::Debug for AfterQuitting {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("AfterQuitting").finish_non_exhaustive()
    }
}

impl AfterQuitting {
    /// Leaves `package` for `updater` to install, the app started again after it when
    /// `start_again`.
    pub fn leave(&self, updater: Arc<dyn Updater>, package: Package, start_again: bool) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(Left {
            updater,
            package,
            start_again,
        });
    }

    /// Installs what was left, if anything. On Windows this process then exits.
    ///
    /// # Errors
    ///
    /// When the installation fails.
    pub fn install(&self) -> anyhow::Result<()> {
        let left = self.0.lock().unwrap_or_else(PoisonError::into_inner).take();
        let Some(left) = left else { return Ok(()) };
        tracing::info!(
            "installing {} now that the app has quit",
            left.package.release().version
        );
        left.updater.install(left.package, left.start_again)
    }
}
