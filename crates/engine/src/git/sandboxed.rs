//! A session's repository in a sandbox with a disk of its own, and the engine's copy of it: commits
//! go in when the session starts and come out as it works, and no token ever enters.
//!
//! - **The copy** (`copies/<connection>/<repository>`, bare) is fetched from the forge here, with
//!   the connection's token. The session's snapshots are recorded there and its branch is pushed
//!   from there, so both work whatever became of the sandbox.
//! - **In** ([`prepare`]): the commits the session starts from, given to a new repository of the
//!   sandbox.
//! - **Out** ([`Sandboxed::copy_out`]): one commit holding the working tree, `HEAD` its parent.
//!
//! Each way is one `git pack-objects` whose answer an `index-pack` reads ([`pour`]), one of the two
//! run in the sandbox: objects alone cross, never a ref, a configuration, a hook or a URL.
//!
//! **Nothing said in the sandbox is trusted**, its git no more than the rest: the agent may have
//! replaced it.
//!
//! - Its commands only run there. Here, git runs in the copy alone, which is configured and named
//!   by Gargouille, has no working tree, and is never checked out nor merged.
//! - Objects are checked as they come in: each well formed, none missing, no path that leaves a
//!   working tree or enters `.git` (`index-pack --strict`), so many bytes at most ([`Limits`]).
//! - One thing it says is used here: the commit's id, once it reads as one. It goes under the
//!   session's own refs, whose names are made here.
//! - The numbers of the snapshots, their parents and where the session started are the engine's.
//!   An agent that moves its branch, or makes its repository anew, changes none of them.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use futures::future::BoxFuture;
use gargouille_model::Timestamp;
use gargouille_model::agent::{SessionKey, UnsavedWork, Worktree, WorktreeAt, WorktreeRequest};
use gargouille_sandbox::{Command, Process, Sandbox};
use gargouille_source::TokenUse;
use tokio::io::AsyncReadExt as _;

use super::process::{Git, Run, Runs, STDERR_BYTES, pour};
use super::{Worktrees, forge, repo, repository_path, snapshot};
use crate::{Error, Result, Shared};

/// How long giving a sandbox its repository may take.
const SEEDING: Duration = Duration::from_mins(15);

/// What a sandbox may cost each time it is read.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Limits {
    /// How long.
    pub time: Duration,
    /// How much may come out, compressed.
    pub bytes: u64,
}

pub(crate) const LIMITS: Limits = Limits {
    time: Duration::from_mins(5),
    bytes: 1024 * 1024 * 1024,
};

/// Makes `$2` a copy of the index `$1`, or nothing when there is none yet, whatever a copy cut
/// short left.
const COPY_INDEX: &str = r#"rm -f -- "$2" "$2.lock" && { [ ! -e "$1" ] || cp -- "$1" "$2"; }"#;

/// A session's repository, in its sandbox. As [`Runs`], the sandbox's own git.
#[derive(Debug, Clone)]
pub(crate) struct Sandboxed {
    sandbox: Arc<dyn Sandbox>,
    /// The repository, as seen from inside.
    dir: PathBuf,
    /// The commit the session started from.
    start: String,
}

impl Runs for Sandboxed {
    fn start<'a>(&'a self, run: &'a Run<'_>) -> BoxFuture<'a, Result<Process>> {
        Box::pin(async move {
            if run.credentials.is_some() {
                return Err(Error::Git("a token is never given to a sandbox".into()));
            }
            let text = |arg: &std::ffi::OsStr| {
                arg.to_str()
                    .map(str::to_owned)
                    .ok_or_else(|| Error::Git(format!("{} is not Unicode text", arg.display())))
            };
            let mut command = Command {
                dir: Some(run.dir.to_owned()),
                env: vec![("GIT_TERMINAL_PROMPT".into(), "0".into())],
                ..Command::new("git", ["-c", "core.hooksPath=/dev/null"])
            };
            for arg in &run.args {
                command.args.push(text(arg)?);
            }
            for (name, value) in &run.env {
                command.env.push(((*name).to_owned(), text(value)?));
            }
            self.exec(command).await
        })
    }
}

impl Sandboxed {
    /// The sandbox it is in.
    pub(crate) fn sandbox(&self) -> &Arc<dyn Sandbox> {
        &self.sandbox
    }

    /// The commit the session started from.
    pub(crate) fn start(&self) -> &str {
        &self.start
    }

    async fn exec(&self, command: Command) -> Result<Process> {
        use gargouille_sandbox::Error as Refused;
        self.sandbox.exec(command).await.map_err(|error| match error {
            Refused::Stopped(_) | Refused::Gone(_) => Error::SandboxAway(error.to_string()),
            error => Error::Git(format!("in the sandbox: {error}")),
        })
    }

