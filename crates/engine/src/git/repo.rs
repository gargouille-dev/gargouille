//! Git operations on a clone and its worktrees: where a repository's top is, fetching a ref into
//! a local one, adding and removing a worktree, pushing, cloning. Those
//! talking to a forge take its [`Credentials`].

use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};

use gargouille_model::agent::UnsavedWork;

use super::process::{Credentials, Git, Run, Runs};
use crate::{Error, Result};

/// The top of the repository `dir` is in, absolute.
pub(crate) async fn top_level(git: &Git, dir: &Path) -> Result<PathBuf> {
    let top = git.output(Run::new(dir, ["rev-parse", "--show-toplevel"])).await?;
    if top.is_empty() {
        return Err(Error::Git(format!("{} is not in a working tree", dir.display())));
    }
    Ok(PathBuf::from(top))
}

/// The ref of `url`'s default branch (`refs/heads/main`), asked to the forge.
pub(crate) async fn default_branch(
    git: &Git,
    dir: &Path,
    url: &str,
    credentials: Option<&Credentials>,
) -> Result<String> {
    let said = git
        .output(Run::new(dir, ["ls-remote", "--symref", "--", url, "HEAD"]).credentials(credentials))
        .await?;
    // `ref: refs/heads/main<TAB>HEAD`
    said.lines()
        .find_map(|line| {
            line.strip_prefix("ref: ")?
                .split_once('\t')?
                .0
                .strip_prefix("refs/heads/")
        })
        .map(|branch| format!("refs/heads/{branch}"))
        .ok_or_else(|| Error::Git("the repository does not say its default branch".into()))
}

/// Fetches `source` of `url` into local ref `destination` of the repository at `dir`: no tags,
/// and no `FETCH_HEAD` (shared by every worktree of a clone).
pub(crate) async fn fetch(
    git: &Git,
    dir: &Path,
    url: &str,
    source: &str,
    destination: &str,
    credentials: Option<&Credentials>,
) -> Result<()> {
    let refspec = format!("+{source}:{destination}");
    git.output(
        Run::new(
            dir,
            [
                "fetch",
                "--quiet",
                "--no-tags",
                "--no-write-fetch-head",
                "--",
                url,
                refspec.as_str(),
            ],
        )
        .credentials(credentials),
    )
    .await?;
    Ok(())
}

/// Adds a worktree of `clone` at `path`, on new branch `branch` at `start` (tracking nothing).
pub(crate) async fn add_worktree(git: &Git, clone: &Path, path: &Path, branch: &str, start: &str) -> Result<()> {
    let args: Vec<OsString> = vec![
        "worktree".into(),
        "add".into(),
        "--quiet".into(),
        "--no-track".into(),
        "-b".into(),
        branch.into(),
        "--".into(),
        path.into(),
        start.into(),
    ];
    git.output(Run::new(clone, args)).await?;
    Ok(())
}

/// Removes worktree `path` of `clone`, unsaved work included, then `branch`: only a worktree
/// under `root`, never the clone itself. A worktree already gone is forgotten; a branch already
/// gone (renamed by the agent, never created) is left so.
///
/// Where each path really is decides: one with a `..` is refused, and links are followed (to
/// what exists of it) before checking it is under the root.
pub(crate) async fn remove_worktree(
    git: &Git,
    root: &Path,
    clone: &Path,
    path: &Path,
    branch: Option<&str>,
) -> Result<()> {
    let refused = || {
        Error::Git(format!(
            "{} is not a worktree Gargouille created: left alone",
            path.display()
        ))
    };
    let (Some(path), Some(clone), Some(root)) = (resolved(path), resolved(clone), resolved(root)) else {
        return Err(refused());
    };
    if !path.starts_with(&root) || path == root || path == clone || clone.starts_with(&path) {
        return Err(refused());
    }
    if path.exists() {
        let args: Vec<OsString> = vec![
            "worktree".into(),
            "remove".into(),
            "--force".into(),
            "--".into(),
            path.clone().into(),
        ];
        if let Err(error) = git.output(Run::new(&clone, args)).await {
            // Git could not delete every file (on Windows: one read-only, or still open a
            // moment): deleted here, then forgotten by git.
            tracing::debug!(path = %path.display(), "git did not remove the worktree, removed here: {error}");
            remove_dir(&path).await?;
            git.output(Run::new(&clone, ["worktree", "prune"])).await?;
        }
    } else {
        git.output(Run::new(&clone, ["worktree", "prune"])).await?;
    }
    if let Some(branch) = branch {
        let name = format!("refs/heads/{branch}");
        let there = git
            .status(Run::new(&clone, ["rev-parse", "--verify", "--quiet", name.as_str()]))
            .await?;
        if there {
            git.output(Run::new(&clone, ["branch", "--quiet", "-D", "--", branch]))
                .await?;
        }
    }
    Ok(())
}

