//! What every provider passes, against the real thing: [`conformance!`](crate::conformance!) makes
//! a test of each check, from a [`Fixture`].
//!
//! A sandbox needs a POSIX `sh` for it, and `cat` and `sleep`. What a provider can't do
//! ([`Capabilities`](crate::Capabilities)) is checked to be refused. Every sandbox a check makes is
//! destroyed when it ends, failed or not.

#![expect(clippy::missing_panics_doc, reason = "every check panics when a provider fails it")]

use std::io::Write as _;
use std::panic::AssertUnwindSafe;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use futures::FutureExt as _;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

use crate::{
    Access, Command, Error, Forge, ForgeKind, GRACE, Labels, Output, Process, Repository, Sandbox, SandboxId,
    SandboxProvider, SandboxSpec, Secret,
};

/// What the suite is run on.
pub trait Fixture {
    /// The provider, as another run of Gargouille would connect to it: each call gives one that
    /// shares nothing with the others but the sandboxes themselves.
    fn provider(&self) -> Arc<dyn SandboxProvider>;

    /// A new sandbox to make: in a folder of its own, for a provider that works in folders.
    fn spec(&self) -> SandboxSpec;

    /// What the suite lacks to run here (a server to connect to, say): its checks are then skipped,
    /// each saying so.
    fn lacks(&self) -> Option<String> {
        None
    }
}

/// What the checks run in a sandbox.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Script {
    /// Gives back what it reads, until its input is closed.
    Echo,
    /// Says `out` on its output, `err` on its standard error, and ends with this code.
    Say(i32),
    /// Says its working directory, then what its variable `GARGOUILLE_TEST` holds.
    Where,
    /// Says every variable it has.
    Variables,
    /// Runs for a minute, whatever its input.
    Linger,
    /// Starts another process, which writes `late` in this file a second later; and waits for it.
    WriteLater(String),
    /// Adds a line to this file every tenth of a second, whatever its input and whoever asks it to
    /// end.
    Refuse(String),
    /// Starts another process that does as [`Refuse`](Self::Refuse), and ends at once.
    LeaveBehind(String),
}

impl Script {
    /// It, for `sh`.
    #[must_use]
    pub fn command(&self) -> Command {
        let script = match self {
            Self::Echo => "exec cat".to_owned(),
            Self::Say(code) => format!("echo out; echo err >&2; exit {code}"),
            Self::Where => "pwd; echo \"$GARGOUILLE_TEST\"".to_owned(),
            Self::Variables => "export -p".to_owned(),
            Self::Linger => "sleep 60".to_owned(),
            Self::WriteLater(file) => format!("(sleep 1; echo late > {file}) & wait"),
            Self::Refuse(file) => refuse(file),
            Self::LeaveBehind(file) => format!("({}) >/dev/null 2>&1 &", refuse(file)),
        };
        Command::new("sh", ["-c".to_owned(), script])
    }
}

fn refuse(file: &str) -> String {
    format!("trap '' TERM; while :; do echo on >> {file}; sleep 0.1; done")
}

/// Makes a `#[tokio::test]` of each check of the suite, on the [`Fixture`] `$fixture` makes; of those
/// named only, after a `;`, where not all can run.
#[macro_export]
macro_rules! conformance {
    ($fixture:expr) => {
        $crate::conformance!($fixture;
            a_program_reads_and_writes_as_it_goes
            what_a_program_reads_and_writes_is_any_bytes
            a_program_s_streams_and_code_are_its_own
            a_command_runs_in_the_workspace_with_its_variables
            a_program_not_there_is_said
            a_process_that_lingers_is_stopped
            a_process_that_refuses_to_end_is_killed
            a_process_dropped_is_killed
            what_a_process_starts_ends_with_it_or_with_its_sandbox
            files_are_read_and_written
            a_file_too_large_is_not_read
            a_sandbox_is_found_again
            sandboxes_are_listed_by_their_labels
            a_sandbox_stopped_keeps_its_workspace
            a_sandbox_destroyed_is_gone_but_for_a_folder_given
            a_workspace_it_can_t_make_is_refused
            a_token_is_kept_from_what_runs_there);
    };
    ($fixture:expr; $($check:ident)+) => {
        $(
            #[tokio::test]
            async fn $check() {
                $crate::conformance::run(&$fixture, $crate::conformance::$check).await;
            }
        )+
    };
}

