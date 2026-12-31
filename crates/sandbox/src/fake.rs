//! A provider in memory: sandboxes of files and programs written in Rust, for the tests of what
//! uses one. It passes the conformance suite, so what a test sees of it, a real one does.

use std::collections::{BTreeMap, HashMap};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use futures::future::BoxFuture;
use tokio::io::AsyncWriteExt as _;
use tokio::sync::watch;
use tokio::task::AbortHandle;

use crate::conformance::Script;
use crate::{
    Capabilities, Command, Error, Exit, GRACE, Input, Labels, Output, Process, Result, Running, Sandbox, SandboxId,
    SandboxProvider, SandboxSpec,
};

/// Where every fake sandbox works.
const WORKDIR: &str = "/workspace";

/// What a pipe holds before its writer waits, as a system's.
const PIPE: usize = 64 * 1024;

/// A program of the fake sandboxes: run with its command and its side of its streams; the code it
/// ends with.
pub type Program = Arc<dyn Fn(Command, Streams) -> BoxFuture<'static, i32> + Send + Sync>;

/// A fake program's side of its streams, and its sandbox's files.
pub struct Streams {
    /// What it is given.
    pub stdin: Output,
    /// What it says.
    pub stdout: Input,
    /// What it says besides.
    pub stderr: Input,
    /// The files of its sandbox.
    pub files: Files,
    /// What runs in its sandbox.
    processes: Processes,
}

impl Streams {
    /// Leaves `program` running once this one ended, until its sandbox stops.
    pub fn leave(&self, program: impl Future<Output = ()> + Send + 'static) {
        lock(&self.processes).push(tokio::spawn(program).abort_handle());
    }
}

/// The programs started in a sandbox, ended or not.
type Processes = Arc<Mutex<Vec<AbortHandle>>>;

impl std::fmt::Debug for Streams {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Streams").finish_non_exhaustive()
    }
}

/// A fake sandbox's files, by their whole path.
#[derive(Debug, Clone, Default)]
pub struct Files(Arc<Mutex<BTreeMap<PathBuf, Vec<u8>>>>);

impl Files {
    /// What the file at `path` holds, a relative one being the workspace's.
    #[must_use]
    pub fn get(&self, path: impl AsRef<Path>) -> Option<Vec<u8>> {
        lock(&self.0).get(&whole(path.as_ref())).cloned()
    }

    /// Makes the file at `path` hold `content`.
    pub fn put(&self, path: impl AsRef<Path>, content: impl Into<Vec<u8>>) {
        lock(&self.0).insert(whole(path.as_ref()), content.into());
    }
}

/// `path`, in the workspace when relative, without `.` nor `..`: there are no links to follow.
fn whole(path: &Path) -> PathBuf {
    let mut whole = PathBuf::new();
    for part in Path::new(WORKDIR).join(path).components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                whole.pop();
            }
            part => whole.push(part),
        }
    }
    whole
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The provider. Cloned, it is another connection to the same sandboxes.
#[derive(Clone)]
pub struct FakeProvider {
    programs: Arc<HashMap<String, Program>>,
    sandboxes: Arc<Mutex<Kept>>,
}

/// The sandboxes there are.
#[derive(Default)]
struct Kept {
    made: u64,
    by_id: BTreeMap<SandboxId, State>,
}

/// One sandbox.
#[derive(Default)]
struct State {
    labels: Labels,
    /// Its secrets, by their names.
    secrets: BTreeMap<String, String>,
    stopped: bool,
    files: Files,
    processes: Processes,
}

impl State {
    fn end_all(&self) {
        for process in lock(&self.processes).drain(..) {
            process.abort();
        }
    }
}

impl std::fmt::Debug for FakeProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FakeProvider")
            .field("programs", &self.programs.keys())
            .finish_non_exhaustive()
    }
}

impl Default for FakeProvider {
    fn default() -> Self {
        Self::new([])
    }
}

impl FakeProvider {
    /// One whose sandboxes have `programs`, by name, besides the `sh` of the conformance suite.
    #[must_use]
    pub fn new(programs: impl IntoIterator<Item = (String, Program)>) -> Self {
        let shell: Program = Arc::new(|command, streams| Box::pin(shell(command, streams)));
        Self {
            programs: Arc::new([("sh".to_owned(), shell)].into_iter().chain(programs).collect()),
            sandboxes: Arc::default(),
        }
    }

    /// The secret `name` of sandbox `id`, as the provider keeps it.
    #[must_use]
    pub fn secret(&self, id: &SandboxId, name: &str) -> Option<String> {
        self.with(id, |state| state.secrets.get(name).cloned()).ok().flatten()
    }

