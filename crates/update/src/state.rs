//! What the UI shows about updates, and the work behind it.

use std::sync::Arc;

use gpui_kit::{AppContext as _, Context, SharedString, Task};

use crate::{Release, Updater};

/// Where updating stands.
#[derive(Debug, Clone)]
pub enum UpdateStatus {
    /// This installation does not update itself; the reason is shown as is.
    Unavailable(SharedString),
    /// Nothing checked yet.
    Idle,
    /// Asking the update server.
    Checking,
    /// The running version is the newest.
    UpToDate,
    /// A newer release can be installed.
    Available(Release),
    /// Downloading, verifying and installing.
    Installing(Release),
    /// Installed; the app runs it after a restart.
    ReadyToRestart(Release),
    /// The last check or installation failed.
    Failed(SharedString),
}

/// The update state of the app. It owns its background work: a new request replaces (cancels)
/// the running one, and a result arriving for a replaced request is dropped.
pub struct UpdateState {
    updater: Option<Arc<dyn Updater>>,
    status: UpdateStatus,
    request: u64,
    task: Option<Task<()>>,
}

impl std::fmt::Debug for UpdateState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UpdateState")
            .field("status", &self.status)
            .field("request", &self.request)
            .finish_non_exhaustive()
    }
}

impl UpdateState {
    /// The state for `updater`, or for an installation that does not update itself (`Err`, with
    /// the reason to show).
    #[must_use]
    pub fn new(updater: Result<Arc<dyn Updater>, SharedString>) -> Self {
        let (updater, status) = match updater {
            Ok(updater) => (Some(updater), UpdateStatus::Idle),
            Err(reason) => (None, UpdateStatus::Unavailable(reason)),
        };
        Self {
            updater,
            status,
            request: 0,
            task: None,
        }
    }

    /// Where updating stands.
    #[must_use]
    pub fn status(&self) -> &UpdateStatus {
        &self.status
    }

    /// Asks the update server for a newer release. Does nothing while a release is being
    /// installed: the installation cannot be stopped, and its outcome must be shown.
    pub fn check(&mut self, cx: &mut Context<Self>) {
        let Some(updater) = self.updater.clone() else {
            return;
        };
        if matches!(self.status, UpdateStatus::Installing(_)) {
            return;
        }
        self.run(UpdateStatus::Checking, cx, move || {
            Ok(match updater.check()? {
                Some(release) => UpdateStatus::Available(release),
                None => UpdateStatus::UpToDate,
            })
        });
    }

    /// Installs the available release. Does nothing when none is available.
    pub fn install(&mut self, cx: &mut Context<Self>) {
        let (Some(updater), UpdateStatus::Available(release)) = (self.updater.clone(), &self.status) else {
            return;
        };
        let release = release.clone();
        self.run(UpdateStatus::Installing(release.clone()), cx, move || {
            updater.install(&release)?;
            Ok(UpdateStatus::ReadyToRestart(release))
        });
    }

    /// Restarts into the installed release.
    pub fn restart(&self, cx: &mut Context<Self>) {
        if matches!(self.status, UpdateStatus::ReadyToRestart(_)) {
            cx.restart();
        }
    }