/// A check on its [`Fixture`], and the sandboxes it made.
pub struct Checked<'a> {
    fixture: &'a dyn Fixture,
    made: Mutex<Vec<SandboxId>>,
}

impl std::fmt::Debug for Checked<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Checked")
            .field("made", &self.made)
            .finish_non_exhaustive()
    }
}

impl Checked<'_> {
    /// The provider, connected to anew.
    pub fn provider(&self) -> Arc<dyn SandboxProvider> {
        self.fixture.provider()
    }

    /// A sandbox made as `spec` says, destroyed with the check.
    async fn create(&self, spec: &SandboxSpec) -> Arc<dyn Sandbox> {
        let sandbox = self.provider().create(spec).await.expect("a sandbox is made");
        self.made
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(sandbox.id().clone());
        sandbox
    }

    /// One as the fixture says, destroyed with the check.
    pub async fn made(&self) -> Arc<dyn Sandbox> {
        self.create(&self.fixture.spec()).await
    }
}

/// Runs `check` on `fixture`, then destroys the sandboxes it made, whether it passed or not. Skipped
/// when the fixture lacks something.
pub async fn run(fixture: &dyn Fixture, check: impl AsyncFnOnce(&Checked<'_>)) {
    if let Some(lacking) = fixture.lacks() {
        // Written directly: `eprintln!` in a test that passes is not shown.
        let said = format!("skipped: {lacking}\n");
        std::io::stderr().write_all(said.as_bytes()).expect("it is said");
        return;
    }
    let checked = Checked {
        fixture,
        made: Mutex::default(),
    };
    let passed = AssertUnwindSafe(check(&checked)).catch_unwind().await;
    let made = checked.made.into_inner().unwrap_or_else(PoisonError::into_inner);
    let provider = fixture.provider();
    let mut left = Vec::new();
    for id in made {
        if let Err(error) = provider.destroy(&id).await {
            left.push(format!("{id}: {error}"));
        }
    }
    if let Err(failed) = passed {
        std::panic::resume_unwind(failed);
    }
    assert!(left.is_empty(), "not destroyed: {left:?}");
}

/// A label's value no other check has, in this run or another.
fn unique() -> String {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |since| since.as_millis());
    let next = NEXT.fetch_add(1, Ordering::Relaxed);
    format!("test-{now}-{}-{next}", std::process::id())
}

async fn started(sandbox: &dyn Sandbox, command: Command) -> Process {
    sandbox.exec(command).await.expect("the program starts")
}

async fn all(mut output: Output) -> Vec<u8> {
    let mut read = Vec::new();
    output.read_to_end(&mut read).await.expect("the output is read");
    read
}

async fn text(output: Output) -> String {
    String::from_utf8(all(output).await).expect("the output is text")
}

/// Each line sent comes back before the next is.
pub async fn a_program_reads_and_writes_as_it_goes(checked: &Checked<'_>) {
    let sandbox = checked.made().await;
    let mut process = started(&*sandbox, Script::Echo.command()).await;
    for line in ["one\n", "two\n"] {
        process.stdin.write_all(line.as_bytes()).await.expect("it reads");
        process.stdin.flush().await.expect("it reads");
        let mut back = vec![0; line.len()];
        process.stdout.read_exact(&mut back).await.expect("it answers");
        assert_eq!(back, line.as_bytes());
    }
    drop(process.stdin);
    assert_eq!(all(process.stdout).await, b"", "its input closed, it ends");
    assert_eq!(process.running.ended().await.expect("its end is known").code, Some(0));
}

