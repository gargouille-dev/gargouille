//! The engine while Gargouille runs, window or not: started on the setup's files, started again
//! when they change, let go of when Gargouille quits.

use std::sync::{Arc, Weak};
use std::time::Duration;

use gargouille_engine::Engine;
use gpui_kit::{Context, Entity, SharedString, Task};

use super::Bridge;
use crate::Setup;

/// How long a restart waits at most for the old engine to be dropped before it starts the next
/// one over it.
const RESTART_GIVES_UP: Duration = Duration::from_secs(5);

/// The engine running and its bridge, one at a time. It notifies when the engine is let go of
/// and when the next one started, or could not.
pub struct EngineRunner {
    setup: Arc<Setup>,
    /// The engine and its bridge, or why there is none.
    running: Result<(Arc<Engine>, Entity<Bridge>), SharedString>,
    /// The last engine started, to tell whether it is gone when the next one starts.
    last: Weak<Engine>,
    /// Restarting: the old one let go of, waiting for it to be dropped.
    restarting: Option<Task<()>>,
    /// How many engines started while the one before still ran (on the same database).
    overlaps: usize,
    /// Let go of for good: none starts again.
    closed: bool,
}

impl std::fmt::Debug for EngineRunner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EngineRunner")
            .field("running", &self.running.is_ok())
            .field("restarting", &self.restarting())
            .finish_non_exhaustive()
    }
}

impl EngineRunner {
    /// Starts the engine on the files of `setup`.
    #[must_use]
    pub fn new(setup: Arc<Setup>, cx: &mut Context<Self>) -> Self {
        let mut runner = Self {
            setup,
            running: Err(SharedString::default()),
            last: Weak::new(),
            restarting: None,
            overlaps: 0,
            closed: false,
        };
        runner.start(cx);
        runner
    }

    /// Starts an engine on the setup's files, the one before let go of.
    fn start(&mut self, cx: &mut Context<Self>) {
        if self.last.upgrade().is_some() {
            tracing::warn!("an engine starts while the one before still runs");
            self.overlaps += 1;
        }
        self.running = match self.setup.start_engine() {
            Ok(engine) => {
                self.last = Arc::downgrade(&engine);
                let bridge = Bridge::new(Arc::clone(&engine), cx);
                Ok((engine, bridge))
            }
            Err(error) => {
                tracing::error!("cannot start the engine: {error:#}");
                Err(format!("{error:#}").into())
            }
        };
    }

    /// The engine and its bridge, or why there is none.
    ///
    /// # Errors
    ///
    /// Why the engine could not start; Gargouille quits; nothing said while it restarts.
    pub fn running(&self) -> Result<(Arc<Engine>, Entity<Bridge>), SharedString> {
        self.running.clone()
    }

    /// The engine, while one runs.
    #[must_use]
    pub fn engine(&self) -> Option<&Arc<Engine>> {
        self.running.as_ref().ok().map(|(engine, _)| engine)
    }

    /// The bridge, while an engine runs.
    #[must_use]
    pub fn bridge(&self) -> Option<&Entity<Bridge>> {
        self.running.as_ref().ok().map(|(_, bridge)| bridge)
    }

