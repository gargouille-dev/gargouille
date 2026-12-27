//! The update state the UI shows, and the work behind it.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use futures::StreamExt as _;
use futures::channel::mpsc;
use gpui_kit::{AppContext as _, Context, EventEmitter, SharedString, Task};

use crate::{AfterQuitting, Package, Release, Updater};

/// How often the app looks for a newer version while it runs.
pub const CHECK_EVERY: Duration = Duration::from_hours(4);

/// Where updating stands. A check that finds nothing changes none of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateStatus {
    /// Nothing to install.
    Idle,
    /// Downloading a newer version.
    Downloading {
        /// The newer version.
        version: String,
        /// How much of it came, when its size is known.
        percent: Option<u8>,
    },
    /// Replacing the app with a newer version.
    Installing {
        /// The newer version.
        version: String,
    },
    /// The newer version runs after a restart.
    Ready {
        /// The newer version.
        version: String,
    },
    /// What the user asked for failed to download or install. A failure of the app's own checks
    /// is only a [`LastCheck`]'s.
    Failed {
        /// The version that could not be installed.
        version: String,
        /// Why.
        error: SharedString,
    },
}

impl UpdateStatus {
    /// The newer version it is about, when there is one.
    #[must_use]
    pub fn version(&self) -> Option<&str> {
        match self {
            Self::Idle => None,
            Self::Downloading { version, .. }
            | Self::Installing { version }
            | Self::Ready { version }
            | Self::Failed { version, .. } => Some(version),
        }
    }
}

/// What a check found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Checked {
    /// The running version is the newest.
    UpToDate,
    /// A newer version.
    Newer(String),
    /// Why it is not known.
    Failed(SharedString),
    /// A newer version, which could not be downloaded or installed.
    NotInstalled {
        /// The newer version.
        version: String,
        /// Why.
        error: SharedString,
    },
}

/// The last check done.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LastCheck {
    /// When it ended.
    pub at: SystemTime,
    /// What it found.
    pub found: Checked,
}

/// The app's updates: it looks for a newer version, downloads it and, where the app can be
/// replaced while it runs, installs it. The restart is the user's.
///
/// One thing at a time: a check asked for while another works is that one.
pub struct UpdateState {
    updater: Arc<dyn Updater>,
    status: UpdateStatus,
    last_check: Option<LastCheck>,
    /// The check or the download going on.
    work: Option<Task<()>>,
    /// The user asked for the work going on: what it finds, and its failure, are told.
    asked: bool,
    /// What runs after a restart: kept should a still newer one fail.
    ready: Option<String>,
    /// Downloaded, to install as the app quits: where it can't be replaced while it runs.
    waiting: Option<Package>,
    /// The version the user wants to hear no more of.
    hidden: Option<String>,
    /// Looking for newer versions while the app runs.
    looking: Option<Task<()>>,
}

/// A check the user asked for ended.
impl EventEmitter<Checked> for UpdateState {}

impl std::fmt::Debug for UpdateState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UpdateState")
            .field("status", &self.status)
            .field("last_check", &self.last_check)
            .finish_non_exhaustive()
    }
}

impl UpdateState {
    /// The state of an app `updater` updates. It checks nothing until asked
    /// ([`UpdateState::check`]) or told to look by itself ([`UpdateState::look`]).
    #[must_use]
    pub fn new(updater: Arc<dyn Updater>) -> Self {
        Self {
            updater,
            status: UpdateStatus::Idle,
            last_check: None,
            work: None,
            asked: false,
            ready: None,
            waiting: None,
            hidden: None,
            looking: None,
        }
    }

    /// Where updating stands.
    #[must_use]
    pub fn status(&self) -> &UpdateStatus {
        &self.status
    }

    /// The last check done, since the app started.
    #[must_use]
    pub fn last_check(&self) -> Option<&LastCheck> {
        self.last_check.as_ref()
    }

    /// Whether it asks the update server now.
    #[must_use]
    pub fn is_checking(&self) -> bool {
        self.work.is_some()
            && !matches!(
                self.status,
                UpdateStatus::Downloading { .. } | UpdateStatus::Installing { .. }
            )
    }