/// A megabyte of every byte, read while it is written.
pub async fn what_a_program_reads_and_writes_is_any_bytes(checked: &Checked<'_>) {
    let sandbox = checked.made().await;
    let process = started(&*sandbox, Script::Echo.command()).await;
    let sent: Vec<u8> = (0..=u8::MAX).cycle().take(1 << 20).collect();
    let mut stdin = process.stdin;
    let write = async {
        stdin.write_all(&sent).await.expect("it reads");
        drop(stdin);
    };
    let ((), back) = tokio::join!(write, all(process.stdout));
    assert!(back == sent, "{} bytes came back, not the same", back.len());
}

/// Its output, its standard error and its exit code are told apart.
pub async fn a_program_s_streams_and_code_are_its_own(checked: &Checked<'_>) {
    let sandbox = checked.made().await;
    let mut process = started(&*sandbox, Script::Say(3).command()).await;
    let (out, err) = tokio::join!(text(process.stdout), text(process.stderr));
    assert_eq!((out.trim(), err.trim()), ("out", "err"));
    let exit = process.running.ended().await.expect("its end is known");
    assert_eq!(exit.code, Some(3), "{exit}");
    let again = process.running.ended().await.expect("asked again");
    assert_eq!(again, exit);
}

/// In [`Sandbox::workdir`] unless said, a relative directory being in it; its variables over the
/// sandbox's.
pub async fn a_command_runs_in_the_workspace_with_its_variables(checked: &Checked<'_>) {
    let sandbox = checked.made().await;
    sandbox
        .write(Path::new("below/file"), b"")
        .await
        .expect("it is written");
    let whole = sandbox.workdir().join("below");
    for (dir, within) in [(None, ""), (Some(whole), "below"), (Some("below".into()), "below")] {
        let command = Command {
            env: vec![("GARGOUILLE_TEST".to_owned(), "a value".to_owned())],
            dir,
            ..Script::Where.command()
        };
        let said = text(started(&*sandbox, command).await.stdout).await;
        let mut lines = said.lines();
        let at = PathBuf::from(lines.next().expect("its directory"));
        // Links followed or not, the end of the path says it.
        let expected = sandbox.workdir().join(within);
        let expected = expected.components().as_path();
        assert_eq!(at.file_name(), expected.file_name(), "{}", at.display());
        assert_eq!(lines.next(), Some("a value"));
    }
}

/// [`Error::NoProgram`], and [`SandboxProvider::finds`] agrees when it can tell. A word a shell alone
/// knows is no program.
pub async fn a_program_not_there_is_said(checked: &Checked<'_>) {
    let sandbox = checked.made().await;
    for missing in ["gargouille-no-such-program", "export"] {
        let refused = sandbox.exec(Command::new(missing, [""; 0])).await;
        assert!(
            matches!(&refused, Err(Error::NoProgram(program)) if program == missing),
            "{refused:?}"
        );
    }
    assert!(checked.provider().finds("sh"), "`sh`, which the checks run");
}

/// One that does not end with its input is ended after [`GRACE`].
pub async fn a_process_that_lingers_is_stopped(checked: &Checked<'_>) {
    let sandbox = checked.made().await;
    let process = started(&*sandbox, Script::Linger.command()).await;
    drop(process.stdin);
    let asked = Instant::now();
    process.running.stop().await.expect("it is stopped");
    let took = asked.elapsed();
    assert!(took >= GRACE, "left no time to end by itself: {took:?}");
    assert!(took < GRACE * 4, "stopped after {took:?}");
}

/// One that does not end when it is asked to either.
pub async fn a_process_that_refuses_to_end_is_killed(checked: &Checked<'_>) {
    let sandbox = checked.made().await;
    let process = refusing(&*sandbox).await;
    drop(process.stdin);
    process.running.stop().await.expect("it is stopped");
    assert!(!goes_on(&*sandbox).await);
}

/// At once, its streams held or not.
pub async fn a_process_dropped_is_killed(checked: &Checked<'_>) {
    let sandbox = checked.made().await;
    let process = refusing(&*sandbox).await;
    let _streams = (process.stdin, process.stdout, process.stderr);
    drop(process.running);
    assert!(!goes_on(&*sandbox).await);
}