    /// Starts the engine again on what the files say now: the running one let go of, the next
    /// starts once it is dropped (whatever held it: the window's views, the bridge, a call in
    /// flight), so that two never run on one database. Waiting is the app's, not a window's:
    /// it goes on with no window. After 5 s the next starts anyway, over the old
    /// one ([`EngineRunner::started_over_a_running_engine`] counts it, the window says so).
    /// Nothing once let go of for good ([`EngineRunner::close`]).
    pub fn restart(&mut self, cx: &mut Context<Self>) {
        if self.closed {
            return;
        }
        self.running = Err(SharedString::default());
        // The wait holds nothing of the engine.
        let released = self.last.upgrade().map(|engine| engine.released());
        self.restarting = Some(cx.spawn(async move |this, cx| {
            if let Some(released) = released {
                let given_up = cx.background_executor().timer(RESTART_GIVES_UP);
                futures::future::select(std::pin::pin!(released), given_up).await;
            }
            let _ = this.update(cx, |this, cx| {
                this.restarting = None;
                this.start(cx);
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Whether the engine is restarting: the old one let go of, the next not started yet.
    #[must_use]
    pub fn restarting(&self) -> bool {
        self.restarting.is_some()
    }

    /// Whether the engine was let go of for good: none starts again.
    #[must_use]
    pub fn closed(&self) -> bool {
        self.closed
    }

    /// How many engines started while the one before still ran: none, when restarts let go of
    /// the old one first.
    #[must_use]
    pub fn started_over_a_running_engine(&self) -> usize {
        self.overlaps
    }

    /// Lets go of the engine for good, saying `why` from now on: it stops once its last holder
    /// (the window's views) lets go too, and none starts again, not even by a restart that waits.
    pub fn close(&mut self, why: SharedString, cx: &mut Context<Self>) {
        self.closed = true;
        self.restarting = None;
        self.running = Err(why);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use gpui_kit::{AppContext as _, TestAppContext};

    use super::super::fixture::{Memory, setup};
    use super::*;

    /// A runner, its engine's files in a folder of the test's own, removed with it.
    struct Fixture {
        folder: PathBuf,
        runner: Entity<EngineRunner>,
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.folder);
        }
    }

    impl Fixture {
        /// `name`: the test's, no other's.
        fn new(name: &str, cx: &mut TestAppContext) -> Self {
            // The engine works on threads of its own.
            cx.executor().allow_parking();
            let folder = std::env::temp_dir().join(format!("gargouille-runner-{}-{name}", std::process::id()));
            std::fs::create_dir_all(&folder).unwrap();
            let setup = Arc::new(setup(&folder, &Arc::new(Memory::default())));
            let runner = cx.new(|cx| EngineRunner::new(setup, cx));
            cx.run_until_parked();
            Self { folder, runner }
        }

        /// The engine that runs, held: a restart waits for it.
        fn held(&self, cx: &TestAppContext) -> Arc<Engine> {
            self.runner
                .read_with(cx, |runner, _| runner.engine().cloned())
                .expect("an engine runs")
        }

        fn restart(&self, cx: &mut TestAppContext) {
            self.runner.update(cx, EngineRunner::restart);
        }

        fn close(&self, cx: &mut TestAppContext) {
            self.runner.update(cx, |runner, cx| runner.close("Quitting".into(), cx));
        }

        /// Nothing runs nor will, and it says why.
        fn assert_closed(&self, cx: &TestAppContext) {
            self.runner.read_with(cx, |runner, _| {
                assert!(runner.closed());
                assert!(!runner.restarting());
                assert_eq!(runner.running().err(), Some("Quitting".into()));
                assert_eq!(runner.started_over_a_running_engine(), 0);
            });
        }
    }

    #[gpui_kit::test]
    fn closing_ends_a_restart_that_waits(cx: &mut TestAppContext) {
        let fixture = Fixture::new("close-restarting", cx);
        let held = fixture.held(cx);
        fixture.restart(cx);
        cx.run_until_parked();
        assert!(fixture.runner.read_with(cx, |runner, _| runner.restarting()));

        fixture.close(cx);
        fixture.assert_closed(cx);
        // Neither the old one let go of nor the time running out starts another.
        drop(held);
        cx.executor().advance_clock(RESTART_GIVES_UP);
        cx.run_until_parked();
        fixture.assert_closed(cx);
    }

    #[gpui_kit::test]
    fn a_restart_once_closed_does_nothing(cx: &mut TestAppContext) {
        let fixture = Fixture::new("restart-closed", cx);
        fixture.close(cx);
        fixture.restart(cx);
        fixture.assert_closed(cx);
        cx.run_until_parked();
        fixture.assert_closed(cx);
    }

    #[gpui_kit::test]
    fn restarts_asked_together_start_one_engine(cx: &mut TestAppContext) {
        let fixture = Fixture::new("restart-twice", cx);
        let old = fixture.held(cx);
        fixture.restart(cx);
        fixture.restart(cx);
        cx.run_until_parked();
        assert!(fixture.runner.read_with(cx, |runner, _| runner.restarting()));

        let gone = Arc::downgrade(&old);
        drop(old);
        cx.run_until_parked();
        assert!(gone.upgrade().is_none());
        let new = Arc::downgrade(&fixture.held(cx));
        cx.executor().advance_clock(RESTART_GIVES_UP);
        cx.run_until_parked();
        fixture.runner.read_with(cx, |runner, _| {
            assert!(!runner.restarting());
            assert_eq!(runner.started_over_a_running_engine(), 0);
        });
        assert!(
            new.upgrade().is_some(),
            "the one started still runs, no other took its place"
        );
    }
}
