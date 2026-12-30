//! Running `git`, a subprocess: the program found on `PATH` (or the one configured), what it is
//! given, what it answers, bounded. What reads an answer asks for whatever [`Runs`] git, not for this
//! machine's.
//!
//! **Credentials.** A process that talks to a forge gets the connection's token in its
//! environment only, for that one process, scoped to the one repository URL it fetches from or
//! pushes to:
//!
//! ```text
//! GIT_CONFIG_COUNT=5
//! GIT_CONFIG_KEY_0=http.<the repository's URL>/.extraHeader
//! GIT_CONFIG_VALUE_0=Authorization: Basic <base64 of user:token>
//! GIT_CONFIG_KEY_1=credential.helper
//! GIT_CONFIG_VALUE_1=
//! GIT_CONFIG_KEY_2=http.followRedirects
//! GIT_CONFIG_VALUE_2=false
//! GIT_CONFIG_KEY_3=http.<the forge's base URL>.followRedirects
//! GIT_CONFIG_VALUE_3=false
//! GIT_CONFIG_KEY_4=http.<the repository's URL>/.followRedirects
//! GIT_CONFIG_VALUE_4=false
//! GIT_TERMINAL_PROMPT=0
//! ```
//!
//! The empty `credential.helper` resets the list of helpers: none the user, the repository or the
//! system configured is asked (nor given what is in the environment), and none answers for
//! another account when the forge refuses the token.
//!
//! The header goes to the repository's URL only (git's `http.<url>.*`, matched against the URL
//! it is given, with the `/` git ends it with): another repository, another remote, a URL
//! rewritten by an `insteadOf` never gets it. A redirect is never followed: git chooses its
//! `http.<url>.*` settings once, for the URL it is given, then sends them with every request, and
//! after a redirect (followed by default on the first request, `http.followRedirects=initial`)
//! it makes the next requests from the new base URL, whatever its host: the header with them. Git
//! takes the setting of the most specific URL (host, then path, then user name) whatever the file,
//! the last one read when two are as specific; `followRedirects=false` is set for exactly the
//! URL the header goes to, which nothing is more specific than, as a command's setting, read
//! last: no configuration of the user, the repository or the system follows a redirect with the
//! header (nor a `GIT_CONFIG_PARAMETERS` of Gargouille's environment, read after these: not
//! given on). A forge redirecting fails instead. The token is never in an argument, a remote URL,
//! `.git/config` or a credential store (git keeps a header to itself), and never in an error: what git says is
//! redacted before it is told. Gargouille's git runs no repository hooks (`core.hooksPath` to an
//! empty directory, `--no-verify` on a push): a hook inheriting the environment could show the
//! token to anything it runs.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Stdio;

use base64::Engine as _;
use futures::future::BoxFuture;
use gargouille_sandbox::{Exit, Output, Process, Running};
use gargouille_source::GitAccess;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

use crate::{Error, Result};

/// How much of what git writes on its standard error is kept for an error.
pub(crate) const STDERR_BYTES: u64 = 16 * 1024;

/// How much a git process may answer by default: refs, ids, a few lines.
pub(crate) const ANSWER_BYTES: u64 = 4 * 1024 * 1024;

/// Variables of Gargouille's own environment that would point git elsewhere: never given on.
const POINTING_ELSEWHERE: &[&str] = &[
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_COMMON_DIR",
    "GIT_NAMESPACE",
];

/// How Gargouille runs git.
#[derive(Debug, Clone)]
pub(crate) struct Git {
    /// The program; `None`: `git`, found on `PATH` when it runs.
    program: Option<PathBuf>,
    /// Added to every process's environment (tests keep the user's configuration out).
    environment: Vec<(String, String)>,
    /// An empty directory: the hooks of Gargouille's git, none.
    no_hooks: PathBuf,
}

/// A connection's token, for the git processes that talk to its forge: in their environment only.
/// Never printed.
pub(crate) struct Credentials {
    /// The forge's base URL.
    base_url: String,
    /// The repository's URL, ending with `/` as git ends it before matching `http.<url>.*`.
    url: String,
    /// `Authorization: Basic …`.
    header: String,
    /// What is redacted from anything git says: the token, the header's value.
    secrets: Vec<String>,
}

