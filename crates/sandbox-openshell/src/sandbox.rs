//! What is done inside a sandbox, all of it by commands run there: OpenShell has no call for files.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use futures::future::BoxFuture;
use gargouille_sandbox::{Command, Error, Process, Result, Sandbox, SandboxId};
use tokio::io::{AsyncBufReadExt as _, AsyncRead, AsyncReadExt as _, BufReader};
use tonic::Code;

use crate::process::{self, PIPE, Received, Remote};
use crate::protocol::openshell::v1::{ExecSandboxRequest, SandboxPhase};
use crate::provider::{Workspace, why};

/// Where a sandbox works: OpenShell's own place for it, whose content it keeps when the sandbox is
/// stopped. An image must have it, its user's.
pub(crate) const WORKDIR: &str = "/sandbox";

/// Runs the program after `$1`, its directory, once it said the group it runs in: the fifth field of
/// what Linux says of a process. A program not there is told apart from one that ends with 127.
const LAUNCH: &str = r#"cd -- "$1" || exit 126
shift
command -v -- "$1" >/dev/null || exit 127
read -r _ _ _ _ group _ < /proc/$$/stat
echo "$group"
exec "$@""#;
const NO_PROGRAM: i32 = 127;

/// Gives the content of file `$1`.
const READ: &str = r#"[ -e "$1" ] || exit 100
[ -f "$1" ] || exit 101
exec cat -- "$1""#;
const NOT_THERE: i32 = 100;
const NOT_A_FILE: i32 = 101;

/// Writes what it is given as file `$1`.
const WRITE: &str = r#"mkdir -p -- "${1%/*}" && exec cat > "$1""#;

/// A sandbox of a gateway.
#[derive(Debug, Clone)]
pub(crate) struct OpenShellSandbox {
    pub(crate) workspace: Arc<Workspace>,
    pub(crate) id: SandboxId,
}

impl OpenShellSandbox {
    /// Runs `script` with `args`, given `stdin`.
    pub(crate) async fn run(
        &self,
        script: &str,
        args: &[&str],
        stdin: impl AsyncRead + Send + 'static,
    ) -> Result<Received> {
        self.start(script, args, Vec::new(), stdin).await
    }

    async fn start(
        &self,
        script: &str,
        args: &[&str],
        env: Vec<(String, String)>,
        stdin: impl AsyncRead + Send + 'static,
    ) -> Result<Received> {
        // Whole: a command's own `PATH` may not have it.
        let shell = ["/bin/sh", "-c", script, "sh"];
        let request = ExecSandboxRequest {
            workspace_scope: Some(self.workspace.scope()),
            sandbox: self.id.as_str().to_owned(),
            command: shell.iter().chain(args).map(|&arg| arg.to_owned()).collect(),
            environment: env.into_iter().collect(),
            // What the image's profile says would come among what the command does.
            no_login_shell: true,
            ..ExecSandboxRequest::default()
        };
        let calls = self.workspace.gateway.calls().await?;
        match process::call(calls, request, stdin).await {
            Ok(received) => Ok(received),
            // It runs nothing in this state: which one?
            Err(status) if status.code() == Code::FailedPrecondition => {
                let sandbox = self.workspace.find(&self.id).await?;
                Err(match sandbox.phase() {
                    SandboxPhase::Stopped | SandboxPhase::Stopping => Error::Stopped(self.id.clone()),
                    // It says why better than the refusal does.
                    SandboxPhase::Error | SandboxPhase::Completed => Error::Failed(why(&sandbox)),
                    _ => self.workspace.failed(&self.id, &status),
                })
            }
            Err(status) => Err(self.workspace.failed(&self.id, &status)),
        }
    }

    /// `path` as it is there: a Unix path, whatever this machine calls one.
    fn inside(path: &Path) -> Result<String> {
        let whole = Path::new(WORKDIR).join(path);
        match whole.to_str() {
            Some(text) if cfg!(windows) => Ok(text.replace('\\', "/")),
            Some(text) => Ok(text.to_owned()),
            None => Err(Error::File {
                error: io::Error::new(io::ErrorKind::InvalidFilename, "its path is not Unicode text"),
                path: whole,
            }),
        }
    }
}