    /// Copies what the session has done, committed or not, into the repository at `copy`
    /// ([`copied_ref`]): the tree of its files. Nothing goes through when nothing is new.
    pub(crate) async fn copy_out(&self, git: &Git, copy: &Path, session: SessionKey, limits: Limits) -> Result<String> {
        within(limits.time, "copying out of the sandbox", async {
            let copied = copied_ref(session);
            let resolved = async |name: String| snapshot::verified(git, copy, &name).await;
            let head = snapshot::verified(self, &self.dir, "HEAD^{commit}").await;
            let tree = self.tree_now().await?;
            if resolved(format!("{copied}^{{tree}}")).await.as_deref() == Some(tree.as_str())
                && resolved(format!("{copied}^")).await == head
            {
                return Ok(tree);
            }
            let commit = snapshot::commit_tree(
                self,
                &self.dir,
                &tree,
                head.as_deref(),
                &format!("Gargouille: session {}", session.0),
                Timestamp::now(),
            )
            .await?;
            let commit = object_id(commit)?;
            // What the copy has and the sandbox still has: the agent may have thrown any of it away.
            let mut known = None;
            for candidate in [copied.clone(), snapshot::base_ref(session)] {
                if let Some(here) = resolved(format!("{candidate}^{{commit}}")).await
                    && let Some(there) = snapshot::verified(self, &self.dir, &format!("{here}^{{commit}}")).await
                {
                    known = Some(there);
                    break;
                }
            }
            let limit = format!("--max-input-size={}", limits.bytes);
            pour(
                (self, pack(&self.dir, [commit.as_str()], known.as_deref())),
                (git, unpack(copy, &["--strict", limit.as_str()])),
            )
            .await?;
            git.output(Run::new(
                copy,
                ["update-ref", "--", copied.as_str(), &format!("{commit}^{{commit}}")],
            ))
            .await?;
            repo::resolve(git, copy, &format!("{copied}^{{tree}}")).await
        })
        .await
    }

    /// What is not saved in it, `known` being the commits that are.
    pub(crate) async fn unsaved(&self, known: &[String], limits: Limits) -> Result<UnsavedWork> {
        within(limits.time, "looking for unsaved work in the sandbox", async {
            let work = repo::unsaved(self, &self.dir, known).await?;
            let branch = repo::current_branch(self, &self.dir).await?;
            Ok(UnsavedWork { branch, ..work })
        })
        .await
    }

    /// The tree of its files now, read there through a copy of its index.
    async fn tree_now(&self) -> Result<String> {
        let index = self
            .output(Run::new(
                &self.dir,
                ["rev-parse", "--path-format=absolute", "--git-path", "index"],
            ))
            .await?;
        let own = format!("{index}.gargouille");
        let mut copying = self
            .exec(Command {
                dir: Some(self.dir.clone()),
                ..Command::new("sh", ["-c", COPY_INDEX, "sh", index.as_str(), own.as_str()])
            })
            .await?;
        drop((copying.stdin, copying.stdout));
        let mut said = Vec::new();
        let _ = copying.stderr.take(STDERR_BYTES).read_to_end(&mut said).await;
        let failed = |why: &str| Error::Git(format!("cannot copy the sandbox's index: {why}"));
        let exit = copying
            .running
            .ended()
            .await
            .map_err(|error| failed(&error.to_string()))?;
        if exit.code != Some(0) {
            return Err(failed(String::from_utf8_lossy(&said).trim()));
        }
        snapshot::tree_through(self, &self.dir, own.as_ref()).await
    }

    /// Makes its repository: `branch` checked out at the start, and the forge's `default` branch as
    /// a clone of `url` would know it. All of it comes from the repository at `copy`.
    async fn seed(&self, git: &Git, copy: &Path, url: &str, branch: &str, default: &DefaultBranch) -> Result<()> {
        let init = ["init", "--quiet", "--"].map(std::ffi::OsStr::new);
        let init = init.into_iter().chain([self.dir.as_os_str()]);
        self.output(Run::new(self.sandbox.workdir(), init)).await?;
        pour(
            (git, pack(copy, [self.start.as_str(), default.commit.as_str()], None)),
            (self, unpack(&self.dir, &[])),
        )
        .await?;
        let inside = async |args: &[&str]| self.output(Run::new(&self.dir, args)).await;
        inside(&["update-ref", "--", &default.tracking, &default.commit]).await?;
        inside(&["remote", "add", "--", "origin", url]).await?;
        // The user's commits are by them, there as here.
        for name in ["user.name", "user.email"] {
            if let Ok(value) = git.output(Run::new(copy, ["config", "--get", name])).await {
                inside(&["config", name, &value]).await?;
            }
        }
        inside(&["checkout", "--quiet", "--no-track", "-b", branch, &self.start]).await?;
        Ok(())
    }
}

/// The forge's default branch, in the engine's copy.
struct DefaultBranch {
    /// Its remote-tracking ref (`refs/remotes/origin/main`).
    tracking: String,
    commit: String,
}

impl Worktrees {
    /// Whether `clone` is one of the engine's copies: a session's worktree of it is in a sandbox.
    pub(crate) fn is_copy(&self, clone: &Path) -> bool {
        clone.starts_with(self.copies())
    }

    fn copies(&self) -> PathBuf {
        self.root.join("copies")
    }
}

/// Where what was last copied out of `session`'s sandbox is: a commit holding its files, its
/// parent the sandbox's `HEAD` then.
fn copied_ref(session: SessionKey) -> String {
    format!("{}copied", snapshot::prefix(session))
}