    fn with<T>(&self, id: &SandboxId, with: impl FnOnce(&mut State) -> T) -> Result<T> {
        let mut kept = lock(&self.sandboxes);
        kept.by_id.get_mut(id).map(with).ok_or_else(|| Error::Gone(id.clone()))
    }

    /// [`with`](Self::with), of a sandbox running.
    fn running<T>(&self, id: &SandboxId, with: impl FnOnce(&mut State) -> T) -> Result<T> {
        self.with(id, |state| {
            if state.stopped {
                return Err(Error::Stopped(id.clone()));
            }
            Ok(with(state))
        })?
    }

    fn sandbox(&self, id: SandboxId) -> Arc<dyn Sandbox> {
        Arc::new(FakeSandbox {
            id,
            provider: self.clone(),
        })
    }
}

/// [`Script::Refuse`].
async fn refuse(files: Files, file: String) {
    loop {
        let held = files.get(&file).unwrap_or_default();
        files.put(&file, [held.as_slice(), b"on\n"].concat());
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
}

/// Runs the conformance suite's scripts, and no other.
async fn shell(command: Command, mut streams: Streams) -> i32 {
    let code = async {
        let scripts = [
            Script::Echo,
            Script::Say(0),
            Script::Say(3),
            Script::Where,
            Script::Variables,
            Script::Linger,
            Script::WriteLater("late".to_owned()),
            Script::LeaveBehind("on".to_owned()),
            Script::Refuse("on".to_owned()),
        ];
        let script = scripts.into_iter().find(|script| script.command().args == command.args);
        match script {
            Some(Script::Echo) => {
                tokio::io::copy(&mut streams.stdin, &mut streams.stdout).await?;
            }
            Some(Script::Say(code)) => {
                streams.stdout.write_all(b"out\n").await?;
                streams.stderr.write_all(b"err\n").await?;
                return Ok(code);
            }
            Some(Script::Where) => {
                let dir = whole(&command.dir.unwrap_or_default());
                let value = command.env.iter().find(|(name, _)| name == "GARGOUILLE_TEST");
                let value = value.map_or("", |(_, value)| value);
                let said = format!("{}\n{value}\n", dir.display());
                streams.stdout.write_all(said.as_bytes()).await?;
            }
            Some(Script::Variables) => streams.stdout.write_all(b"GH_TOKEN=placeholder\n").await?,
            Some(Script::Linger) => tokio::time::sleep(std::time::Duration::from_mins(1)).await,
            Some(Script::WriteLater(file)) => {
                tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                streams.files.put(file, "late\n");
            }
            Some(Script::Refuse(file)) => refuse(streams.files, file).await,
            Some(Script::LeaveBehind(file)) => streams.leave(refuse(streams.files.clone(), file)),
            None => {
                streams
                    .stderr
                    .write_all(b"sh: not a script of the conformance suite\n")
                    .await?;
                return Ok(127);
            }
        }
        std::io::Result::Ok(0)
    };
    code.await.unwrap_or(1)
}

impl SandboxProvider for FakeProvider {
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            folders: false,
            listed: true,
            stops: true,
            egress_enforced: false,
            keeps_secrets: true,
        }
    }

    fn finds(&self, program: &str) -> bool {
        self.programs.contains_key(program)
    }

    fn create<'a>(&'a self, spec: &'a SandboxSpec) -> BoxFuture<'a, Result<Arc<dyn Sandbox>>> {
        Box::pin(async move {
            if spec.folder.is_some() {
                return Err(Error::Unsupported("work in a folder of this machine"));
            }
            let mut kept = lock(&self.sandboxes);
            kept.made += 1;
            let id = SandboxId::new(format!("fake-{}", kept.made));
            let state = State {
                labels: spec.labels.clone(),
                secrets: spec
                    .forges
                    .iter()
                    .map(|forge| (forge.token.name.clone(), forge.token.value.clone()))
                    .collect(),
                ..State::default()
            };
            kept.by_id.insert(id.clone(), state);
            drop(kept);
            Ok(self.sandbox(id))
        })
    }

    fn attach<'a>(&'a self, id: &'a SandboxId) -> BoxFuture<'a, Result<Arc<dyn Sandbox>>> {
        Box::pin(async move {
            self.with(id, |_| ())?;
            Ok(self.sandbox(id.clone()))
        })
    }

    fn list<'a>(&'a self, labels: &'a Labels) -> BoxFuture<'a, Result<Vec<SandboxId>>> {
        Box::pin(async move {
            Ok(lock(&self.sandboxes)
                .by_id
                .iter()
                .filter(|(_, state)| labels.iter().all(|(name, value)| state.labels.get(name) == Some(value)))
                .map(|(id, _)| id.clone())
                .collect())
        })
    }

    fn stop<'a>(&'a self, id: &'a SandboxId) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.with(id, |state| {
                state.stopped = true;
                state.end_all();
            })
        })
    }

    fn start<'a>(&'a self, id: &'a SandboxId) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move { self.with(id, |state| state.stopped = false) })
    }

    fn destroy<'a>(&'a self, id: &'a SandboxId) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            if let Some(state) = lock(&self.sandboxes).by_id.remove(id) {
                state.end_all();
            }
            Ok(())
        })
    }

    fn renew<'a>(&'a self, name: &'a str, value: Option<&'a str>) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            for state in lock(&self.sandboxes).by_id.values_mut() {
                match value {
                    Some(value) => {
                        if let Some(kept) = state.secrets.get_mut(name) {
                            value.clone_into(kept);
                        }
                    }
                    None => {
                        state.secrets.remove(name);
                    }
                }
            }
            Ok(())
        })
    }
}

