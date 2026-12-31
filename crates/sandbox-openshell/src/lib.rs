//! Sessions in sandboxes of an [OpenShell](https://github.com/ai-openshell/openshell) gateway, which
//! runs them with Podman on a computer, or in a Kubernetes cluster: nothing here depends on which.
//! The gateway is there already; it is neither installed nor started.
//!
//! - `gateway`: the connection, its sign-in, the gateway's version, and what goes wrong in words.
//! - `provider`: a sandbox's life. `sandbox`: what is done inside one, its files being read and
//!   written by commands run there. `process`: a command's streams and its end, over one call.
//! - `forge`: the repositories a sandbox may use, and the placeholder that stands for their token.
//!   `tokens`: these tokens, kept by the gateway.
//! - `policy`: what a sandbox may reach and touch, in OpenShell's terms.
//! - `protocol`: the calls of the gateway this crate makes, generated from its protocol files
//!   (`proto/`, pinned to a release) and committed. None of its types leaves the crate.

#[cfg(test)]
mod fake;
mod forge;
mod gateway;
mod policy;
mod process;
#[allow(missing_docs, clippy::all, clippy::pedantic, reason = "generated")]
#[rustfmt::skip]
mod protocol;
mod provider;
mod sandbox;
mod tokens;

pub use gateway::{GatewayOptions, SignIn};
pub use provider::{OpenShellOptions, OpenShellProvider, Template};
