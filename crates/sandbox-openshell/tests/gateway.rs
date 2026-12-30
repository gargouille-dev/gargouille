//! The conformance suite against a real gateway, skipped where there is none. How to run it:
//! `docs/architecture/sandbox.md`.

#![expect(clippy::disallowed_methods, reason = "where a gateway is, for a run by hand")]

use std::env;
use std::sync::Arc;

use gargouille_sandbox::conformance::Fixture;
use gargouille_sandbox::{SandboxProvider, SandboxSpec};
use gargouille_sandbox_openshell::{GatewayOptions, OpenShellOptions, OpenShellProvider, SignIn, Template};

/// The gateway's address: without it, nothing runs.
const ADDRESS: &str = "GARGOUILLE_OPENSHELL_GATEWAY";
/// The image of the sandboxes.
const IMAGE: &str = "GARGOUILLE_OPENSHELL_IMAGE";
/// The folder of the user's certificate, as OpenShell's command line keeps it: `ca.crt`, `tls.crt`,
/// `tls.key`.
const CERTIFICATES: &str = "GARGOUILLE_OPENSHELL_CERTIFICATES";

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
            template: Template::new(variable(IMAGE)),
            names: Vec::new(),
        }))
    }

    fn spec(&self) -> SandboxSpec {
        SandboxSpec::default()
    }

    fn lacks(&self) -> Option<String> {
        env::var_os(ADDRESS)
            .is_none()
            .then(|| format!("no OpenShell gateway in {ADDRESS}"))
    }
}

gargouille_sandbox::conformance!(RealGateway);