impl std::fmt::Debug for Credentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Credentials")
            .field("url", &self.url)
            .finish_non_exhaustive()
    }
}

impl Credentials {
    /// `token`, as the forge `access` describes takes it: the password of its user name, sent
    /// only to the repository at `url`, never after a redirect.
    pub(crate) fn new(access: &GitAccess, url: &str, token: &str) -> Self {
        let basic = base64::engine::general_purpose::STANDARD.encode(format!("{}:{token}", access.username));
        let url = if url.ends_with('/') {
            url.to_owned()
        } else {
            format!("{url}/")
        };
        Self {
            base_url: access.base_url.clone(),
            url,
            header: format!("Authorization: Basic {basic}"),
            secrets: vec![token.to_owned(), basic],
        }
    }

    /// `text`, without the token in any form.
    pub(crate) fn redact(&self, text: &str) -> String {
        self.secrets
            .iter()
            .filter(|secret| !secret.is_empty())
            .fold(text.to_owned(), |text, secret| {
                text.replace(secret.as_str(), "{redacted}")
            })
    }
}

/// One git process: where, what, with which token, and what more in its environment.
pub(crate) struct Run<'a> {
    /// Its working directory.
    pub dir: &'a Path,
    /// Its arguments, after the options Gargouille always gives.
    pub args: Vec<OsString>,
    /// The token, for a process talking to a forge.
    pub credentials: Option<&'a Credentials>,
    /// More variables (a temporary index, an author).
    pub env: Vec<(&'static str, OsString)>,
    /// How much it may answer; beyond, it is ended and fails.
    pub limit: u64,
    /// What it reads: a few lines.
    pub input: String,
}

impl<'a> Run<'a> {
    /// `args` in `dir`, without a token.
    pub(crate) fn new<I, S>(dir: &'a Path, args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        Self {
            dir,
            args: args.into_iter().map(|arg| arg.as_ref().to_owned()).collect(),
            credentials: None,
            env: Vec::new(),
            limit: ANSWER_BYTES,
            input: String::new(),
        }
    }

    /// With `credentials`, for a process talking to a forge.
    pub(crate) fn credentials(mut self, credentials: Option<&'a Credentials>) -> Self {
        self.credentials = credentials;
        self
    }

    /// With `name` set to `value` in its environment.
    pub(crate) fn env(mut self, name: &'static str, value: impl Into<OsString>) -> Self {
        self.env.push((name, value.into()));
        self
    }

    /// Answering `limit` bytes at most.
    pub(crate) fn limit(mut self, limit: u64) -> Self {
        self.limit = limit;
        self
    }

    /// Reading `input`.
    pub(crate) fn input(mut self, input: String) -> Self {
        self.input = input;
        self
    }

    /// What it runs, for an error: its arguments, redacted.
    fn described(&self) -> String {
        let args: Vec<String> = self.args.iter().map(|arg| arg.to_string_lossy().into_owned()).collect();
        let text = format!("git {}", args.join(" "));
        self.credentials
            .map_or(text.clone(), |credentials| credentials.redact(&text))
    }
}

impl Git {
    /// Git as `program` (`None`: found on `PATH`), with `environment` added to each process; its
    /// hooks off through `no_hooks`, an empty directory created when needed.
    pub(crate) fn new(program: Option<PathBuf>, environment: Vec<(String, String)>, no_hooks: PathBuf) -> Self {
        Self {
            program,
            environment,
            no_hooks,
        }
    }