    /// Looks for newer versions by itself, now then every [`CHECK_EVERY`], or stops (what it
    /// already downloads goes on).
    pub fn look(&mut self, automatically: bool, cx: &mut Context<Self>) {
        if automatically == self.looking.is_some() {
            return;
        }
        self.looking = automatically.then(|| {
            cx.spawn(async move |this, cx| {
                while this.update(cx, |this, cx| this.start(false, cx)).is_ok() {
                    cx.background_executor().timer(CHECK_EVERY).await;
                }
            })
        });
    }

    /// What to show of it: nothing to install, or a version the user hid, is nothing.
    #[must_use]
    pub fn notice(&self) -> Option<&UpdateStatus> {
        let version = self.status.version()?;
        (self.hidden.as_deref() != Some(version)).then_some(&self.status)
    }

    /// Shows nothing more of the version it is about, until the user asks or a newer one comes. It
    /// is installed all the same.
    pub fn hide(&mut self, cx: &mut Context<Self>) {
        self.hidden = self.status.version().map(str::to_owned);
        cx.notify();
    }

    /// The user asks for a newer version: it is downloaded too, and what was found is told
    /// ([`Checked`] as an event).
    pub fn check(&mut self, cx: &mut Context<Self>) {
        // Shown again at once, even when a check already works and this one waits for it.
        if self.hidden.take().is_some() {
            cx.notify();
        }
        self.start(true, cx);
    }

    fn start(&mut self, asked: bool, cx: &mut Context<Self>) {
        if self.work.is_some() {
            self.asked |= asked;
            // The check is over and found a newer version: told now, there is no other event.
            if asked
                && let UpdateStatus::Downloading { version, .. } | UpdateStatus::Installing { version } = &self.status
            {
                cx.emit(Checked::Newer(version.clone()));
            }
            return;
        }
        self.asked = asked;
        let updater = Arc::clone(&self.updater);
        self.work = Some(cx.spawn(async move |this, cx| {
            let checking = Arc::clone(&updater);
            let found = cx.background_spawn(async move { checking.check() }).await;
            // The entity may be gone; then nobody is left to update for.
            let Ok(Some(release)) = this.update(cx, |this, cx| this.checked(found, cx)) else {
                return;
            };
            let (progress, mut downloaded) = mpsc::unbounded();
            let downloading = {
                let (updater, release) = (Arc::clone(&updater), release.clone());
                cx.background_spawn(async move {
                    updater.download(&release, &move |percent| {
                        let _ = progress.unbounded_send(percent);
                    })
                })
            };
            while let Some(percent) = downloaded.next().await {
                let version = release.version.clone();
                let status = UpdateStatus::Downloading {
                    version,
                    percent: Some(percent),
                };
                if this.update(cx, |this, cx| this.set(status, cx)).is_err() {
                    return;
                }
            }
            let package = match downloading.await {
                Ok(package) => package,
                Err(error) => {
                    let _ = this.update(cx, |this, cx| this.failed(&release, &error, cx));
                    return;
                }
            };
            if !updater.replaces_running_app() {
                let _ = this.update(cx, |this, cx| {
                    this.waiting = Some(package);
                    this.ready(&release, cx);
                });
                return;
            }
            let version = release.version.clone();
            let installing = UpdateStatus::Installing { version };
            if this.update(cx, |this, cx| this.set(installing, cx)).is_err() {
                return;
            }
            let installed = cx.background_spawn(async move { updater.install(package, true) }).await;
            let _ = this.update(cx, |this, cx| match installed {
                Ok(()) => this.ready(&release, cx),
                Err(error) => this.failed(&release, &error, cx),
            });
        }));
        cx.notify();
    }

    /// The check ended: the release to download, when it is newer than what runs and than what
    /// waits for the restart.
    fn checked(&mut self, found: anyhow::Result<Option<Release>>, cx: &mut Context<Self>) -> Option<Release> {
        let (checked, release) = match found {
            // What waits for the restart is as new, or newer (a release pulled): that one holds.
            Ok(Some(release)) => match &self.ready {
                Some(ready) if !newer(&release.version, ready) => (Checked::Newer(ready.clone()), None),
                _ => (Checked::Newer(release.version.clone()), Some(release)),
            },
            Ok(None) => (Checked::UpToDate, None),
            Err(error) => {
                tracing::info!("cannot check for updates: {error:#}");
                (Checked::Failed(format!("{error:#}").into()), None)
            }
        };
        self.remember(checked.clone());
        if let Some(release) = &release {
            self.status = UpdateStatus::Downloading {
                version: release.version.clone(),
                percent: None,
            };
        } else {
            self.work = None;
            // An older failure is over: this check says what holds.
            if matches!(self.status, UpdateStatus::Failed { .. }) {
                self.status = UpdateStatus::Idle;
            }
        }
        if self.asked {
            cx.emit(checked);
        }
        cx.notify();
        release
    }

