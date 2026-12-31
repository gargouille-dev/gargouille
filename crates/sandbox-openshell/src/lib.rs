//! Sessions in sandboxes of an [OpenShell](https://github.com/ai-openshell/openshell) gateway, which
//! runs them with Podman on a computer, or in a Kubernetes cluster: nothing here depends on which.
//! The gateway is there already; it is neither installed nor started.
//!
//! - `gateway`: the connection, its sign-in, the gateway's version, and what goes wrong in words.
//! - `protocol`: the calls of the gateway this crate makes, generated from its protocol files
//!   (`proto/`, pinned to a release) and committed. None of its types leaves the crate.

#[cfg(test)]
mod fake;
#[cfg_attr(not(test), expect(dead_code, reason = "the provider calls it, in the next commit"))]
mod gateway;
#[allow(missing_docs, clippy::all, clippy::pedantic, reason = "generated")]
#[rustfmt::skip]
mod protocol;

pub use gateway::{GatewayOptions, SignIn};