    /// The process `run` describes, not started: its program, arguments and environment.
    pub(crate) fn command(&self, run: &Run<'_>) -> Result<tokio::process::Command> {
        let program = match &self.program {
            Some(program) => program.clone(),
            None => gargouille_platform::find_program("git")
                .ok_or_else(|| Error::Git("git is not installed (not found on PATH)".into()))?,
        };
        let mut command = tokio::process::Command::new(program);
        let mut hooks = OsString::from("core.hooksPath=");
        hooks.push(&self.no_hooks);
        command
            .arg("-c")
            .arg(hooks)
            .args(&run.args)
            .current_dir(run.dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        // The app has no console in a release build: without this, Windows opens a console window
        // for each git.
        #[cfg(windows)]
        command.creation_flags(crate::CREATE_NO_WINDOW);
        for name in POINTING_ELSEWHERE {
            command.env_remove(name);
        }
        command.envs(self.environment.iter().map(|(name, value)| (name, value)));
        command.env("GIT_TERMINAL_PROMPT", "0");
        if let Some(credentials) = run.credentials {
            // Read after `GIT_CONFIG_COUNT`: it would win over a setting as specific.
            command.env_remove("GIT_CONFIG_PARAMETERS");
            let settings = [
                (
                    format!("http.{}.extraHeader", credentials.url),
                    credentials.header.as_str(),
                ),
                ("credential.helper".to_owned(), ""),
                ("http.followRedirects".to_owned(), "false"),
                (format!("http.{}.followRedirects", credentials.base_url), "false"),
                (format!("http.{}.followRedirects", credentials.url), "false"),
            ];
            command.env("GIT_CONFIG_COUNT", settings.len().to_string());
            for (index, (key, value)) in settings.iter().enumerate() {
                command
                    .env(format!("GIT_CONFIG_KEY_{index}"), key)
                    .env(format!("GIT_CONFIG_VALUE_{index}"), value);
            }
        }
        command.envs(run.env.iter().map(|(name, value)| (name, value)));
        Ok(command)
    }
}

impl Runs for Git {
    fn start<'a>(&'a self, run: &'a Run<'_>) -> BoxFuture<'a, Result<Process>> {
        Box::pin(async move {
            if !self.no_hooks.is_dir() {
                tokio::fs::create_dir_all(&self.no_hooks)
                    .await
                    .map_err(|error| Error::Git(format!("cannot create {}: {error}", self.no_hooks.display())))?;
            }
            let mut child = self
                .command(run)?
                .spawn()
                .map_err(|error| Error::Git(format!("cannot run {}: {error}", run.described())))?;
            let (Some(stdin), Some(stdout), Some(stderr)) =
                (child.stdin.take(), child.stdout.take(), child.stderr.take())
            else {
                unreachable!("the three streams are piped");
            };
            Ok(Process {
                stdin: Box::new(stdin),
                stdout: Box::new(stdout),
                stderr: Box::new(stderr),
                running: Box::new(Here(child)),
            })
        })
    }
}

/// A git of this machine: it holds nothing to end well, so stopping it kills it.
struct Here(tokio::process::Child);

impl Running for Here {
    fn ended(&mut self) -> BoxFuture<'_, gargouille_sandbox::Result<Exit>> {
        Box::pin(async move {
            let status = self.0.wait().await.map_err(failed)?;
            Ok(Exit {
                code: status.code(),
                said: status.to_string(),
            })
        })
    }

    fn stop(mut self: Box<Self>) -> BoxFuture<'static, gargouille_sandbox::Result<()>> {
        Box::pin(async move { self.0.kill().await.map_err(failed) })
    }
}

#[expect(clippy::needless_pass_by_value, reason = "for `map_err`")]
fn failed(error: std::io::Error) -> gargouille_sandbox::Error {
    gargouille_sandbox::Error::Failed(error.to_string())
}

/// What runs git, wherever that is: a process, whose answer is read the same way.
pub(crate) trait Runs: Sync {
    /// Starts the git `run` describes.
    fn start<'a>(&'a self, run: &'a Run<'_>) -> BoxFuture<'a, Result<Process>>;

    /// Runs `run`: its standard output, whole up to its limit. A failure says what git said,
    /// redacted.
    fn bytes<'a>(&'a self, run: Run<'a>) -> BoxFuture<'a, Result<Vec<u8>>> {
        Box::pin(async move { answered(self.start(&run).await?, &run).await })
    }

    /// Runs `run`: its standard output as text, trimmed of a final newline.
    fn output<'a>(&'a self, run: Run<'a>) -> BoxFuture<'a, Result<String>> {
        Box::pin(async move {
            let bytes = self.bytes(run).await?;
            let mut text = String::from_utf8_lossy(&bytes).into_owned();
            while text.ends_with(['\n', '\r']) {
                text.pop();
            }
            Ok(text)
        })
    }

    /// Runs `run`: whether it succeeded, for a question git answers by its status.
    fn status<'a>(&'a self, run: Run<'a>) -> BoxFuture<'a, Result<bool>> {
        Box::pin(async move {
            match self.bytes(run).await {
                Ok(_) => Ok(true),
                Err(Error::Git(_) | Error::GitTooLarge { .. }) => Ok(false),
                Err(error) => Err(error),
            }
        })
    }
}

