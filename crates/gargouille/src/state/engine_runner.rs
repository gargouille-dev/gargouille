//! The engine while Gargouille runs, window or not: started on the setup's files, let go of when
//! Gargouille quits. It takes what the settings change while it runs; one that could not start is
//! tried again once they changed.

use std::sync::Arc;

use gargouille_engine::Engine;
use gpui_kit::{Context, Entity, SharedString};

use super::Bridge;
use crate::Setup;

/// The engine and its bridge: one, for as long as Gargouille runs. It notifies when the engine starts
/// after it could not, or still cannot, and when it is let go of.
pub struct EngineRunner {
    setup: Arc<Setup>,
    /// The engine and its bridge, or why there is none.
    running: Result<(Arc<Engine>, Entity<Bridge>), SharedString>,
    /// Let go of for good: none starts again.
    closed: bool,
}

impl std::fmt::Debug for EngineRunner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EngineRunner")
            .field("running", &self.running.is_ok())
            .field("closed", &self.closed)
            .finish_non_exhaustive()
    }
}

impl EngineRunner {
    /// Starts the engine on the files of `setup`.
    #[must_use]
    pub fn new(setup: Arc<Setup>, cx: &mut Context<Self>) -> Self {
        let running = start(&setup, cx);
        Self {
            setup,
            running,
            closed: false,
        }
    }

    /// The engine and its bridge, or why there is none.
    ///
    /// # Errors
    ///
    /// Why the engine could not start; Gargouille quits.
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

    /// Starts the engine if it could not before: the files say something else now. Nothing while one
    /// runs, nor once let go of for good ([`EngineRunner::close`]).
    pub fn try_again(&mut self, cx: &mut Context<Self>) {
        if self.closed || self.running.is_ok() {
            return;
        }
        self.running = start(&self.setup, cx);
        cx.notify();
    }

    /// Whether the engine was let go of for good: none starts again.
    #[must_use]
    pub fn closed(&self) -> bool {
        self.closed
    }

    /// Lets go of the engine for good, saying `why` from now on: it stops once its last holder
    /// (the window's views) lets go too, and none starts again.
    pub fn close(&mut self, why: SharedString, cx: &mut Context<Self>) {
        self.closed = true;
        self.running = Err(why);
        cx.notify();
    }
}

/// An engine on `setup`'s files, and its bridge.
fn start(setup: &Setup, cx: &mut Context<EngineRunner>) -> Result<(Arc<Engine>, Entity<Bridge>), SharedString> {
    match setup.start_engine() {
        Ok(engine) => {
            let bridge = Bridge::new(Arc::clone(&engine), cx);
            Ok((engine, bridge))
        }
        Err(error) => {
            tracing::error!("cannot start the engine: {error:#}");
            Err(format!("{error:#}").into())
        }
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
        /// `name`: the test's, no other's; `sources`: what `sources.toml` says as it starts.
        fn new(name: &str, sources: &str, cx: &mut TestAppContext) -> Self {
            // The engine works on threads of its own.
            cx.executor().allow_parking();
            let folder = std::env::temp_dir().join(format!("gargouille-runner-{}-{name}", std::process::id()));
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join("sources.toml"), sources).unwrap();
            let setup = Arc::new(setup(&folder, &Arc::new(Memory::default())));
            let runner = cx.new(|cx| EngineRunner::new(setup, cx));
            cx.run_until_parked();
            Self { folder, runner }
        }

        fn engine(&self, cx: &TestAppContext) -> Option<Arc<Engine>> {
            self.runner.read_with(cx, |runner, _| runner.engine().cloned())
        }

        fn try_again(&self, cx: &mut TestAppContext) {
            self.runner.update(cx, EngineRunner::try_again);
        }
    }

    #[gpui_kit::test]
    fn an_engine_that_could_not_start_is_tried_again(cx: &mut TestAppContext) {
        let fixture = Fixture::new("again", "no version", cx);
        assert!(fixture.engine(cx).is_none());
        fixture.try_again(cx);
        assert!(fixture.engine(cx).is_none(), "the file says the same");

        std::fs::write(fixture.folder.join("sources.toml"), "version = 1\n").unwrap();
        fixture.try_again(cx);
        let engine = fixture.engine(cx).expect("it starts");
        fixture.try_again(cx);
        assert!(
            fixture.engine(cx).is_some_and(|now| Arc::ptr_eq(&now, &engine)),
            "one that runs is left alone"
        );
    }

    #[gpui_kit::test]
    fn none_starts_once_closed(cx: &mut TestAppContext) {
        let fixture = Fixture::new("closed", "version = 1\n", cx);
        fixture
            .runner
            .update(cx, |runner, cx| runner.close("Quitting".into(), cx));
        fixture.try_again(cx);
        fixture.runner.read_with(cx, |runner, _| {
            assert!(runner.closed());
            assert_eq!(runner.running().err(), Some("Quitting".into()));
        });
    }
}