/// Stopping the sandbox ends what a process left running there. Where a sandbox can't be stopped, it
/// ends with the process: dropped while it runs, or stopped or dropped once it ended by itself.
pub async fn what_a_process_starts_ends_with_it_or_with_its_sandbox(checked: &Checked<'_>) {
    let provider = checked.provider();
    let sandbox = checked.made().await;
    let left = async || {
        let mut process = started(&*sandbox, Script::LeaveBehind(ON.to_owned()).command()).await;
        let exit = process.running.ended().await.expect("its end is known");
        assert_eq!(exit.code, Some(0), "{exit}");
        began(&*sandbox).await.expect("what it left runs");
        assert!(goes_on(&*sandbox).await, "what it left ended by itself");
        process.running
    };
    if provider.capabilities().stops {
        drop(left().await);
        provider.stop(sandbox.id()).await.expect("it stops");
        provider.start(sandbox.id()).await.expect("it starts again");
        assert!(!goes_on(&*sandbox).await);
        return;
    }
    left().await.stop().await.expect("it is stopped");
    assert!(!goes_on(&*sandbox).await, "stopped");
    drop(left().await);
    assert!(!goes_on(&*sandbox).await, "dropped");
    let running = started(&*sandbox, Script::WriteLater("late".to_owned()).command()).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    drop(running);
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let late = sandbox.read(Path::new("late"), 16).await;
    assert!(matches!(late, Err(Error::File { .. })), "it went on: {late:?}");
}

/// The file [`Script::Refuse`] adds to in the checks.
const ON: &str = "on";

/// [`Script::Refuse`], once it began.
async fn refusing(sandbox: &dyn Sandbox) -> Process {
    let mut process = started(sandbox, Script::Refuse(ON.to_owned()).command()).await;
    if let Err(error) = began(sandbox).await {
        let ended = process.running.ended().now_or_never();
        panic!("it writes nothing ({error}), its end: {ended:?}");
    }
    process
}

/// Waits for [`ON`] to be there; as long as a check has patience for.
async fn began(sandbox: &dyn Sandbox) -> crate::Result<()> {
    let asked = Instant::now();
    loop {
        match sandbox.read(Path::new(ON), 1 << 20).await {
            Ok(_) => return Ok(()),
            Err(error) if asked.elapsed() > GRACE * 2 => return Err(error),
            Err(_) => tokio::time::sleep(Duration::from_millis(20)).await,
        }
    }
}

/// Whether something still adds to [`ON`], which is there, a moment after it was to end.
async fn goes_on(sandbox: &dyn Sandbox) -> bool {
    let held = async || {
        tokio::time::sleep(Duration::from_millis(500)).await;
        sandbox.read(Path::new(ON), 1 << 20).await.expect("it is read")
    };
    held().await != held().await
}

/// In the workspace or by their whole path, whatever they hold, the folders above them made.
pub async fn files_are_read_and_written(checked: &Checked<'_>) {
    let sandbox = checked.made().await;
    let content: Vec<u8> = (0..=u8::MAX).collect();
    let path = Path::new("some/folder/file");
    for content in [content.as_slice(), b"over", b""] {
        sandbox.write(path, content).await.expect("it is written");
        assert_eq!(sandbox.read(path, 256).await.expect("it is read"), content);
    }
    let whole = sandbox.workdir().join(path);
    sandbox
        .write(&whole, b"by its whole path")
        .await
        .expect("it is written");
    let roundabout = Path::new("./some/other/../folder/file");
    sandbox
        .write(Path::new("some/other/file"), b"")
        .await
        .expect("it is written");
    for path in [path, roundabout] {
        assert_eq!(sandbox.read(path, 256).await.expect("the same"), b"by its whole path");
    }
    let missing = sandbox.read(Path::new("missing"), 1).await;
    assert!(
        matches!(&missing, Err(Error::File { error, .. }) if error.kind() == std::io::ErrorKind::NotFound),
        "{missing:?}"
    );
}

