//! Sessions on this machine, as they always ran: a sandbox is a folder there already, and what is
//! run in it is a process of this machine. Nothing is isolated: an agent can do what the user can.
//!
//! - A program is found as in the user's terminal: on the login shell's `PATH` ([`Programs`]),
//!   which it starts with too, so that an adapter's `#!/usr/bin/env node` finds its interpreter.
//! - Every process a command starts ends with it (`process`).
//! - Nothing is kept of a sandbox but its folder, which is its id: none is listed, stopped or
//!   destroyed.

mod process;

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use futures::future::BoxFuture;
use gargouille_platform::Programs;
use gargouille_sandbox::{
    Capabilities, Command, Error, Labels, Process, Result, Sandbox, SandboxId, SandboxProvider, SandboxSpec,
};
use tokio::io::AsyncReadExt as _;

/// This machine's folders, as sandboxes.
#[derive(Debug, Clone)]
pub struct HostProvider {
    programs: Programs,
}

impl HostProvider {
    /// Its programs found in `programs`.
    #[must_use]
    pub fn new(programs: Programs) -> Self {
        Self { programs }
    }

    /// The one in `folder`, there and absolute.
    async fn sandbox(&self, folder: PathBuf) -> io::Result<Arc<dyn Sandbox>> {
        if !tokio::fs::metadata(&folder).await?.is_dir() {
            return Err(io::ErrorKind::NotADirectory.into());
        }
        // No agent could work there either: ACP gives it as text.
        let id = folder
            .to_str()
            .map(SandboxId::new)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidFilename, "its path is not Unicode text"))?;
        Ok(Arc::new(HostSandbox {
            id,
            folder,
            programs: self.programs.clone(),
        }))
    }
}

impl SandboxProvider for HostProvider {
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            folders: true,
            listed: false,
            stops: false,
            egress_enforced: false,
            keeps_secrets: false,
        }
    }

    /// A relative path is from the command's directory: it cannot tell.
    fn finds(&self, program: &str) -> bool {
        is_relative_path(program) || self.programs.find(program).is_some()
    }

    fn create<'a>(&'a self, spec: &'a SandboxSpec) -> BoxFuture<'a, Result<Arc<dyn Sandbox>>> {
        Box::pin(async move {
            if spec.template.is_some() {
                return Err(Error::Unsupported("be made from a template"));
            }
            if !spec.forges.is_empty() {
                return Err(Error::Unsupported("keep a token from what runs in it"));
            }
            let folder = spec
                .folder
                .clone()
                .ok_or(Error::Unsupported("have a workspace of its own"))?;
            let sandbox = async { self.sandbox(std::path::absolute(&folder)?).await };
            sandbox.await.map_err(|error| Error::File { path: folder, error })
        })
    }

    fn attach<'a>(&'a self, id: &'a SandboxId) -> BoxFuture<'a, Result<Arc<dyn Sandbox>>> {
        Box::pin(async move {
            let folder = PathBuf::from(id.as_str());
            if !folder.is_absolute() {
                return Err(Error::Gone(id.clone()));
            }
            self.sandbox(folder).await.map_err(|_| Error::Gone(id.clone()))
        })
    }

    fn list<'a>(&'a self, _labels: &'a Labels) -> BoxFuture<'a, Result<Vec<SandboxId>>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn stop<'a>(&'a self, _id: &'a SandboxId) -> BoxFuture<'a, Result<()>> {
        Box::pin(async { Err(Error::Unsupported("be stopped")) })
    }

    fn start<'a>(&'a self, _id: &'a SandboxId) -> BoxFuture<'a, Result<()>> {
        Box::pin(async { Err(Error::Unsupported("be started again")) })
    }

    /// Nothing was made: the folder was there before.
    fn destroy<'a>(&'a self, _id: &'a SandboxId) -> BoxFuture<'a, Result<()>> {
        Box::pin(async { Ok(()) })
    }

    /// None was given.
    fn renew<'a>(&'a self, _name: &'a str, _value: Option<&'a str>) -> BoxFuture<'a, Result<()>> {
        Box::pin(async { Ok(()) })
    }
}

/// Whether `program` is a path from the working directory (`./tool`), not a name.
fn is_relative_path(program: &str) -> bool {
    let program = Path::new(program);
    program.is_relative() && program.components().count() > 1
}

/// `path` opened to read, never waiting: on Unix, without blocking, so that a named pipe opens at
/// once, to be refused.
async fn open(path: &Path) -> io::Result<tokio::fs::File> {
    let mut options = tokio::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    options.custom_flags(rustix::fs::OFlags::NONBLOCK.bits().cast_signed());
    options.open(path).await
}

/// A folder of this machine.
#[derive(Debug)]
struct HostSandbox {
    id: SandboxId,
    folder: PathBuf,
    programs: Programs,
}

impl Sandbox for HostSandbox {
    fn id(&self) -> &SandboxId {
        &self.id
    }

    fn workdir(&self) -> &Path {
        &self.folder
    }

    fn exec(&self, command: Command) -> BoxFuture<'_, Result<Process>> {
        Box::pin(async move {
            let dir = match &command.dir {
                Some(dir) => self.folder.join(dir),
                None => self.folder.clone(),
            };
            let programs = self.programs.current();
            let found = if is_relative_path(&command.program) {
                programs.find(&dir.join(&command.program).to_string_lossy())
            } else {
                programs.find(&command.program)
            };
            let found = found.ok_or_else(|| Error::NoProgram(command.program.clone()))?;
            let mut started = tokio::process::Command::new(found);
            started.args(&command.args).current_dir(dir);
            // The command's own `PATH`, when it has one, comes after and wins.
            if !programs.path().is_empty() {
                started.env("PATH", programs.path());
            }
            started.envs(command.env.iter().map(|(name, value)| (name, value)));
            process::spawn(started).map_err(|error| Error::Failed(format!("cannot start {}: {error}", command.program)))
        })
    }

    fn read<'a>(&'a self, path: &'a Path, limit: u64) -> BoxFuture<'a, Result<Vec<u8>>> {
        Box::pin(async move {
            let whole = self.folder.join(path);
            let failed = |error| Error::File {
                path: whole.clone(),
                error,
            };
            // What was opened is looked at, not what is at `path` by then.
            let file = open(&whole).await.map_err(failed)?;
            let metadata = file.metadata().await.map_err(failed)?;
            if !metadata.is_file() {
                return Err(failed(io::Error::new(io::ErrorKind::InvalidInput, "not a file")));
            }
            if metadata.len() > limit {
                return Err(Error::TooLarge { path: whole, limit });
            }
            let mut content = Vec::new();
            // It may have grown, or not say its size: one more than the limit tells.
            file.take(limit.saturating_add(1))
                .read_to_end(&mut content)
                .await
                .map_err(failed)?;
            if content.len() as u64 > limit {
                return Err(Error::TooLarge { path: whole, limit });
            }
            Ok(content)
        })
    }

    fn write<'a>(&'a self, path: &'a Path, content: &'a [u8]) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let whole = self.folder.join(path);
            let written = async {
                if let Some(folder) = whole.parent() {
                    tokio::fs::create_dir_all(folder).await?;
                }
                tokio::fs::write(&whole, content).await
            };
            written.await.map_err(|error| Error::File {
                path: whole.clone(),
                error,
            })
        })
    }
}