    /// Shows `pending`, runs `work` off the UI thread, then shows its outcome, unless another
    /// request replaced this one meanwhile.
    fn run(
        &mut self,
        pending: UpdateStatus,
        cx: &mut Context<Self>,
        work: impl FnOnce() -> anyhow::Result<UpdateStatus> + Send + 'static,
    ) {
        self.request += 1;
        let request = self.request;
        self.status = pending;
        cx.notify();
        let work = cx.background_spawn(async move { work() });
        self.task = Some(cx.spawn(async move |this, cx| {
            let outcome = work.await;
            // The entity may be gone; then nobody is left to show the outcome to.
            let _ = this.update(cx, |this, cx| {
                if this.request != request {
                    return;
                }
                this.status = outcome.unwrap_or_else(|error| UpdateStatus::Failed(format!("{error:#}").into()));
                this.task = None;
                cx.notify();
            });
        }));
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::sync::mpsc::{Receiver, Sender, channel};

    use gpui_kit::{Entity, TestAppContext};

    use super::*;

    /// Answers each call with the next answer the test sent. It never blocks: gpui's test
    /// scheduler runs background work on the test thread.
    struct Fake {
        answers: Mutex<Receiver<anyhow::Result<Option<&'static str>>>>,
    }

    impl Updater for Fake {
        fn check(&self) -> anyhow::Result<Option<Release>> {
            let answer = self.answers.lock().unwrap().try_recv()?;
            Ok(answer?.map(|version| Release::new(version, None, Arc::new(()))))
        }

        fn install(&self, _release: &Release) -> anyhow::Result<()> {
            self.answers.lock().unwrap().try_recv()?.map(|_| ())
        }
    }

    fn state(cx: &mut TestAppContext) -> (Entity<UpdateState>, Sender<anyhow::Result<Option<&'static str>>>) {
        let (send, answers) = channel();
        let fake: Arc<dyn Updater> = Arc::new(Fake {
            answers: Mutex::new(answers),
        });
        (cx.new(|_| UpdateState::new(Ok(fake))), send)
    }

    fn status(state: &Entity<UpdateState>, cx: &mut TestAppContext) -> String {
        state.read_with(cx, |state, _| format!("{:?}", state.status()))
    }

    #[gpui_kit::test]
    fn a_check_finds_a_release_and_installs_it(cx: &mut TestAppContext) {
        let (state, answer) = state(cx);
        assert_eq!(status(&state, cx), "Idle");

        state.update(cx, UpdateState::check);
        assert_eq!(status(&state, cx), "Checking");
        answer.send(Ok(Some("0.0.2"))).unwrap();
        cx.run_until_parked();
        assert!(status(&state, cx).starts_with("Available(Release { version: \"0.0.2\""));

        state.update(cx, UpdateState::install);
        assert!(status(&state, cx).starts_with("Installing("));
        answer.send(Ok(None)).unwrap();
        cx.run_until_parked();
        assert!(status(&state, cx).starts_with("ReadyToRestart("));
    }

    #[gpui_kit::test]
    fn checking_during_an_installation_does_not_hide_it(cx: &mut TestAppContext) {
        let (state, answer) = state(cx);
        state.update(cx, UpdateState::check);
        answer.send(Ok(Some("0.0.2"))).unwrap();
        cx.run_until_parked();
        state.update(cx, UpdateState::install);

        state.update(cx, UpdateState::check);

        assert!(status(&state, cx).starts_with("Installing("), "{}", status(&state, cx));
        answer.send(Ok(None)).unwrap();
        cx.run_until_parked();
        assert!(status(&state, cx).starts_with("ReadyToRestart("));
    }

    #[gpui_kit::test]
    fn no_newer_release_is_up_to_date(cx: &mut TestAppContext) {
        let (state, answer) = state(cx);
        state.update(cx, UpdateState::check);
        answer.send(Ok(None)).unwrap();
        cx.run_until_parked();
        assert_eq!(status(&state, cx), "UpToDate");
    }

    #[gpui_kit::test]
    fn a_failure_is_shown_with_its_reason(cx: &mut TestAppContext) {
        let (state, answer) = state(cx);
        state.update(cx, UpdateState::check);
        answer.send(Err(anyhow::anyhow!("signature mismatch"))).unwrap();
        cx.run_until_parked();
        assert_eq!(status(&state, cx), "Failed(\"signature mismatch\")");
    }

    #[gpui_kit::test]
    fn checking_again_replaces_the_previous_outcome(cx: &mut TestAppContext) {
        let (state, answer) = state(cx);
        state.update(cx, UpdateState::check);
        answer.send(Ok(Some("0.0.2"))).unwrap();
        cx.run_until_parked();
        state.update(cx, UpdateState::check);
        assert_eq!(status(&state, cx), "Checking");
        answer.send(Ok(None)).unwrap();
        cx.run_until_parked();
        assert_eq!(status(&state, cx), "UpToDate");
    }

    #[gpui_kit::test]
    fn an_installation_that_does_not_update_itself_stays_unavailable(cx: &mut TestAppContext) {
        let state = cx.new(|_| UpdateState::new(Err("dnf updates Gargouille".into())));
        state.update(cx, UpdateState::check);
        cx.run_until_parked();
        assert_eq!(status(&state, cx), "Unavailable(\"dnf updates Gargouille\")");
    }

    #[gpui_kit::test]
    fn install_without_an_available_release_does_nothing(cx: &mut TestAppContext) {
        let (state, _answer) = state(cx);
        state.update(cx, UpdateState::install);
        assert_eq!(status(&state, cx), "Idle");
    }
}
