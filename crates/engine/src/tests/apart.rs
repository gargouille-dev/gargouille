//! A provider whose sandboxes have a disk of their own, as a gateway's: here, folders apart, where
//! this machine's `git` and `sh` run. Nothing keeps a program in its folder; everything else is as
//! the engine would find it elsewhere, and it passes the conformance suite.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};

use futures::future::BoxFuture;
use gargouille_platform::{ProgramPath, Programs};
use gargouille_sandbox::conformance::Fixture;
use gargouille_sandbox::{
    Capabilities, Command, Error, Exit, GRACE, Labels, Process, Result, Running, Sandbox, SandboxId, SandboxProvider,
    SandboxSpec,
};
use gargouille_sandbox_host::HostProvider;
use tokio::sync::watch;
use tokio::task::AbortHandle;

use super::TempDir;

/// The provider. Cloned, it is another connection to the same sandboxes.
#[derive(Clone)]
pub(super) struct Apart(Arc<Kept>);

struct Kept {
    dir: TempDir,
    here: HostProvider,
    sandboxes: Mutex<BTreeMap<SandboxId, State>>,
    /// All that was run in them.
    ran: Mutex<Vec<Command>>,
}

struct State {
    labels: Labels,
    up: watch::Sender<bool>,
}

impl std::fmt::Debug for Apart {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Apart")
    }
}

impl Apart {
    pub(super) fn new() -> Self {
        let dir = TempDir::new();
        // Before the machine's own programs: what a test has a sandbox run instead of them.
        let mut path = vec![dir.0.join("bin")];
        path.extend(std::env::split_paths(ProgramPath::from_env().path()));
        let path = ProgramPath::new(std::env::join_paths(path).unwrap(), None);
        Self(Arc::new(Kept {
            dir,
            here: HostProvider::new(Programs::fixed(path)),
            sandboxes: Mutex::default(),
            ran: Mutex::default(),
        }))
    }

    /// Every sandbox runs `script` for `program` from now on.
    pub(super) fn replace(&self, program: &str, script: &str) {
        use std::os::unix::fs::PermissionsExt as _;

        let bin = self.0.dir.0.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        // Moved into place: one being written can't be run.
        let written = self.0.dir.0.join(program);
        std::fs::write(&written, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&written, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::rename(written, bin.join(program)).unwrap();
    }

    /// Where its sandboxes are.
    pub(super) fn disk(&self) -> &Path {
        &self.0.dir.0
    }

    /// The sandboxes there are.
    pub(super) fn ids(&self) -> Vec<SandboxId> {
        self.sandboxes().keys().cloned().collect()
    }

    /// All that was run in its sandboxes.
    pub(super) fn ran(&self) -> Vec<Command> {
        self.0.ran.lock().unwrap().clone()
    }

    fn sandboxes(&self) -> MutexGuard<'_, BTreeMap<SandboxId, State>> {
        self.0.sandboxes.lock().unwrap()
    }

    fn with<T>(&self, id: &SandboxId, with: impl FnOnce(&State) -> T) -> Result<T> {
        self.sandboxes()
            .get(id)
            .map(with)
            .ok_or_else(|| Error::Gone(id.clone()))
    }

    async fn sandbox(&self, id: &SandboxId) -> Result<Arc<dyn Sandbox>> {
        let folder = self.0.dir.0.join(id.as_str());
        Ok(Arc::new(ApartSandbox {
            id: id.clone(),
            provider: self.clone(),
            here: self.0.here.create(&SandboxSpec::in_folder(folder)).await?,
        }))
    }
}