/// What `process`, started for `run`, answers once its input is closed.
async fn answered(process: Process, run: &Run<'_>) -> Result<Vec<u8>> {
    let Process {
        mut stdin,
        stdout,
        stderr,
        mut running,
    } = process;
    // One that ended before it read all says why.
    let _ = stdin.write_all(run.input.as_bytes()).await;
    let _ = stdin.shutdown().await;
    drop(stdin);
    let failed = |error: &dyn std::fmt::Display| Error::Git(format!("{}: {error}", run.described()));
    let reading_out = bounded(stdout, run.limit, false);
    let reading_err = bounded(stderr, STDERR_BYTES, true);
    tokio::pin!(reading_out, reading_err);
    let mut said = None;
    let out = loop {
        tokio::select! {
            out = &mut reading_out => break out,
            err = &mut reading_err, if said.is_none() => said = Some(err),
        }
    };
    // Too much on its standard output (or failing to read it) ends git at once, whatever it still
    // does: its standard error is then not waited for.
    let out = match out {
        Ok((out, true)) => out,
        Ok((_, false)) => {
            let _ = running.stop().await;
            return Err(Error::GitTooLarge {
                what: run.described(),
                limit: run.limit,
            });
        }
        Err(error) => {
            let _ = running.stop().await;
            return Err(failed(&error));
        }
    };
    let said = match said {
        Some(said) => said,
        None => reading_err.await,
    };
    let exit = running.ended().await.map_err(|error| failed(&error))?;
    if exit.code == Some(0) {
        return Ok(out);
    }
    let said = said.map_or_else(
        |_| String::new(),
        |(said, _)| String::from_utf8_lossy(&said).trim().to_owned(),
    );
    Err(Error::Git(format!(
        "{} failed ({exit}): {}",
        run.described(),
        run.credentials.map_or(said.clone(), |c| c.redact(&said))
    )))
}

/// Runs `from` and `to`, each by its git, what the first answers being what the second reads.
pub(crate) async fn pour(from: (&dyn Runs, Run<'_>), to: (&dyn Runs, Run<'_>)) -> Result<()> {
    let mut giving = from.0.start(&from.1).await?;
    let mut taking = to.0.start(&to.1).await?;
    let mut given = std::mem::replace(&mut giving.stdout, Box::new(tokio::io::empty()));
    let mut taken = std::mem::replace(&mut taking.stdin, Box::new(tokio::io::sink()));
    let passing = async move {
        let mut buffer = vec![0; 64 * 1024];
        loop {
            let read = given
                .read(&mut buffer)
                .await
                .map_err(|error| Some(Error::Git(error.to_string())))?;
            // One that takes no more ended, and says why itself: the one giving ends with this.
            let passed = match read {
                0 => taken.shutdown().await,
                read => taken.write_all(&buffer[..read]).await,
            };
            passed.map_err(|_| None)?;
            if read == 0 {
                return Ok(());
            }
        }
    };
    let giving = async { answered(giving, &from.1).await.map_err(Some) };
    let (given, taken) = tokio::join!(async { tokio::try_join!(passing, giving) }, answered(taking, &to.1));
    // The first to fail is why the other did.
    match given {
        Err(Some(error)) => Err(error),
        Ok(_) | Err(None) => taken.map(drop),
    }
}

/// What `stream` says, `limit` bytes at most, and whether that was all. With `drain`, the rest is
/// read and dropped, so the process never blocks writing it; without, the caller ends it.
async fn bounded(mut stream: Output, limit: u64, drain: bool) -> std::io::Result<(Vec<u8>, bool)> {
    let mut kept = Vec::new();
    (&mut stream).take(limit).read_to_end(&mut kept).await?;
    let mut probe = [0_u8; 1];
    if stream.read(&mut probe).await? == 0 {
        return Ok((kept, true));
    }
    if drain {
        tokio::io::copy(&mut stream, &mut tokio::io::sink()).await?;
    }
    Ok((kept, false))
}