impl Sandbox for OpenShellSandbox {
    fn id(&self) -> &SandboxId {
        &self.id
    }

    fn workdir(&self) -> &Path {
        Path::new(WORKDIR)
    }

    fn exec(&self, command: Command) -> BoxFuture<'_, Result<Process>> {
        Box::pin(async move {
            let dir = Self::inside(command.dir.as_deref().unwrap_or(Path::new("")))?;
            let mut args = vec![dir.as_str(), &command.program];
            args.extend(command.args.iter().map(String::as_str));
            let (stdin, given) = tokio::io::duplex(PIPE);
            let Received {
                stdout,
                stderr,
                mut end,
            } = self.start(LAUNCH, &args, command.env, given).await?;

            let mut stdout = BufReader::new(stdout);
            let mut group = String::new();
            let _ = stdout.read_line(&mut group).await;
            let Some(group) = group.strip_suffix('\n') else {
                return Err(match end.wait().await?.code {
                    Some(NO_PROGRAM) => Error::NoProgram(command.program),
                    _ => Error::Failed(format!("cannot start {}: {}", command.program, said(stderr).await)),
                });
            };
            Ok(Process {
                stdin: Box::new(stdin),
                stdout: Box::new(stdout),
                stderr: Box::new(stderr),
                running: Box::new(Remote::new(self.clone(), group.to_owned(), end)),
            })
        })
    }

    fn read<'a>(&'a self, path: &'a Path, limit: u64) -> BoxFuture<'a, Result<Vec<u8>>> {
        Box::pin(async move {
            let path = Self::inside(path)?;
            let mut reading = self.run(READ, &[&path], tokio::io::empty()).await?;
            let mut content = Vec::new();
            // One more than the limit tells; the rest is not waited for.
            let mut some = reading.stdout.take(limit.saturating_add(1));
            some.read_to_end(&mut content)
                .await
                .map_err(|error| failed(&path, error))?;
            if content.len() as u64 > limit {
                return Err(Error::TooLarge {
                    path: path.into(),
                    limit,
                });
            }
            match reading.end.wait().await?.code {
                Some(0) => Ok(content),
                Some(NOT_THERE) => Err(failed(&path, io::ErrorKind::NotFound.into())),
                Some(NOT_A_FILE) => Err(failed(&path, io::Error::new(io::ErrorKind::InvalidInput, "not a file"))),
                _ => Err(failed(&path, io::Error::other(said(reading.stderr).await))),
            }
        })
    }

    fn write<'a>(&'a self, path: &'a Path, content: &'a [u8]) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let path = Self::inside(path)?;
            let content = io::Cursor::new(content.to_vec());
            let mut writing = self.run(WRITE, &[&path], content).await?;
            match writing.end.wait().await?.code {
                Some(0) => Ok(()),
                _ => Err(failed(&path, io::Error::other(said(writing.stderr).await))),
            }
        })
    }
}

fn failed(path: &str, error: io::Error) -> Error {
    Error::File {
        path: PathBuf::from(path),
        error,
    }
}

/// What a command that ended said went wrong.
async fn said(stderr: impl AsyncRead + Unpin) -> String {
    let mut said = Vec::new();
    // Its pipe holds all there is.
    let _ = BufReader::new(stderr).read_to_end(&mut said).await;
    String::from_utf8_lossy(&said).trim().to_owned()
}

#[cfg(test)]
mod tests {
    use gargouille_sandbox::{Exit, SandboxProvider as _, SandboxSpec};
    use tonic::Status;

    use super::*;
    use crate::fake::FakeGateway;
    use crate::protocol::openshell::v1::exec_sandbox_event::Payload;
    use crate::protocol::openshell::v1::{ExecSandboxExit, ExecSandboxStderr, ExecSandboxStdout};
    use crate::{OpenShellOptions, OpenShellProvider, Template};

