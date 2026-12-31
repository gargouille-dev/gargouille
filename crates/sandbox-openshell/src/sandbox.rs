//! What is done inside a sandbox, all of it by commands run there: OpenShell has no call for files.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use futures::future::BoxFuture;
use gargouille_sandbox::{Command, Error, Process, Result, Sandbox, SandboxId};
use tokio::io::{AsyncBufReadExt as _, AsyncRead, BufReader};
use tonic::Code;

use crate::process::{self, Finished, PIPE, Received};
use crate::protocol::openshell::v1::{ExecSandboxRequest, SandboxPhase};
use crate::provider::{Workspace, why};

/// Where a sandbox works: OpenShell's own place for it, whose content it keeps when the sandbox is
/// stopped. An image must have it, its user's.
pub(crate) const WORKDIR: &str = "/sandbox";

/// Runs the program after `$1`, its directory, once it said with an empty line that it is there: the
/// gateway tells one that is not only by 127, which a program may end with too. It is looked for as
/// `exec` does, which knows no word of the shell's own (`export`), as `command -v` would: in `PATH`'s
/// folders as they are written, an empty one being the current one.
const LAUNCH: &str = r#"cd -- "$1" || exit 126
shift
program() { [ -f "$1" ] && [ -x "$1" ]; }
found() {
    case $1 in */*) program "$1"; return ;; esac
    IFS=: && set -f && folders=$PATH:
    for folder in $folders; do program "${folder:-.}/$1" && return; done
    return 1
}
(found "$1") || exit 127
echo
exec "$@""#;
const NO_PROGRAM: i32 = 127;

/// Gives the content of file `$1`, if it holds `$2` bytes at most, as far as its size tells.
const READ: &str = r#"[ -e "$1" ] || exit 100
[ -f "$1" ] || exit 101
{ [ "$(wc -c < "$1")" -gt "$2" ]; } 2>/dev/null && exit 102
exec cat -- "$1""#;
const NOT_THERE: i32 = 100;
const NOT_A_FILE: i32 = 101;
const TOO_LARGE: i32 = 102;

/// Writes what it is given as file `$1`.
const WRITE: &str = r#"mkdir -p -- "${1%/*}/" && exec cat > "$1""#;
/// Adds what it is given to file `$1`.
const APPEND: &str = r#"exec cat >> "$1""#;

/// The most a command of ours is given. The gateway holds nobody back: a command that has not read
/// some 4 MiB (0.1.15) of what it was sent is ended, with 74 and no word.
const PART: usize = 2 * 1024 * 1024;

/// A sandbox of a gateway.
#[derive(Debug)]
pub(crate) struct OpenShellSandbox {
    pub(crate) workspace: Arc<Workspace>,
    pub(crate) id: SandboxId,
}

impl OpenShellSandbox {
    /// Runs `script` with `args`, given `stdin`.
    async fn run(&self, script: &str, args: &[&str], stdin: impl AsyncRead + Send + 'static) -> Result<Received> {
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
            // An image's own home is not writable, nor kept when the sandbox is stopped.
            let mut env = vec![("HOME".to_owned(), WORKDIR.to_owned())];
            env.extend(command.env);
            let (stdin, given) = tokio::io::duplex(PIPE);
            let Received {
                stdout,
                stderr,
                mut end,
            } = self.start(LAUNCH, &args, env, given).await?;

            let mut stdout = BufReader::new(stdout);
            let mut there = String::new();
            let _ = stdout.read_line(&mut there).await;
            if there.is_empty() {
                return Err(match end.wait().await?.code {
                    Some(NO_PROGRAM) => Error::NoProgram(command.program),
                    _ => Error::Failed(format!(
                        "cannot start {}: {}",
                        command.program,
                        said(&process::kept(stderr, PIPE as u64).await)
                    )),
                });
            }
            Ok(Process {
                stdin: Box::new(stdin),
                stdout: Box::new(stdout),
                stderr: Box::new(stderr),
                running: Box::new(end),
            })
        })
    }

    fn read<'a>(&'a self, path: &'a Path, limit: u64) -> BoxFuture<'a, Result<Vec<u8>>> {
        Box::pin(async move {
            let path = Self::inside(path)?;
            let reading = self.run(READ, &[&path, &limit.to_string()], tokio::io::empty()).await?;
            // It may have grown, or not say its size: one more than the limit tells.
            let read = reading.finished(limit.saturating_add(1)).await?;
            if read.code == Some(TOO_LARGE) || read.stdout.len() as u64 > limit {
                return Err(Error::TooLarge {
                    path: path.into(),
                    limit,
                });
            }
            match read.code {
                Some(0) => Ok(read.stdout),
                Some(NOT_THERE) => Err(failed(&path, io::ErrorKind::NotFound.into())),
                Some(NOT_A_FILE) => Err(failed(&path, io::Error::new(io::ErrorKind::InvalidInput, "not a file"))),
                _ => Err(failed(&path, io::Error::other(said(&read.stderr)))),
            }
        })
    }

    /// Part after part, each once the one before is there.
    fn write<'a>(&'a self, path: &'a Path, content: &'a [u8]) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let path = Self::inside(path)?;
            let (first, rest) = content.split_at(content.len().min(PART));
            let parts = std::iter::once((WRITE, first)).chain(rest.chunks(PART).map(|part| (APPEND, part)));
            for (script, part) in parts {
                let part = io::Cursor::new(part.to_vec());
                match self.run(script, &[&path], part).await?.finished(1).await? {
                    Finished { code: Some(0), .. } => {}
                    Finished { stderr, .. } => return Err(failed(&path, io::Error::other(said(&stderr)))),
                }
            }
            Ok(())
        })
    }
}

fn failed(path: &str, error: io::Error) -> Error {
    Error::File {
        path: PathBuf::from(path),
        error,
    }
}

/// What a command said went wrong.
fn said(stderr: &[u8]) -> String {
    String::from_utf8_lossy(stderr).trim().to_owned()
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::time::Duration;

    use gargouille_sandbox::{Exit, SandboxProvider as _, SandboxSpec};
    use tokio::io::AsyncReadExt as _;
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
            templates: BTreeMap::from([("small".to_owned(), Template::new("an/image:1"))]),
            names: Vec::new(),
        });
        let spec = SandboxSpec {
            template: Some("small".to_owned()),
            ..SandboxSpec::default()
        };
        provider.create(&spec).await.expect("it is made")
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
    async fn what_a_program_writes_begins_after_the_empty_line_however_it_is_cut() {
        for cut in [vec!["\nhello"], vec!["\nhel", "lo"], vec!["\n", "hello"]] {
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
        let mut there = started(vec![out("\n"), exit(127)]).await.expect("it starts");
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
    async fn a_program_is_at_home_in_the_workspace_unless_told_otherwise() {
        let gateway = FakeGateway::start().await;
        let sandbox = made(&gateway).await;
        gateway.says(vec![out("\n"), exit(0)]);
        let agent = Command::new("agent", ["--acp"]);
        let elsewhere = Command {
            env: vec![("HOME".to_owned(), "/tmp".to_owned())],
            ..agent.clone()
        };
        for (command, home) in [(agent, "/sandbox"), (elsewhere, "/tmp")] {
            sandbox.exec(command).await.expect("it starts");
            let ran = gateway.ran().expect("a command");
            assert_eq!(ran.environment.get("HOME").map(String::as_str), Some(home));
        }
    }

    #[tokio::test]
    async fn a_command_of_ours_that_says_too_much_ends_all_the_same() {
        let gateway = FakeGateway::start().await;
        let sandbox = made(&gateway).await;
        let much = vec![b'!'; PIPE * 3];
        let error = Payload::Stderr(ExecSandboxStderr {
            data: much.clone().into(),
        });
        let output = Payload::Stdout(ExecSandboxStdout { data: much.into() });
        gateway.says(vec![Ok(error), Ok(output), exit(1)]);
        let path = Path::new("file");
        let patience = Duration::from_secs(5);
        let read = tokio::time::timeout(patience, sandbox.read(path, 1 << 20)).await;
        assert!(matches!(read, Ok(Err(Error::File { .. }))), "it waits forever");
        let written = tokio::time::timeout(patience, sandbox.write(path, b"")).await;
        assert!(matches!(written, Ok(Err(Error::File { .. }))), "it waits forever");
    }

    #[tokio::test]
    async fn a_file_goes_by_parts_the_gateway_can_hold() {
        let gateway = FakeGateway::start().await;
        let sandbox = made(&gateway).await;
        gateway.says(vec![exit(0)]);
        gateway.reads_first();
        for size in [0, 5, PART, 2 * PART + 5] {
            let content: Vec<u8> = (0..=250).cycle().take(size).collect();
            let written = sandbox.write(Path::new("file"), &content).await;
            written.expect("it is written");
            let given = gateway.given();
            assert!(given.iter().all(|(_, part)| part.len() <= PART));
            let scripts: Vec<&str> = given.iter().map(|(ran, _)| ran.command[2].as_str()).collect();
            assert_eq!(scripts[0], WRITE);
            assert!(scripts[1..].iter().all(|&script| script == APPEND), "{scripts:?}");
            let parts: Vec<u8> = given.into_iter().flat_map(|(_, part)| part).collect();
            assert!(parts == content, "{} bytes of {size}", parts.len());
        }
    }

    /// Runs `script` on this machine, as a sandbox would: its exit code, and what it says.
    #[cfg(unix)]
    fn run_here(script: &str, args: &[&str]) -> (Option<i32>, String) {
        let ran = std::process::Command::new("/bin/sh")
            .args(["-c", script, "sh"])
            .args(args)
            .stdin(std::process::Stdio::null())
            .output()
            .expect("it runs");
        (ran.status.code(), String::from_utf8_lossy(&ran.stdout).into_owned())
    }

    #[cfg(unix)]
    #[test]
    fn a_program_is_a_file_and_no_word_of_the_shell() {
        for (program, code) in [
            ("true", 0),
            ("/bin/sh", 0),
            ("export", 127),
            ("/bin", 127),
            ("/etc/passwd", 127),
        ] {
            let (ended, said) = run_here(LAUNCH, &["/", program]);
            assert_eq!(ended, Some(code), "{program}");
            assert_eq!(said == "\n", code == 0, "{program}: {said:?}");
        }
    }

    /// A folder named as a pattern is no other folder, and an empty one is the current one.
    #[cfg(unix)]
    #[test]
    fn a_program_is_looked_for_as_it_is_run() {
        let folder = tempfile::tempdir().expect("a folder");
        std::fs::create_dir(folder.path().join("tools")).expect("it is made");
        let tool = folder.path().join("tools/tool");
        std::fs::write(&tool, "#!/bin/sh\n").expect("it is made");
        let executable = std::os::unix::fs::PermissionsExt::from_mode(0o755);
        std::fs::set_permissions(&tool, executable).expect("it may run");
        let root = folder.path().to_str().expect("it is text");
        let tools = format!("{root}/tools");
        for (path, dir, code) in [
            (format!("{root}/t*"), "/", 127),
            (format!("/none:{tools}"), "/", 0),
            (":/none".to_owned(), tools.as_str(), 0),
            ("/none::/none".to_owned(), &tools, 0),
            ("/none:".to_owned(), &tools, 0),
            ("/none".to_owned(), &tools, 127),
        ] {
            let script = format!("PATH='{path}'\n{LAUNCH}");
            let (ended, said) = run_here(&script, &[dir, "tool"]);
            assert_eq!((ended, said == "\n"), (Some(code), code == 0), "{path} in {dir}");
        }
    }

    /// As a device, or a file that grows, whose size tells nothing.
    #[tokio::test]
    async fn a_file_that_never_ends_is_not_read_to_its_end() {
        let gateway = FakeGateway::start().await;
        let sandbox = made(&gateway).await;
        gateway.says(vec![out("12345")]);
        gateway.never_ends();
        let read = sandbox.read(Path::new("file"), 4);
        let read = tokio::time::timeout(Duration::from_secs(5), read).await;
        let read = read.expect("it is not waited for");
        assert!(matches!(read, Err(Error::TooLarge { limit: 4, .. })), "{read:?}");
    }

    #[cfg(unix)]
    #[test]
    fn the_folder_above_a_file_is_the_root_s_own_too() {
        let script = format!("mkdir() {{ echo \"$3\"; return 1; }}\n{WRITE}");
        for (file, folder) in [("/file", "/"), ("/sandbox/some/file", "/sandbox/some/")] {
            assert_eq!(run_here(&script, &[file]).1.trim(), folder);
        }
    }

    #[tokio::test]
    async fn a_command_whose_call_is_lost_has_no_known_end() {
        let mut process = started(vec![out("\n"), Err(Status::unavailable("gone away"))])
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
            gateway.goes_through(sandbox.id().as_str(), &[phase]);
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