impl SandboxProvider for Apart {
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            folders: false,
            listed: true,
            stops: true,
            egress_enforced: false,
        }
    }

    fn finds(&self, program: &str) -> bool {
        self.0.here.finds(program)
    }

    fn create<'a>(&'a self, spec: &'a SandboxSpec) -> BoxFuture<'a, Result<Arc<dyn Sandbox>>> {
        Box::pin(async move {
            if spec.folder.is_some() {
                return Err(Error::Unsupported("work in a folder of this machine"));
            }
            let id = {
                static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);
                let number = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                SandboxId::new(format!("apart-{number}"))
            };
            std::fs::create_dir(self.0.dir.0.join(id.as_str())).unwrap();
            let state = State {
                labels: spec.labels.clone(),
                up: watch::Sender::new(true),
            };
            self.sandboxes().insert(id.clone(), state);
            self.sandbox(&id).await
        })
    }

    fn attach<'a>(&'a self, id: &'a SandboxId) -> BoxFuture<'a, Result<Arc<dyn Sandbox>>> {
        Box::pin(async move {
            self.with(id, |_| ())?;
            self.sandbox(id).await
        })
    }

    fn list<'a>(&'a self, labels: &'a Labels) -> BoxFuture<'a, Result<Vec<SandboxId>>> {
        let has = |state: &State| labels.iter().all(|(name, value)| state.labels.get(name) == Some(value));
        let sandboxes = self.sandboxes();
        let listed = sandboxes.iter().filter(|(_, state)| has(state));
        let listed = listed.map(|(id, _)| id.clone()).collect();
        Box::pin(async move { Ok(listed) })
    }

    fn stop<'a>(&'a self, id: &'a SandboxId) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move { self.with(id, |state| state.up.send_replace(false)).map(drop) })
    }

    fn start<'a>(&'a self, id: &'a SandboxId) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move { self.with(id, |state| state.up.send_replace(true)).map(drop) })
    }

    fn destroy<'a>(&'a self, id: &'a SandboxId) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            // Its sender gone, what runs there ends.
            if self.sandboxes().remove(id).is_some() {
                let _ = std::fs::remove_dir_all(self.0.dir.0.join(id.as_str()));
            }
            Ok(())
        })
    }
}

#[derive(Debug)]
struct ApartSandbox {
    id: SandboxId,
    provider: Apart,
    here: Arc<dyn Sandbox>,
}

impl ApartSandbox {
    /// Its state, followed, when it runs.
    fn up(&self) -> Result<watch::Receiver<bool>> {
        let up = self.provider.with(&self.id, |state| state.up.subscribe())?;
        if *up.borrow() {
            Ok(up.clone())
        } else {
            Err(Error::Stopped(self.id.clone()))
        }
    }
}

impl Sandbox for ApartSandbox {
    fn id(&self) -> &SandboxId {
        &self.id
    }

    fn workdir(&self) -> &Path {
        self.here.workdir()
    }

    fn exec(&self, command: Command) -> BoxFuture<'_, Result<Process>> {
        Box::pin(async move {
            let mut up = self.up()?;
            self.provider.0.ran.lock().unwrap().push(command.clone());
            // Its own home: the user's configuration is not there.
            let home = self.workdir().display().to_string();
            let mut env = vec![
                ("HOME".to_owned(), home),
                ("GIT_CONFIG_NOSYSTEM".to_owned(), "1".to_owned()),
            ];
            env.extend(command.env);
            let process = self.here.exec(Command { env, ..command }).await?;
            let mut running = process.running;
            let (end, ended) = watch::channel(None);
            let task = tokio::spawn(async move {
                let exit = tokio::select! {
                    exit = running.ended() => exit.map_err(|error| error.to_string()),
                    _ = up.wait_for(|up| !up) => return,
                };
                let _ = end.send(Some(exit));
                // What it left running goes on until its sandbox ends.
                let _ = up.wait_for(|up| !up).await;
            });
            Ok(Process {
                running: Box::new(ApartRunning {
                    ended,
                    task: task.abort_handle(),
                }),
                ..process
            })
        })
    }

    fn read<'a>(&'a self, path: &'a Path, limit: u64) -> BoxFuture<'a, Result<Vec<u8>>> {
        Box::pin(async move {
            self.up()?;
            self.here.read(path, limit).await
        })
    }

    fn write<'a>(&'a self, path: &'a Path, content: &'a [u8]) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.up()?;
            self.here.write(path, content).await
        })
    }
}

/// A process, held by a task that lets it go once its sandbox ends.
struct ApartRunning {
    /// How it ended; its sender gone without a word, its sandbox did.
    ended: watch::Receiver<Option<std::result::Result<Exit, String>>>,
    task: AbortHandle,
}

impl Running for ApartRunning {
    fn ended(&mut self) -> BoxFuture<'_, Result<Exit>> {
        Box::pin(async move {
            let ended = self.ended.wait_for(Option::is_some).await;
            let ended = ended.ok().and_then(|ended| ended.clone());
            ended
                .unwrap_or_else(|| Err("its sandbox ended".to_owned()))
                .map_err(Error::Failed)
        })
    }

    fn stop(mut self: Box<Self>) -> BoxFuture<'static, Result<()>> {
        Box::pin(async move {
            let _ = tokio::time::timeout(GRACE, self.ended()).await;
            Ok(())
        })
    }
}

impl Drop for ApartRunning {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Fixture for Apart {
    fn provider(&self) -> Arc<dyn SandboxProvider> {
        Arc::new(self.clone())
    }

    fn spec(&self) -> SandboxSpec {
        SandboxSpec::default()
    }
}

gargouille_sandbox::conformance!(Apart::new());