/// [`Error::TooLarge`] a byte over the limit, read at the limit.
pub async fn a_file_too_large_is_not_read(checked: &Checked<'_>) {
    let sandbox = checked.made().await;
    let path = Path::new("file");
    sandbox.write(path, b"12345").await.expect("it is written");
    assert_eq!(sandbox.read(path, 5).await.expect("at the limit"), b"12345");
    let refused = sandbox.read(path, 4).await;
    assert!(matches!(refused, Err(Error::TooLarge { limit: 4, .. })), "{refused:?}");
}

/// By its id, by another run of Gargouille, with what it holds; one that never was is gone.
pub async fn a_sandbox_is_found_again(checked: &Checked<'_>) {
    let sandbox = checked.made().await;
    sandbox.write(Path::new("kept"), b"kept").await.expect("it is written");
    let id = sandbox.id().clone();
    let at = sandbox.workdir().to_owned();
    drop(sandbox);
    let again = checked.provider().attach(&id).await.expect("it is there");
    assert_eq!((again.id(), again.workdir()), (&id, at.as_path()));
    assert_eq!(again.read(Path::new("kept"), 16).await.expect("it is read"), b"kept");
    let never = SandboxId::new(format!("{id}-never"));
    let gone = checked.provider().attach(&never).await;
    assert!(matches!(&gone, Err(Error::Gone(id)) if *id == never), "{gone:?}");
}

/// Those made with all the labels asked, by any run; none when the provider keeps none.
pub async fn sandboxes_are_listed_by_their_labels(checked: &Checked<'_>) {
    let provider = checked.provider();
    let labels = |all: &[(&str, &str)]| -> Labels {
        all.iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect()
    };
    // Its own, among what other checks make at the same provider.
    let engine = unique();
    let mut ids = Vec::new();
    for session in ["1", "2"] {
        let spec = SandboxSpec {
            labels: labels(&[("engine", &engine), ("session", session)]),
            ..checked.fixture.spec()
        };
        ids.push(checked.create(&spec).await.id().clone());
    }
    ids.sort();
    let listed = async |asked: &[(&str, &str)]| {
        let mut found = checked.provider().list(&labels(asked)).await.expect("they are listed");
        found.sort();
        found
    };
    if !provider.capabilities().listed {
        assert_eq!(listed(&[("engine", &engine)]).await, []);
        return;
    }
    assert_eq!(listed(&[("engine", &engine)]).await, ids);
    assert_eq!(listed(&[("engine", &engine), ("session", "1")]).await.len(), 1);
    assert_eq!(listed(&[("engine", &engine), ("session", "3")]).await, []);
    provider.destroy(&ids[0]).await.expect("it is destroyed");
    assert_eq!(listed(&[("engine", &engine)]).await, ids[1..]);
}

/// Stopped and started again, twice each to no effect, its files are there and what ran is not.
pub async fn a_sandbox_stopped_keeps_its_workspace(checked: &Checked<'_>) {
    let provider = checked.provider();
    let sandbox = checked.made().await;
    let id = sandbox.id().clone();
    if !provider.capabilities().stops {
        for refused in [provider.stop(&id).await, provider.start(&id).await] {
            assert!(matches!(refused, Err(Error::Unsupported(_))), "{refused:?}");
        }
        return;
    }
    sandbox.write(Path::new("kept"), b"kept").await.expect("it is written");
    let mut process = started(&*sandbox, Script::Linger.command()).await;
    for _ in 0..2 {
        provider.stop(&id).await.expect("it stops");
    }
    let ended = tokio::time::timeout(GRACE * 4, process.running.ended()).await;
    assert!(ended.is_ok(), "what ran in it ended");
    let stopped = checked.provider().attach(&id).await.expect("it is found, stopped");
    let refusals = [
        stopped.exec(Script::Say(0).command()).await.map(drop),
        stopped.read(Path::new("kept"), 16).await.map(drop),
        stopped.write(Path::new("kept"), b"").await,
    ];
    for refused in refusals {
        assert!(
            matches!(&refused, Err(Error::Stopped(stopped)) if *stopped == id),
            "{refused:?}"
        );
    }
    for _ in 0..2 {
        provider.start(&id).await.expect("it starts again");
    }
    let again = checked.provider().attach(&id).await.expect("it is there");
    assert_eq!(again.read(Path::new("kept"), 16).await.expect("it is read"), b"kept");
    let said = text(started(&*again, Script::Say(0).command()).await.stdout).await;
    assert_eq!(said.trim(), "out", "programs run in it again");
    provider.destroy(&id).await.expect("it is destroyed");
    for refused in [provider.stop(&id).await, provider.start(&id).await] {
        assert!(matches!(&refused, Err(Error::Gone(gone)) if *gone == id), "{refused:?}");
    }
}