    fn set(&mut self, status: UpdateStatus, cx: &mut Context<Self>) {
        self.status = status;
        cx.notify();
    }

    fn ready(&mut self, release: &Release, cx: &mut Context<Self>) {
        self.work = None;
        let version = release.version.clone();
        // The end-to-end test waits for this line (xtask, `update_e2e`).
        tracing::info!("{version} is ready: it runs after a restart");
        self.ready = Some(version.clone());
        self.set(UpdateStatus::Ready { version }, cx);
    }

    fn failed(&mut self, release: &Release, error: &anyhow::Error, cx: &mut Context<Self>) {
        self.work = None;
        let error: SharedString = format!("{error:#}").into();
        let version = release.version.clone();
        tracing::warn!("cannot update to {version}: {error}");
        let not_installed = Checked::NotInstalled {
            version: version.clone(),
            error: error.clone(),
        };
        self.remember(not_installed.clone());
        let status = match self.ready.clone() {
            Some(ready) => {
                // What waits stays, so the status doesn't show the failure: it is told.
                if self.asked {
                    cx.emit(not_installed);
                }
                UpdateStatus::Ready { version: ready }
            }
            None if self.asked => UpdateStatus::Failed { version, error },
            None => UpdateStatus::Idle,
        };
        self.set(status, cx);
    }

    fn remember(&mut self, found: Checked) {
        self.last_check = Some(LastCheck {
            at: SystemTime::now(),
            found,
        });
    }

    /// The app quits: leaves what waits for that to `after`, the app started again after it when
    /// `start_again`. Nothing where the app was replaced while it ran.
    pub fn leave_to(&mut self, after: &AfterQuitting, start_again: bool) {
        if let Some(package) = self.waiting.take() {
            after.leave(Arc::clone(&self.updater), package, start_again);
        }
    }

    /// Whether the app has to quit for the version ready to be installed.
    #[must_use]
    pub fn waits_for_quitting(&self) -> bool {
        self.waiting.is_some()
    }
}

