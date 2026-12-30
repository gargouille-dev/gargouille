//! The conformance suite against a real gateway, skipped where there is none. How to run it:
//! `docs/architecture/sandbox.md`.

#![expect(clippy::disallowed_methods, reason = "where a gateway is, for a run by hand")]

use std::collections::BTreeMap;
use std::env;
use std::path::Path;
use std::sync::Arc;

use gargouille_sandbox::conformance::{self, Fixture};
use gargouille_sandbox::{Command, SandboxProvider, SandboxSpec};
use gargouille_sandbox_openshell::{GatewayOptions, OpenShellOptions, OpenShellProvider, SignIn, Template};

/// The gateway's address: without it, nothing runs.
const ADDRESS: &str = "GARGOUILLE_OPENSHELL_GATEWAY";
/// The image of the sandboxes.
const IMAGE: &str = "GARGOUILLE_OPENSHELL_IMAGE";
/// The folder of the user's certificate, as OpenShell's command line keeps it: `ca.crt`, `tls.crt`,
/// `tls.key`.
const CERTIFICATES: &str = "GARGOUILLE_OPENSHELL_CERTIFICATES";

const TEMPLATE: &str = "test";

struct RealGateway;

impl Fixture for RealGateway {
    fn provider(&self) -> Arc<dyn SandboxProvider> {
        let variable = |name: &str| env::var(name).unwrap_or_else(|_| panic!("{name} is needed with {ADDRESS}"));
        let folder = variable(CERTIFICATES);
        let pem = |file: &str| std::fs::read_to_string(format!("{folder}/{file}")).expect("the certificate is read");
        Arc::new(OpenShellProvider::new(OpenShellOptions {
            gateway: GatewayOptions {
                address: variable(ADDRESS),
                authority: Some(pem("ca.crt")),
                sign_in: SignIn::Certificate {
                    certificate: pem("tls.crt"),
                    key: pem("tls.key"),
                },
            },
            workspace: "default".to_owned(),
            templates: BTreeMap::from([(TEMPLATE.to_owned(), Template::new(variable(IMAGE)))]),
            names: Vec::new(),
        }))
    }

    fn spec(&self) -> SandboxSpec {
        SandboxSpec {
            template: Some(TEMPLATE.to_owned()),
            ..SandboxSpec::default()
        }
    }

    fn lacks(&self) -> Option<String> {
        env::var_os(ADDRESS)
            .is_none()
            .then(|| format!("no OpenShell gateway in {ADDRESS}"))
    }
}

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