/// Twice to no effect. A workspace of its own goes with it; a folder it was given stays.
pub async fn a_sandbox_destroyed_is_gone_but_for_a_folder_given(checked: &Checked<'_>) {
    let provider = checked.provider();
    let sandbox = checked.made().await;
    sandbox
        .write(Path::new("file"), b"theirs")
        .await
        .expect("it is written");
    let id = sandbox.id().clone();
    for _ in 0..2 {
        provider.destroy(&id).await.expect("it is destroyed");
    }
    if provider.capabilities().folders {
        let kept = std::fs::read(sandbox.workdir().join("file"));
        assert_eq!(kept.expect("the folder stays"), b"theirs");
    } else {
        let gone = checked.provider().attach(&id).await;
        assert!(matches!(gone, Err(Error::Gone(_))), "{gone:?}");
        let refused = sandbox.exec(Command::new("gargouille-no-such-program", [""; 0])).await;
        assert!(
            matches!(refused, Err(Error::Gone(_))),
            "whatever is asked of it: {refused:?}"
        );
    }
}

/// A folder of this machine, or a workspace of its own: the one it can't do is refused, and so is
/// a folder that is not there.
pub async fn a_workspace_it_can_t_make_is_refused(checked: &Checked<'_>) {
    let provider = checked.provider();
    let folders = provider.capabilities().folders;
    let other = SandboxSpec {
        folder: (!folders).then(std::env::temp_dir),
        ..checked.fixture.spec()
    };
    let refused = provider.create(&other).await;
    assert!(matches!(refused, Err(Error::Unsupported(_))), "{refused:?}");
    if folders {
        let missing = SandboxSpec::in_folder(std::env::temp_dir().join("gargouille-no-such-folder"));
        let refused = provider.create(&missing).await;
        assert!(matches!(refused, Err(Error::File { .. })), "{refused:?}");
    }
}

/// What runs in a sandbox sees a placeholder where its tools look for the token, the same once the
/// token was renewed or taken. A provider that would show the token is not given it.
pub async fn a_token_is_kept_from_what_runs_there(checked: &Checked<'_>) {
    let provider = checked.provider();
    let token = Secret {
        name: unique(),
        value: "the-first-token".to_owned(),
    };
    let spec = SandboxSpec {
        forges: vec![Forge {
            kind: ForgeKind::GitHub,
            git: "https://github.com".to_owned(),
            api: "https://api.github.com".to_owned(),
            repositories: vec![Repository {
                path: "acme/widget".to_owned(),
                number: 1,
                access: Access::Read,
            }],
            graphql: false,
            token: token.clone(),
        }],
        ..checked.fixture.spec()
    };
    if !provider.capabilities().keeps_secrets {
        let refused = provider.create(&spec).await;
        assert!(matches!(refused, Err(Error::Unsupported(_))), "{refused:?}");
        return;
    }
    let sandbox = checked.create(&spec).await;
    let seen = async || {
        let process = started(&*sandbox, Script::Variables.command()).await;
        let said = text(process.stdout).await;
        for value in ["the-first-token", "the-second-token"] {
            assert!(!said.contains(value), "the token is there");
        }
        let mut lines = said.lines();
        let line = lines.find(|line| line.contains("GH_TOKEN="));
        line.expect("the tools find a placeholder").to_owned()
    };
    let placeholder = seen().await;
    for value in [Some("the-second-token"), None] {
        provider.renew(&token.name, value).await.expect("it is renewed");
        if value.is_some() {
            assert!(
                seen().await == placeholder,
                "what runs already would not have the new one"
            );
        }
    }
}
