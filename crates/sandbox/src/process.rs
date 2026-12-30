//! A command, and the process it is once started, wherever that is.

use std::path::PathBuf;
use std::time::Duration;

use futures::future::BoxFuture;
use tokio::io::{AsyncRead, AsyncWrite};

use crate::Result;

/// How long a process has to end by itself once its input is closed ([`Running::stop`]).
pub const GRACE: Duration = Duration::from_secs(2);

/// What to run in a sandbox. Its `Debug` names its variables, never their values: one may be a
/// secret.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Command {
    /// The program: a name looked up as its shell would, or a path in the sandbox, a relative one
    /// (`./tool`) from `dir`.
    pub program: String,
    /// Its arguments, given as they are: no shell reads them.
    pub args: Vec<String>,
    /// Environment variables, over the sandbox's own.
    pub env: Vec<(String, String)>,
    /// Its working directory; `None`: the workspace, which a relative one is in.
    pub dir: Option<PathBuf>,
}

impl Command {
    /// `program` with `args`, in the workspace.
    pub fn new<S: Into<String>>(program: impl Into<String>, args: impl IntoIterator<Item = S>) -> Self {
        Self {
            program: program.into(),
            args: args.into_iter().map(Into::into).collect(),
            ..Self::default()
        }
    }
}

impl std::fmt::Debug for Command {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Command")
            .field("program", &self.program)
            .field("args", &self.args)
            .field("env", &self.env.iter().map(|(name, _)| name).collect::<Vec<_>>())
            .field("dir", &self.dir)
            .finish()
    }
}

/// A process's standard input: dropped, it is closed.
pub type Input = Box<dyn AsyncWrite + Send + Unpin>;

/// A process's standard output or error.
pub type Output = Box<dyn AsyncRead + Send + Unpin>;

/// A command running in a sandbox: its streams, each taken on its own, and its end.
pub struct Process {
    /// What it reads.
    pub stdin: Input,
    /// What it writes.
    pub stdout: Output,
    /// What it says besides.
    pub stderr: Output,
    /// Its end, awaited or brought about.
    pub running: Box<dyn Running>,
}

impl std::fmt::Debug for Process {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Process").finish_non_exhaustive()
    }
}

/// A process that was started. Dropped, it is killed at once, its streams held or not.
///
/// **Nothing it starts outlives its sandbox.** That is the promise, whatever the provider:
///
/// - A sandbox that can be stopped ([`Capabilities::stops`](crate::Capabilities::stops)) keeps it by
///   being stopped. Until then, what a process left running may stay: who wants a clean start stops
///   the sandbox. A provider may end it earlier, and nobody is to count on it.
/// - One that can't be stopped has no other way to keep it than the process itself: all it started
///   ends once it is stopped or dropped.
pub trait Running: Send {
    /// How it ended, once it did. Given up and asked again, it answers all the same.
    ///
    /// # Errors
    ///
    /// When how it ended can't be known (the provider is out of reach, say).
    fn ended(&mut self) -> BoxFuture<'_, Result<Exit>>;

    /// Ends it, its input closed by the caller: it has [`GRACE`] to end by itself, and is
    /// killed otherwise, asked first where the provider can. Resolves once it ended, or once the
    /// provider was told to kill it.
    ///
    /// # Errors
    ///
    /// When it can't be ended.
    fn stop(self: Box<Self>) -> BoxFuture<'static, Result<()>>;
}

/// How a process ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Exit {
    /// Its exit code; `None` when a signal ended it.
    pub code: Option<i32>,
    /// As the user is told: `exit status: 3`, `signal: 9 (SIGKILL)`.
    pub said: String,
}

impl Exit {
    /// Ended by itself with `code`.
    #[must_use]
    pub fn code(code: i32) -> Self {
        Self {
            code: Some(code),
            said: format!("exit status: {code}"),
        }
    }
}

impl std::fmt::Display for Exit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.said)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_never_prints_what_its_variables_hold() {
        let command = Command {
            env: vec![("API_KEY".to_owned(), "hidden".to_owned())],
            ..Command::new("agent", ["--acp"])
        };
        let printed = format!("{command:?}");
        assert!(printed.contains("API_KEY") && printed.contains("--acp"));
        assert!(!printed.contains("hidden"), "a variable's value is printed");
    }
}