    async fn made(gateway: &FakeGateway) -> Arc<dyn Sandbox> {
        let provider = OpenShellProvider::new(OpenShellOptions {
            gateway: gateway.options(),
            workspace: "default".to_owned(),
            template: Template::new("an/image:1"),
            names: Vec::new(),
        });
        provider.create(&SandboxSpec::default()).await.expect("it is made")
    }

    /// What starting a program comes to, in a sandbox where every command says `events`.
    async fn started(events: Vec<std::result::Result<Payload, Status>>) -> Result<Process> {
        let gateway = FakeGateway::start().await;
        let sandbox = made(&gateway).await;
        gateway.says(events);
        sandbox.exec(Command::new("agent", ["--acp"])).await
    }

    #[expect(clippy::unnecessary_wraps, reason = "as the gateway sends it")]
    fn out(data: &str) -> std::result::Result<Payload, Status> {
        Ok(Payload::Stdout(ExecSandboxStdout {
            data: data.as_bytes().to_vec().into(),
        }))
    }

    #[expect(clippy::unnecessary_wraps, reason = "as the gateway sends it")]
    fn exit(exit_code: i32) -> std::result::Result<Payload, Status> {
        Ok(Payload::Exit(ExecSandboxExit {
            exit_code,
            timed_out: false,
        }))
    }

    #[tokio::test]
    async fn what_a_program_writes_begins_after_its_group_however_it_is_cut() {
        for cut in [vec!["12\nhello"], vec!["1", "2", "\nhel", "lo"], vec!["12\n", "hello"]] {
            let events = cut.iter().map(|data| out(data)).chain([exit(0)]).collect();
            let mut process = started(events).await.expect("it starts");
            let mut said = String::new();
            process.stdout.read_to_string(&mut said).await.expect("it is read");
            assert_eq!(said, "hello", "{cut:?}");
        }
    }

    #[tokio::test]
    async fn a_program_not_there_is_not_one_that_ends_with_127() {
        let missing = started(vec![exit(127)]).await;
        assert!(
            matches!(&missing, Err(Error::NoProgram(name)) if name == "agent"),
            "{missing:?}"
        );
        let mut there = started(vec![out("12\n"), exit(127)]).await.expect("it starts");
        assert_eq!(there.running.ended().await.expect("its end is known"), Exit::code(127));
    }

    #[tokio::test]
    async fn a_program_that_can_t_start_says_why() {
        let why = Payload::Stderr(ExecSandboxStderr {
            data: b"cd: no such folder\n".to_vec().into(),
        });
        let refused = started(vec![Ok(why), exit(126)]).await.map(drop);
        let said = refused.expect_err("it does not start").to_string();
        assert_eq!(said, "cannot start agent: cd: no such folder");
    }

    #[tokio::test]
    async fn a_command_whose_call_is_lost_has_no_known_end() {
        let mut process = started(vec![out("12\n"), Err(Status::unavailable("gone away"))])
            .await
            .expect("it starts");
        for _ in 0..2 {
            let end = process.running.ended().await;
            let said = end.expect_err("nobody knows").to_string();
            assert_eq!(said, "the gateway lost the command: gone away");
        }
    }

    #[tokio::test]
    async fn a_sandbox_that_runs_nothing_says_which_way() {
        let gateway = FakeGateway::start().await;
        let sandbox = made(&gateway).await;
        for (phase, stopped) in [
            (SandboxPhase::Stopped, true),
            (SandboxPhase::Stopping, true),
            (SandboxPhase::Deleting, false),
        ] {
            gateway.set_phase(sandbox.id().as_str(), phase);
            match sandbox.read(Path::new("file"), 1).await {
                Err(Error::Stopped(_)) if stopped => {}
                Err(Error::Gone(_)) if !stopped => {}
                other => panic!("{phase:?}: {other:?}"),
            }
        }
    }

    #[test]
    fn a_path_is_a_unix_one_on_every_system() {
        let inside = |path: PathBuf| OpenShellSandbox::inside(&path).expect("it is text");
        assert_eq!(inside(PathBuf::new()), "/sandbox/");
        assert_eq!(inside(["some", "file"].iter().collect()), "/sandbox/some/file");
        assert_eq!(inside(Path::new("/tmp").join("file")), "/tmp/file");
    }
}
