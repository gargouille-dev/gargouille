//! The fake provider passes the conformance suite: it stands for a real one in the engine's tests.

use std::sync::Arc;

use gargouille_sandbox::conformance::Fixture;
use gargouille_sandbox::fake::FakeProvider;
use gargouille_sandbox::{SandboxProvider, SandboxSpec};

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
