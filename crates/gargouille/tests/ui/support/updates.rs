//! The app updating itself, from nowhere: what each check finds is the test's.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use gargouille::Setup;
use gargouille_update::{Package, Release, Updater, Updates};

use super::{Fake, SOURCES, TempDir, setup};

/// An updater whose checks find `checks`, one after the other, then nothing newer.
#[derive(Default)]
pub struct FakeUpdater {
    pub checks: Mutex<VecDeque<Result<&'static str, &'static str>>>,
    /// Why the next download fails.
    pub download_fails: Mutex<Option<&'static str>>,
    pub installed: Mutex<Vec<String>>,
    /// The last one was to be started once installed.
    pub started_again: AtomicBool,
    /// As on Windows: the app has to quit to be replaced.
    pub replaced_after_quitting: bool,
}

impl Updater for FakeUpdater {
    fn check(&self) -> anyhow::Result<Option<Release>> {
        match self.checks.lock().unwrap().pop_front() {
            Some(Ok(version)) => Ok(Some(Release::new(version, None, Arc::new(())))),
            Some(Err(error)) => Err(anyhow::Error::msg(error)),
            None => Ok(None),
        }
    }

    fn download(&self, release: &Release, progress: &dyn Fn(u8)) -> anyhow::Result<Package> {
        progress(45);
        match self.download_fails.lock().unwrap().take() {
            Some(error) => Err(anyhow::Error::msg(error)),
            None => Ok(Package::new(release.clone(), Vec::new())),
        }
    }

    fn install(&self, package: Package, start_again: bool) -> anyhow::Result<()> {
        self.installed.lock().unwrap().push(package.release().version.clone());
        self.started_again.store(start_again, Ordering::SeqCst);
        Ok(())
    }

    fn replaces_running_app(&self) -> bool {
        !self.replaced_after_quitting
    }
}

/// [`setup`], the app updating itself with `updater`.
pub fn setup_updating(dir: &TempDir, fake: &Arc<Fake>, updater: &Arc<FakeUpdater>) -> Arc<Setup> {
    let mut setup = Arc::try_unwrap(setup(dir, fake, SOURCES)).ok().unwrap();
    setup.updates = Updates::Itself(Arc::clone(updater) as Arc<dyn Updater>);
    Arc::new(setup)
}
