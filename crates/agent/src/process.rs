//! An agent's process and every process it starts (claude-agent-acp runs Node, which runs
//! shells): stopping the agent ends them all.
//!
//! Unix: the agent leads a process group of its own, which is signalled whole. Windows: the agent
//! is in a job object that kills its processes when it is closed.

use std::io;
use std::process::Stdio;

use futures::future::BoxFuture;
use gargouille_sandbox::{Error, Exit, GRACE, Process, Running};
use tokio::process::{Child, Command};

/// Windows' process creation flag: a console program is started without a console window.
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Starts `command`, its standard streams piped.
pub(crate) fn spawn(mut command: Command) -> io::Result<Process> {
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    command.process_group(0);
    // The app has no console in a release build: without this, Windows opens a console window
    // for the agent, and closing it ends the agent. The agent's own processes share its
    // (windowless) console.
    #[cfg(windows)]
    command.creation_flags(CREATE_NO_WINDOW);
    let mut child = command.spawn()?;
    let tree = Tree::new(&child);
    let (Some(stdin), Some(stdout), Some(stderr)) = (child.stdin.take(), child.stdout.take(), child.stderr.take())
    else {
        unreachable!("the three streams are piped");
    };
    Ok(Process {
        stdin: Box::new(stdin),
        stdout: Box::new(stdout),
        stderr: Box::new(stderr),
        running: Box::new(Started { child, tree }),
    })
}

/// A running agent and its process tree.
struct Started {
    child: Child,
    tree: Tree,
}

impl Running for Started {
    fn ended(&mut self) -> BoxFuture<'_, gargouille_sandbox::Result<Exit>> {
        Box::pin(async move {
            let status = self
                .child
                .wait()
                .await
                .map_err(|error| Error::Failed(error.to_string()))?;
            Ok(Exit {
                code: status.code(),
                said: status.to_string(),
            })
        })
    }

    fn stop(mut self: Box<Self>) -> BoxFuture<'static, gargouille_sandbox::Result<()>> {
        Box::pin(async move { self.end().await.map_err(|error| Error::Failed(error.to_string())) })
    }
}

impl Started {
    /// Its input closed: lets the agent exit for [`GRACE`], then ends the whole tree.
    async fn end(&mut self) -> io::Result<()> {
        let exited = tokio::time::timeout(GRACE, self.child.wait()).await.is_ok();
        #[cfg(unix)]
        self.tree.terminate().await?;
        #[cfg(not(unix))]
        self.tree.kill();
        if !exited {
            // Already ended with its tree, unless the tree could not be followed.
            let _ = self.child.start_kill();
            self.child.wait().await?;
        }
        Ok(())
    }
}

impl Drop for Started {
    /// Not stopped: kills the tree now. Best effort, nothing to report it to.
    fn drop(&mut self) {
        self.tree.kill();
    }
}

#[cfg(unix)]
#[derive(Debug)]
struct Tree {
    /// The agent's process group; `None` once it was ended.
    group: Option<rustix::process::Pid>,
}

#[cfg(unix)]
impl Tree {
    fn new(child: &Child) -> Self {
        let group = child
            .id()
            .and_then(|id| i32::try_from(id).ok())
            .and_then(rustix::process::Pid::from_raw);
        Self { group }
    }

    /// `SIGTERM` to the group, then `SIGKILL` to what is left after [`GRACE`].
    async fn terminate(&mut self) -> io::Result<()> {
        use rustix::process::{Signal, kill_process_group, test_kill_process_group};

        let Some(group) = self.group else { return Ok(()) };
        if signal(kill_process_group(group, Signal::TERM))? {
            let deadline = tokio::time::Instant::now() + GRACE;
            while test_kill_process_group(group).is_ok() && tokio::time::Instant::now() < deadline {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
            signal(kill_process_group(group, Signal::KILL))?;
        }
        self.group = None;
        Ok(())
    }

    fn kill(&mut self) {
        if let Some(group) = self.group.take() {
            let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
        }
    }
}

/// Whether a signal reached the group: `false` when nothing is left in it. macOS answers `EPERM`
/// for a group of zombies only; the group is our own child's, so that means nothing to stop.
#[cfg(unix)]
fn signal(result: rustix::io::Result<()>) -> io::Result<bool> {
    match result {
        Ok(()) => Ok(true),
        Err(rustix::io::Errno::SRCH | rustix::io::Errno::PERM) => Ok(false),
        Err(error) => Err(error.into()),
    }
}

#[cfg(windows)]
#[derive(Debug)]
struct Tree {
    /// The agent's job: closing it kills every process in it. `None` once closed.
    job: Option<win32job::Job>,
}

#[cfg(windows)]
impl Tree {
    /// The processes the agent starts join its job. One it starts before it joins escapes it.
    fn new(child: &Child) -> Self {
        let job = || -> Result<win32job::Job, win32job::JobError> {
            let mut limits = win32job::ExtendedLimitInfo::new();
            limits.limit_kill_on_job_close();
            let job = win32job::Job::create_with_limit_info(&limits)?;
            if let Some(handle) = child.raw_handle() {
                job.assign_process(handle as isize)?;
            }
            Ok(job)
        };
        let job = job()
            .inspect_err(|error| tracing::warn!("the agent's processes will outlive it: {error}"))
            .ok();
        Self { job }
    }

    fn kill(&mut self) {
        self.job = None;
    }
}

#[cfg(not(any(unix, windows)))]
#[derive(Debug)]
struct Tree;

#[cfg(not(any(unix, windows)))]
impl Tree {
    fn new(_child: &Child) -> Self {
        Self
    }

    fn kill(&mut self) {}
}
