//! The conformance suite against a real gateway, skipped where there is none. How to run it:
//! `docs/architecture/sandbox.md`.

#[path = "support/real.rs"]
mod real;

use std::path::Path;

use gargouille_sandbox::{Command, conformance};

use real::RealGateway;

gargouille_sandbox::conformance!(RealGateway);

/// Whatever the image's own home.
#[tokio::test]
async fn a_program_s_home_is_kept_when_the_sandbox_is_stopped() {
    conformance::run(&RealGateway, async |checked| {
        let sandbox = checked.made().await;
        let command = Command::new("sh", ["-c", "echo kept > ~/.agent && echo shared > /dev/shm/some"]);
        let mut process = sandbox.exec(command).await.expect("it starts");
        assert_eq!(process.running.ended().await.expect("its end is known").code, Some(0));
        let provider = checked.provider();
        provider.stop(sandbox.id()).await.expect("it stops");
        provider.start(sandbox.id()).await.expect("it starts again");
        let kept = sandbox.read(Path::new(".agent"), 16).await.expect("it is read");
        assert_eq!(kept, b"kept\n");
    })
    .await;
}