/// How many times a folder is deleted before giving up: Windows refuses to delete a file
/// another process still holds, for a moment.
const REMOVE_ATTEMPTS: u32 = 10;

/// Deletes folder `path` and all it holds, read-only files too (git's objects are), trying again
/// for a moment while a file is still held.
pub(crate) async fn remove_dir(path: &Path) -> Result<()> {
    let mut attempt = 0;
    loop {
        attempt += 1;
        let owned = path.to_owned();
        let removed = tokio::task::spawn_blocking(move || {
            writable(&owned);
            std::fs::remove_dir_all(&owned)
        })
        .await
        .map_err(|error| Error::Git(format!("cannot remove {}: {error}", path.display())))?;
        match removed {
            Ok(()) => return Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) if attempt >= REMOVE_ATTEMPTS => {
                return Err(Error::Git(format!("cannot remove {}: {error}", path.display())));
            }
            Err(_) => tokio::time::sleep(std::time::Duration::from_millis(100)).await,
        }
    }
}

/// Makes `path` and all under it writable (links not followed), so that it can be deleted.
fn writable(path: &Path) {
    let Ok(metadata) = std::fs::symlink_metadata(path) else {
        return;
    };
    if metadata.is_dir()
        && let Ok(entries) = std::fs::read_dir(path)
    {
        for entry in entries.flatten() {
            writable(&entry.path());
        }
    }
    let mut permissions = metadata.permissions();
    if !metadata.file_type().is_symlink() && permissions.readonly() {
        #[allow(
            clippy::permissions_set_readonly_false,
            reason = "only to delete it: the folder goes right after"
        )]
        permissions.set_readonly(false);
        let _ = std::fs::set_permissions(path, permissions);
    }
}

/// Where `path` really is: absolute, its links followed as far as it exists (the rest, not there
/// yet, joined as is). `None` when it holds a `..`, or cannot be made absolute.
fn resolved(path: &Path) -> Option<PathBuf> {
    if path.components().any(|part| part == Component::ParentDir) {
        return None;
    }
    let absolute = std::path::absolute(path).ok()?;
    let mut existing = absolute.as_path();
    let mut rest: Vec<&std::ffi::OsStr> = Vec::new();
    loop {
        if let Ok(real) = std::fs::canonicalize(existing) {
            return Some(rest.iter().rev().fold(real, |path, part| path.join(part)));
        }
        rest.push(existing.file_name()?);
        existing = existing.parent()?;
    }
}

/// Deletes the refs under `prefix` (`refs/gargouille/5/`) of the repository at `dir`.
pub(crate) async fn delete_refs(git: &Git, dir: &Path, prefix: &str) -> Result<()> {
    let refs = git
        .output(Run::new(dir, ["for-each-ref", "--format=%(refname)", "--", prefix]))
        .await?;
    for name in refs.lines().filter(|name| !name.is_empty()) {
        git.output(Run::new(dir, ["update-ref", "-d", "--", name])).await?;
    }
    Ok(())
}

/// Whether `branch` may name a branch.
pub(crate) async fn valid_branch(git: &Git, dir: &Path, branch: &str) -> Result<bool> {
    if branch.starts_with('-') || branch.trim() != branch {
        return Ok(false);
    }
    // The full ref, strictly: `--branch` would expand `@{-1}`.
    let name = format!("refs/heads/{branch}");
    git.status(Run::new(dir, ["check-ref-format", name.as_str()])).await
}