/// Whether `version` is newer than `than`. Versions that are not semver are only told apart.
fn newer(version: &str, than: &str) -> bool {
    match (semver::Version::parse(version), semver::Version::parse(than)) {
        (Ok(version), Ok(than)) => version > than,
        _ => version != than,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::Mutex;

    use gpui_kit::{Entity, TestAppContext};

    use super::*;

    /// Answers each call with the next answer the test gave it. It never blocks: gpui's test
    /// scheduler runs background work on the test thread.
    #[derive(Default)]
    struct Fake {
        checks: Mutex<VecDeque<Result<Option<&'static str>, &'static str>>>,
        downloads: Mutex<VecDeque<Result<(), &'static str>>>,
        installed: Mutex<Vec<String>>,
        /// As on Windows: the app has to quit first.
        replaced_after_quitting: bool,
    }

    impl Updater for Fake {
        fn check(&self) -> anyhow::Result<Option<Release>> {
            let answer = self.checks.lock().unwrap().pop_front().expect("a check not expected");
            let found = answer.map_err(anyhow::Error::msg)?;
            Ok(found.map(|version| Release::new(version, None, Arc::new(()))))
        }

        fn download(&self, release: &Release, progress: &dyn Fn(u8)) -> anyhow::Result<Package> {
            progress(50);
            let answer = self.downloads.lock().unwrap().pop_front().unwrap_or(Ok(()));
            answer.map_err(anyhow::Error::msg)?;
            Ok(Package::new(release.clone(), vec![1, 2, 3]))
        }

        fn install(&self, package: Package, _: bool) -> anyhow::Result<()> {
            self.installed.lock().unwrap().push(package.release().version.clone());
            Ok(())
        }

        fn replaces_running_app(&self) -> bool {
            !self.replaced_after_quitting
        }
    }

    /// What a test follows, in order.
    type Seen<T> = Arc<Mutex<Vec<T>>>;
    type Checks<'a> = &'a [Result<Option<&'static str>, &'static str>];

    fn updating(cx: &mut TestAppContext, checks: Checks<'_>, fake: Fake) -> (Entity<UpdateState>, Arc<Fake>) {
        fake.checks.lock().unwrap().extend(checks.iter().copied());
        let fake = Arc::new(fake);
        let updater: Arc<dyn Updater> = Arc::clone(&fake) as Arc<dyn Updater>;
        (cx.new(|_| UpdateState::new(updater)), fake)
    }

    /// Every status `state` goes through, and what is told of the checks asked for.
    fn followed(state: &Entity<UpdateState>, cx: &mut TestAppContext) -> (Seen<UpdateStatus>, Seen<Checked>) {
        let (statuses, told) = (Seen::<UpdateStatus>::default(), Seen::<Checked>::default());
        let (seen, heard) = (Arc::clone(&statuses), Arc::clone(&told));
        cx.update(|cx| {
            cx.observe(state, move |state, cx| {
                let status = state.read(cx).status().clone();
                let mut seen = seen.lock().unwrap();
                if seen.last() != Some(&status) {
                    seen.push(status);
                }
            })
            .detach();
            cx.subscribe(state, move |_, checked: &Checked, _| {
                heard.lock().unwrap().push(checked.clone());
            })
            .detach();
        });
        (statuses, told)
    }

    fn status(state: &Entity<UpdateState>, cx: &mut TestAppContext) -> UpdateStatus {
        state.read_with(cx, |state, _| state.status().clone())
    }

    fn last(state: &Entity<UpdateState>, cx: &mut TestAppContext) -> Option<Checked> {
        state.read_with(cx, |state, _| state.last_check().map(|check| check.found.clone()))
    }

    fn ready(version: &str) -> UpdateStatus {
        UpdateStatus::Ready {
            version: version.to_owned(),
        }
    }

    #[gpui_kit::test]
    fn a_newer_version_is_downloaded_and_installed(cx: &mut TestAppContext) {
        let (state, fake) = updating(cx, &[Ok(Some("0.0.2"))], Fake::default());
        let (statuses, told) = followed(&state, cx);
        state.update(cx, UpdateState::check);
        assert!(state.read_with(cx, |state, _| state.is_checking()));
        cx.run_until_parked();

        assert_eq!(status(&state, cx), ready("0.0.2"));
        assert_eq!(*fake.installed.lock().unwrap(), ["0.0.2"]);
        assert_eq!(last(&state, cx), Some(Checked::Newer("0.0.2".into())));
        assert_eq!(*told.lock().unwrap(), [Checked::Newer("0.0.2".into())]);
        let version = || "0.0.2".to_owned();
        let statuses = statuses.lock().unwrap();
        for step in [
            UpdateStatus::Downloading {
                version: version(),
                percent: Some(50),
            },
            UpdateStatus::Installing { version: version() },
        ] {
            assert!(statuses.contains(&step), "{step:?} in {statuses:?}");
        }
    }

    #[gpui_kit::test]
    fn where_the_app_must_quit_first_the_package_waits(cx: &mut TestAppContext) {
        let fake = Fake {
            replaced_after_quitting: true,
            ..Fake::default()
        };
        let (state, fake) = updating(cx, &[Ok(Some("0.0.2"))], fake);
        state.update(cx, UpdateState::check);
        cx.run_until_parked();

        assert_eq!(status(&state, cx), ready("0.0.2"));
        assert!(fake.installed.lock().unwrap().is_empty(), "nothing replaced yet");
        assert!(state.read_with(cx, |state, _| state.waits_for_quitting()));

        let after = AfterQuitting::default();
        state.update(cx, |state, _| state.leave_to(&after, false));
        assert!(fake.installed.lock().unwrap().is_empty(), "the app still runs");
        after.install().unwrap();
        assert_eq!(*fake.installed.lock().unwrap(), ["0.0.2"]);
        after.install().unwrap();
        assert_eq!(fake.installed.lock().unwrap().len(), 1, "once");
    }

    #[gpui_kit::test]
    fn it_looks_by_itself_until_told_not_to(cx: &mut TestAppContext) {
        let (state, fake) = updating(cx, &[Ok(None), Ok(None)], Fake::default());
        let (_, told) = followed(&state, cx);
        state.update(cx, |state, cx| state.look(true, cx));
        cx.run_until_parked();
        assert_eq!(fake.checks.lock().unwrap().len(), 1, "at once");
        assert_eq!(last(&state, cx), Some(Checked::UpToDate));
        cx.executor().advance_clock(CHECK_EVERY);
        cx.run_until_parked();
        assert_eq!(fake.checks.lock().unwrap().len(), 0, "then again");

        // A check more would panic: none is expected.
        state.update(cx, |state, cx| state.look(false, cx));
        cx.executor().advance_clock(CHECK_EVERY * 3);
        cx.run_until_parked();
        assert!(told.lock().unwrap().is_empty(), "nobody asked");
    }

    #[gpui_kit::test]
    fn its_own_failures_are_quiet_and_those_asked_for_are_told(cx: &mut TestAppContext) {
        let fake = Fake {
            downloads: Mutex::new([Err("offline"), Err("signature mismatch")].into()),
            ..Fake::default()
        };
        let checks = [
            Err("no network"),
            Ok(Some("0.0.2")),
            Err("no network"),
            Ok(Some("0.0.2")),
            Ok(None),
        ];
        let (state, _) = updating(cx, &checks, fake);
        let (_, told) = followed(&state, cx);

        state.update(cx, |state, cx| state.look(true, cx));
        cx.run_until_parked();
        assert_eq!(status(&state, cx), UpdateStatus::Idle);
        assert_eq!(
            last(&state, cx),
            Some(Checked::Failed("no network".into())),
            "kept for the menu"
        );
        cx.executor().advance_clock(CHECK_EVERY);
        cx.run_until_parked();
        assert_eq!(status(&state, cx), UpdateStatus::Idle, "a download failing too");
        assert_eq!(
            last(&state, cx),
            Some(Checked::NotInstalled {
                version: "0.0.2".into(),
                error: "offline".into()
            })
        );
        assert!(told.lock().unwrap().is_empty());

        state.update(cx, UpdateState::check);
        cx.run_until_parked();
        assert_eq!(*told.lock().unwrap(), [Checked::Failed("no network".into())]);
        state.update(cx, UpdateState::check);
        cx.run_until_parked();
        assert_eq!(
            status(&state, cx),
            UpdateStatus::Failed {
                version: "0.0.2".into(),
                error: "signature mismatch".into()
            }
        );
        state.update(cx, UpdateState::check);
        cx.run_until_parked();
        assert_eq!(
            status(&state, cx),
            UpdateStatus::Idle,
            "over once a check says otherwise"
        );
    }

    #[gpui_kit::test]
    fn a_version_waiting_for_the_restart_is_replaced_only_by_a_newer_one(cx: &mut TestAppContext) {
        let fake = Fake {
            downloads: Mutex::new([Ok(()), Err("offline"), Ok(())].into()),
            ..Fake::default()
        };
        let checks = [
            Ok(Some("0.0.2")),
            Ok(Some("0.0.2")),
            Ok(Some("0.0.3")),
            Ok(Some("0.0.3")),
        ];
        let (state, fake) = updating(cx, &checks, fake);
        for (expected, installed) in [
            ("0.0.2", vec!["0.0.2"]),
            // The same again: not downloaded twice.
            ("0.0.2", vec!["0.0.2"]),
            // A newer one that fails leaves what waits.
            ("0.0.2", vec!["0.0.2"]),
            ("0.0.3", vec!["0.0.2", "0.0.3"]),
        ] {
            state.update(cx, UpdateState::check);
            cx.run_until_parked();
            assert_eq!(status(&state, cx), ready(expected));
            assert_eq!(*fake.installed.lock().unwrap(), installed);
        }
    }

    #[gpui_kit::test]
    fn a_newer_one_failing_over_what_waits_is_told(cx: &mut TestAppContext) {
        let fake = Fake {
            downloads: Mutex::new([Ok(()), Err("offline")].into()),
            ..Fake::default()
        };
        let (state, _) = updating(cx, &[Ok(Some("0.0.2")), Ok(Some("0.0.3"))], fake);
        let (_, told) = followed(&state, cx);
        state.update(cx, UpdateState::check);
        cx.run_until_parked();
        state.update(cx, UpdateState::check);
        cx.run_until_parked();
        assert_eq!(status(&state, cx), ready("0.0.2"));
        let failed = Checked::NotInstalled {
            version: "0.0.3".into(),
            error: "offline".into(),
        };
        assert_eq!(
            *told.lock().unwrap(),
            [Checked::Newer("0.0.2".into()), Checked::Newer("0.0.3".into()), failed]
        );
    }

    #[gpui_kit::test]
    fn an_older_one_than_what_waits_is_left(cx: &mut TestAppContext) {
        let (state, fake) = updating(cx, &[Ok(Some("0.0.3")), Ok(Some("0.0.2"))], Fake::default());
        let (_, told) = followed(&state, cx);
        state.update(cx, UpdateState::check);
        cx.run_until_parked();
        state.update(cx, UpdateState::check);
        cx.run_until_parked();
        assert_eq!(status(&state, cx), ready("0.0.3"));
        assert_eq!(*fake.installed.lock().unwrap(), ["0.0.3"]);
        assert_eq!(told.lock().unwrap().last(), Some(&Checked::Newer("0.0.3".into())));
    }

    #[gpui_kit::test]
    fn asking_while_it_downloads_tells_what_it_downloads(cx: &mut TestAppContext) {
        // No check expected: the one the app did is over, and found 0.0.2.
        let (state, _) = updating(cx, &[], Fake::default());
        let (_, told) = followed(&state, cx);
        state.update(cx, |state, _| {
            state.work = Some(Task::ready(()));
            state.status = UpdateStatus::Downloading {
                version: "0.0.2".into(),
                percent: Some(10),
            };
        });
        state.update(cx, UpdateState::check);
        assert_eq!(*told.lock().unwrap(), [Checked::Newer("0.0.2".into())]);
        assert!(state.read_with(cx, |state, _| state.asked), "its failure is told too");
    }

    #[gpui_kit::test]
    fn a_version_hidden_shows_no_more_until_asked_or_a_newer_one(cx: &mut TestAppContext) {
        let checks = [Ok(Some("0.0.2")), Ok(Some("0.0.3")), Ok(Some("0.0.3"))];
        let (state, _) = updating(cx, &checks, Fake::default());
        let notice = |cx: &mut TestAppContext| state.read_with(cx, |state, _| state.notice().cloned());
        assert_eq!(notice(cx), None, "nothing to say");
        state.update(cx, |state, cx| state.look(true, cx));
        cx.run_until_parked();
        assert_eq!(notice(cx), Some(ready("0.0.2")));
        state.update(cx, UpdateState::hide);
        assert_eq!(notice(cx), None);
        assert_eq!(status(&state, cx), ready("0.0.2"), "it is there all the same");

        cx.executor().advance_clock(CHECK_EVERY);
        cx.run_until_parked();
        assert_eq!(notice(cx), Some(ready("0.0.3")), "a newer one");
        state.update(cx, UpdateState::hide);
        state.update(cx, UpdateState::check);
        cx.run_until_parked();
        assert_eq!(notice(cx), Some(ready("0.0.3")), "asked");
    }

    #[gpui_kit::test]
    fn a_version_hidden_shows_at_once_when_asked_during_a_check(cx: &mut TestAppContext) {
        let (state, _) = updating(cx, &[Ok(Some("0.0.2"))], Fake::default());
        state.update(cx, UpdateState::check);
        cx.run_until_parked();
        state.update(cx, UpdateState::hide);
        let notified = Arc::new(Mutex::new(0));
        let counted = Arc::clone(&notified);
        cx.update(|cx| cx.observe(&state, move |_, _| *counted.lock().unwrap() += 1).detach());
        // A check of the app's own works, and the user's waits for it.
        state.update(cx, |state, _| state.work = Some(Task::ready(())));
        state.update(cx, UpdateState::check);
        assert_eq!(
            state.read_with(cx, |state, _| state.notice().cloned()),
            Some(ready("0.0.2"))
        );
        assert_eq!(*notified.lock().unwrap(), 1, "the title bar draws it again");
    }

    #[gpui_kit::test]
    fn asking_while_it_looks_waits_for_the_same_check(cx: &mut TestAppContext) {
        let (state, _) = updating(cx, &[Ok(None)], Fake::default());
        let (_, told) = followed(&state, cx);
        state.update(cx, |state, cx| state.look(true, cx));
        state.update(cx, UpdateState::check);
        cx.run_until_parked();
        assert_eq!(*told.lock().unwrap(), [Checked::UpToDate], "one check, told");
    }
}
