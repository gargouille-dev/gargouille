//! An agent as a process of this machine.

use std::path::Path;
use std::sync::Arc;

use gargouille_agent::Connection;
use gargouille_model::agent::Event;
use gargouille_platform::{ProgramPath, Programs};
use gargouille_sandbox::{Command, SandboxProvider, SandboxSpec};
use gargouille_sandbox_host::HostProvider;

/// This machine.
pub fn host() -> Arc<dyn SandboxProvider> {
    Arc::new(HostProvider::new(Programs::fixed(ProgramPath::from_env())))
}

/// Starts `command` in `folder`, a connection to it.
pub async fn start(
    command: &Command,
    folder: &Path,
    on_event: impl Fn(Event) + Send + Sync + 'static,
) -> gargouille_agent::Result<Connection> {
    let sandbox = host().create(&SandboxSpec::in_folder(folder.to_owned())).await.unwrap();
    let process = sandbox.exec(command.clone()).await.unwrap();
    Connection::over(process, command.program.clone(), on_event).await
}