#[derive(Debug)]
struct FakeSandbox {
    id: SandboxId,
    provider: FakeProvider,
}

impl Sandbox for FakeSandbox {
    fn id(&self) -> &SandboxId {
        &self.id
    }

    fn workdir(&self) -> &Path {
        Path::new(WORKDIR)
    }

    fn exec(&self, command: Command) -> BoxFuture<'_, Result<Process>> {
        Box::pin(async move {
            let (stdin, its_stdin) = tokio::io::duplex(PIPE);
            let (its_stdout, stdout) = tokio::io::duplex(PIPE);
            let (its_stderr, stderr) = tokio::io::duplex(PIPE);
            let (end, ended) = watch::channel(None);
            self.provider.running(&self.id, |state| {
                let program = self.provider.programs.get(&command.program);
                let program = program.ok_or_else(|| Error::NoProgram(command.program.clone()))?;
                let streams = Streams {
                    stdin: Box::new(its_stdin),
                    stdout: Box::new(its_stdout),
                    stderr: Box::new(its_stderr),
                    files: state.files.clone(),
                    processes: state.processes.clone(),
                };
                let running = program(command, streams);
                let task = tokio::spawn(async move {
                    let code = running.await;
                    let _ = end.send(Some(Exit::code(code)));
                });
                lock(&state.processes).push(task.abort_handle());
                Ok(Process {
                    stdin: Box::new(stdin),
                    stdout: Box::new(stdout),
                    stderr: Box::new(stderr),
                    running: Box::new(FakeRunning {
                        ended,
                        task: task.abort_handle(),
                    }),
                })
            })?
        })
    }

    fn read<'a>(&'a self, path: &'a Path, limit: u64) -> BoxFuture<'a, Result<Vec<u8>>> {
        Box::pin(async move {
            let content = self.provider.running(&self.id, |state| state.files.get(path))?;
            let content = content.ok_or_else(|| Error::File {
                path: path.to_owned(),
                error: std::io::ErrorKind::NotFound.into(),
            })?;
            if content.len() as u64 > limit {
                return Err(Error::TooLarge {
                    path: path.to_owned(),
                    limit,
                });
            }
            Ok(content)
        })
    }

    fn write<'a>(&'a self, path: &'a Path, content: &'a [u8]) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move { self.provider.running(&self.id, |state| state.files.put(path, content)) })
    }
}

/// A fake program running, as a task.
struct FakeRunning {
    /// How it ended; its sender gone without a word, it was killed.
    ended: watch::Receiver<Option<Exit>>,
    task: AbortHandle,
}

impl Running for FakeRunning {
    fn ended(&mut self) -> BoxFuture<'_, Result<Exit>> {
        Box::pin(async move {
            let exit = self.ended.wait_for(Option::is_some).await;
            let exit = exit.ok().and_then(|exit| exit.clone());
            Ok(exit.unwrap_or_else(|| Exit {
                code: None,
                said: "killed".to_owned(),
            }))
        })
    }

    fn stop(mut self: Box<Self>) -> BoxFuture<'static, Result<()>> {
        Box::pin(async move {
            if tokio::time::timeout(GRACE, self.ended()).await.is_err() {
                self.task.abort();
                self.ended().await?;
            }
            Ok(())
        })
    }
}

impl Drop for FakeRunning {
    fn drop(&mut self) {
        self.task.abort();
    }
}