/// The commit `session`'s sandbox was at when it was last copied to the repository at `copy`: where
/// it started, before the first time.
pub(crate) async fn copied_head(git: &Git, copy: &Path, session: SessionKey) -> Result<String> {
    match snapshot::verified(git, copy, &format!("{}^", copied_ref(session))).await {
        Some(head) => Ok(head),
        None => repo::resolve(git, copy, &format!("{}^{{commit}}", snapshot::base_ref(session))).await,
    }
}

/// The repository of a new session in `sandbox`, as `request` asks: the engine's copy brought up to
/// date with the connection's read token, then given to the sandbox. When it fails, the sandbox is
/// left as it is.
pub(crate) async fn prepare(
    shared: &Shared,
    sandbox: Arc<dyn Sandbox>,
    request: &WorktreeRequest,
) -> Result<(Worktree, Sandboxed)> {
    let change = match request.at {
        WorktreeAt::DefaultBranch => None,
        WorktreeAt::Change(number) => Some(number),
        WorktreeAt::Clone => {
            return Err(Error::Config(
                "a sandbox works in a repository of its own, not in a clone of this computer".into(),
            ));
        }
    };
    let git = &shared.git.git;
    let forge = forge(shared, &request.connection, &request.repository, TokenUse::Read).await?;
    let copy = repository_path(&shared.git.copies(), &request.connection, &request.repository)?;
    let name = shared.git.name();
    let (default, start) = {
        // One at a time: they share the ref of the default branch.
        let _cloning = shared.git.cloning.lock().await;
        repo::init_bare(git, &copy).await?;
        let credentials = forge.credentials.as_ref();
        let branch = repo::default_branch(git, &copy, &forge.url, credentials).await?;
        let tracking = branch.replacen("refs/heads/", "refs/remotes/origin/", 1);
        repo::fetch(git, &copy, &forge.url, &branch, &tracking, credentials).await?;
        let commit = repo::resolve(git, &copy, &format!("{tracking}^{{commit}}")).await?;
        let start = match change {
            None => commit.clone(),
            Some(number) => {
                let fetched = format!("refs/gargouille/fetch/{name}");
                let source = forge.access.change_ref(number);
                repo::fetch(git, &copy, &forge.url, &source, &fetched, credentials).await?;
                let start = repo::resolve(git, &copy, &format!("{fetched}^{{commit}}")).await?;
                // Its session marks where it starts: git keeps what no ref holds for days.
                repo::delete_refs(git, &copy, &fetched).await?;
                start
            }
        };
        (DefaultBranch { tracking, commit }, start)
    };
    let folder = request.repository.rsplit('/').next().unwrap_or_default();
    let sandboxed = Sandboxed {
        // Not the workspace itself, which may be the home of what runs there. A path of the
        // sandbox's system, not of this one.
        dir: format!("{}/src/{folder}", sandbox.workdir().display()).into(),
        sandbox,
        start,
    };
    let branch = format!("gargouille/{name}");
    let seeding = sandboxed.seed(git, &copy, &forge.url, &branch, &default);
    within(SEEDING, "giving the sandbox its repository", seeding).await?;
    let worktree = Worktree {
        path: sandboxed.dir.clone(),
        clone: copy,
        branch: Some(branch),
        created: true,
        connection: request.connection.clone(),
        repository: request.repository.clone(),
    };
    Ok((worktree, sandboxed))
}

/// Gives `wanted` and all they hold, of the repository at `dir`, but what `known` holds. That one
/// may be no ancestor of theirs, a branch having moved: its files count all the same with
/// `--shallow`.
fn pack<'a>(dir: &'a Path, wanted: impl IntoIterator<Item = &'a str>, known: Option<&str>) -> Run<'a> {
    let mut revisions = String::new();
    for commit in wanted {
        revisions.extend([commit, "\n"]);
    }
    if let Some(known) = known {
        revisions.extend(["^", known, "\n"]);
    }
    let args = [
        "pack-objects",
        "--quiet",
        "--revs",
        "--thin",
        "--shallow",
        "--delta-base-offset",
        "--stdout",
    ];
    Run::new(dir, args).input(revisions)
}

/// Stores what [`pack`] gives in the repository at `dir`, as `options` ask.
fn unpack<'a>(dir: &'a Path, options: &[&str]) -> Run<'a> {
    Run::new(dir, ["index-pack", "--stdin", "--fix-thin"].iter().chain(options))
}

/// `said`, when it reads as an object's id and nothing else.
fn object_id(said: String) -> Result<String> {
    if matches!(said.len(), 40 | 64) && said.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        Ok(said)
    } else {
        Err(Error::Git("the sandbox's git did not say a commit's id".into()))
    }
}

/// `work`, which is `what`, unless it takes more than `limit`: what it runs is then ended.
async fn within<T>(limit: Duration, what: &str, work: impl Future<Output = Result<T>>) -> Result<T> {
    tokio::time::timeout(limit, work)
        .await
        .unwrap_or_else(|_| Err(Error::Git(format!("{what} took more than {limit:?}: given up"))))
}
