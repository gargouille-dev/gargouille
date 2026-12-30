//! The fake provider passes the conformance suite: it stands for a real one in the engine's tests.

use std::panic::AssertUnwindSafe;
use std::sync::Arc;

use futures::FutureExt as _;
use gargouille_sandbox::conformance::{self, Fixture};
use gargouille_sandbox::fake::FakeProvider;
use gargouille_sandbox::{Labels, SandboxProvider, SandboxSpec};

struct Fake(FakeProvider);

impl Fixture for Fake {
    fn provider(&self) -> Arc<dyn SandboxProvider> {
        Arc::new(self.0.clone())
    }

    fn spec(&self) -> SandboxSpec {
        SandboxSpec::default()
    }
}

gargouille_sandbox::conformance!(Fake(FakeProvider::default()));

#[tokio::test]
async fn what_a_check_makes_is_destroyed_even_when_it_fails() {
    let provider = FakeProvider::default();
    let fixture = Fake(provider.clone());
    let failing = conformance::run(&fixture, async |checked| {
        conformance::a_program_not_there_is_said(checked).await;
        panic!("a check that fails");
    });
    let failed = AssertUnwindSafe(failing).catch_unwind().await;
    assert!(failed.is_err(), "it fails all the same");
    assert_eq!(provider.list(&Labels::new()).await.unwrap(), []);
}

/// One whose server is not there.
struct Absent;

impl Fixture for Absent {
    fn provider(&self) -> Arc<dyn SandboxProvider> {
        panic!("nothing to connect to");
    }

    fn spec(&self) -> SandboxSpec {
        SandboxSpec::default()
    }

    fn lacks(&self) -> Option<String> {
        Some("no server for this test".to_owned())
    }
}

#[tokio::test]
async fn a_fixture_that_lacks_something_runs_no_check() {
    conformance::run(&Absent, conformance::a_program_not_there_is_said).await;
}