/// Pushes commit `commit` of `dir` (an id, or `HEAD`) to `branch` of `url`: created, or moved
/// forward; never forced, and no hook runs (`--no-verify`).
pub(crate) async fn push(
    git: &Git,
    dir: &Path,
    commit: &str,
    url: &str,
    branch: &str,
    credentials: Option<&Credentials>,
) -> Result<()> {
    let refspec = format!("{commit}:refs/heads/{branch}");
    git.output(
        Run::new(
            dir,
            [
                "push",
                "--quiet",
                "--no-verify",
                "--porcelain",
                "--",
                url,
                refspec.as_str(),
            ],
        )
        .credentials(credentials),
    )
    .await?;
    Ok(())
}

/// Makes `path` a bare repository, unless it is one.
pub(crate) async fn init_bare(git: &Git, path: &Path) -> Result<()> {
    tokio::fs::create_dir_all(path)
        .await
        .map_err(|error| Error::Git(format!("cannot create {}: {error}", path.display())))?;
    git.output(Run::new(path, ["init", "--quiet", "--bare"])).await?;
    Ok(())
}

/// Clones `url` into `path`, which must not exist yet.
pub(crate) async fn clone(git: &Git, url: &str, path: &Path, credentials: Option<&Credentials>) -> Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| Error::Git(format!("{} has no parent", path.display())))?;
    tokio::fs::create_dir_all(parent)
        .await
        .map_err(|error| Error::Git(format!("cannot create {}: {error}", parent.display())))?;
    let args: Vec<OsString> = vec!["clone".into(), "--quiet".into(), "--".into(), url.into(), path.into()];
    git.output(Run::new(parent, args).credentials(credentials)).await?;
    Ok(())
}

/// What the working tree at `dir` would lose were it removed: its tracked files changed and not
/// committed, its untracked files (each, ignored ones not), and the commits of its `HEAD` on no
/// remote-tracking branch nor under `known` (refs whose commits are saved; one not there is
/// skipped). Its branch is not said.
pub(crate) async fn unsaved(git: &dyn Runs, dir: &Path, known: &[String]) -> Result<UnsavedWork> {
    let status = git
        .output(Run::new(
            dir,
            [
                "status",
                "--porcelain=v1",
                "--untracked-files=all",
                "--ignore-submodules=none",
            ],
        ))
        .await?;
    let (mut changed, mut untracked) = (0, 0);
    for line in status.lines().filter(|line| !line.is_empty()) {
        if line.starts_with("??") {
            untracked += 1;
        } else {
            changed += 1;
        }
    }
    let head = git
        .status(Run::new(dir, ["rev-parse", "--verify", "--quiet", "HEAD^{commit}"]))
        .await?;
    let mut unpushed = 0;
    if head {
        let mut args: Vec<OsString> = vec![
            "rev-list".into(),
            "--count".into(),
            "HEAD".into(),
            "--not".into(),
            "--remotes".into(),
        ];
        for name in known {
            let verify = format!("{name}^{{commit}}");
            if git
                .status(Run::new(dir, ["rev-parse", "--verify", "--quiet", verify.as_str()]))
                .await?
            {
                args.push(name.into());
            }
        }
        let count = git.output(Run::new(dir, args)).await?;
        unpushed = count
            .trim()
            .parse()
            .map_err(|_| Error::Git(format!("git rev-list --count answered {count:?}")))?;
    }
    Ok(UnsavedWork {
        branch: None,
        changed,
        untracked,
        unpushed,
    })
}

/// The commit `HEAD` of `dir` is at, by its id.
pub(crate) async fn head(git: &Git, dir: &Path) -> Result<String> {
    resolve(git, dir, "HEAD^{commit}").await
}

/// The id of the object `name` is, in the repository at `dir`.
pub(crate) async fn resolve(git: &Git, dir: &Path, name: &str) -> Result<String> {
    git.output(Run::new(dir, ["rev-parse", "--verify", "--quiet", name]))
        .await
}

/// The longest branch name told.
const BRANCH_BYTES: u64 = 1024;

/// The branch checked out in `dir` now (`fix`), `None` when it is on none (detached), or on one
/// whose name can't be told.
pub(crate) async fn current_branch(git: &dyn Runs, dir: &Path) -> Result<Option<String>> {
    let run = Run::new(dir, ["symbolic-ref", "--short", "-q", "HEAD"]).limit(BRANCH_BYTES);
    match git.output(run).await {
        Ok(branch) if !branch.is_empty() => Ok(Some(branch)),
        Ok(_) | Err(Error::Git(_) | Error::GitTooLarge { .. }) => Ok(None),
        Err(error) => Err(error),
    }
}
