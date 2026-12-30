//! Snapshots of a session's worktree, at the end of its turns (and when its background work ends
//! while it is idle, `background`): commits under
//! `refs/gargouille/<session>/<n>`, made without touching `HEAD`, the index, the working tree or
//! any branch.
//!
//! The working tree is read into a temporary index (a copy of the worktree's, so that only what
//! changed is read again): `git add -A` (untracked files too, ignored ones not), `write-tree`,
//! then `commit-tree` with the previous snapshot as its parent, and `update-ref` creating the ref.
//! Nothing changed since the last snapshot: none is made.
//!
//! **The base.** Where the session started, `refs/gargouille/<session>/base`: the worktree's
//! `HEAD` when the session starts ([`mark_base`]). The first snapshot's parent, and what it is
//! compared with: what the agent commits during its first turn is in it, though `HEAD` moved.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use gargouille_model::Timestamp;
use gargouille_model::agent::{SessionKey, Snapshot, SnapshotPoint};

use super::process::{Git, Run, Runs};
use crate::{Error, Result};

/// How large a diff may be: a review reads it whole.
pub(crate) const MAX_DIFF_BYTES: u64 = 32 * 1024 * 1024;

/// Who a snapshot's commit is by: Gargouille, not the user (whose identity may not be set).
const IDENTITY: [(&str, &str); 4] = [
    ("GIT_AUTHOR_NAME", "Gargouille"),
    ("GIT_AUTHOR_EMAIL", "gargouille@localhost"),
    ("GIT_COMMITTER_NAME", "Gargouille"),
    ("GIT_COMMITTER_EMAIL", "gargouille@localhost"),
];

/// Where `session`'s snapshots are: `refs/gargouille/<session>/`.
pub(crate) fn prefix(session: SessionKey) -> String {
    format!("refs/gargouille/{}/", session.0)
}

/// Where `session` started: `refs/gargouille/<session>/base`.
pub(crate) fn base_ref(session: SessionKey) -> String {
    format!("{}base", prefix(session))
}

/// What Gargouille last pushed of `session`'s worktree: `refs/gargouille/<session>/pushed`
/// (no snapshot: not a number).
pub(crate) fn pushed_ref(session: SessionKey) -> String {
    format!("{}pushed", prefix(session))
}

/// Marks where `session` starts in the worktree at `dir`: its `HEAD` now, unless marked already
/// (nor before the first commit: the base is then the empty tree).
pub(crate) async fn mark_base(git: &Git, dir: &Path, session: SessionKey) -> Result<()> {
    match head(git, dir).await {
        Some(head) => mark_base_at(git, dir, session, &head).await,
        None => Ok(()),
    }
}

/// Marks that `session` starts at `commit` of the repository at `dir`, unless marked already.
pub(crate) async fn mark_base_at(git: &Git, dir: &Path, session: SessionKey, commit: &str) -> Result<()> {
    let name = base_ref(session);
    if verified(git, dir, &format!("{name}^{{commit}}")).await.is_some() {
        return Ok(());
    }
    // Created only: one there already is never replaced.
    git.output(Run::new(dir, ["update-ref", "--", name.as_str(), commit, ""]))
        .await?;
    Ok(())
}

/// Marks `commit`, of `session`'s worktree at `dir`, as pushed: it is saved.
pub(crate) async fn mark_pushed(git: &Git, dir: &Path, session: SessionKey, commit: &str) -> Result<()> {
    let name = pushed_ref(session);
    git.output(Run::new(dir, ["update-ref", "--", name.as_str(), commit]))
        .await?;
    Ok(())
}

/// Where `session` started: its base when marked, else `HEAD` (`None` before the first commit).
async fn base(git: &Git, dir: &Path, session: SessionKey) -> Option<String> {
    match verified(git, dir, &format!("{}^{{commit}}", base_ref(session))).await {
        Some(base) => Some(base),
        None => head(git, dir).await,
    }
}

/// Records `tree`, of the repository at `dir`, as `session`'s next snapshot, unless nothing changed
/// since the last (since the session's base, before the first).
pub(crate) async fn record(git: &Git, dir: &Path, session: SessionKey, tree: &str) -> Result<Option<Snapshot>> {
    let snapshots = list(git, dir, session).await?;
    let parent = match snapshots.last() {
        Some(last) => Some(last.commit.clone()),
        None => base(git, dir, session).await,
    };
    let before = match &parent {
        Some(parent) => {
            git.output(Run::new(dir, ["rev-parse", "--verify", &format!("{parent}^{{tree}}")]))
                .await?
        }
        None => empty_tree(git, dir).await?,
    };
    if before == tree {
        return Ok(None);
    }
    let number = snapshots.last().map_or(1, |last| last.number + 1);
    let message = format!("Gargouille: session {}, snapshot {number}", session.0);
    let at = Timestamp::now();
    let commit = commit_tree(git, dir, tree, parent.as_deref(), &message, at).await?;
    let name = format!("{}{number}", prefix(session));
    // Created only: one there already (another snapshot meanwhile) fails, never replaced.
    git.output(Run::new(dir, ["update-ref", "--", name.as_str(), commit.as_str(), ""]))
        .await?;
    Ok(Some(Snapshot {
        number,
        commit,
        // Its time is the commit's, to the second, as listing reads it back.
        at: Timestamp(at.0.div_euclid(1000) * 1000),
    }))
}

/// A commit of Gargouille's own holding `tree`, made at `at`, on no ref.
pub(super) async fn commit_tree(
    git: &dyn Runs,
    dir: &Path,
    tree: &str,
    parent: Option<&str>,
    message: &str,
    at: Timestamp,
) -> Result<String> {
    let mut args = vec!["commit-tree", "--no-gpg-sign", "-m", message];
    if let Some(parent) = parent {
        args.extend(["-p", parent]);
    }
    args.push(tree);
    let date = format!("@{} +0000", at.0.div_euclid(1000));
    let mut run = Run::new(dir, args)
        .env("GIT_AUTHOR_DATE", date.as_str())
        .env("GIT_COMMITTER_DATE", date.as_str());
    for (name, value) in IDENTITY {
        run = run.env(name, value);
    }
    git.output(run).await
}

/// `session`'s snapshots in the repository at `dir`, in order.
pub(crate) async fn list(git: &Git, dir: &Path, session: SessionKey) -> Result<Vec<Snapshot>> {
    let prefix = prefix(session);
    let refs = git
        .output(Run::new(
            dir,
            [
                "for-each-ref",
                "--format=%(refname)%09%(objectname)%09%(creatordate:unix)",
                "--",
                prefix.as_str(),
            ],
        ))
        .await?;
    let mut snapshots: Vec<Snapshot> = refs
        .lines()
        .filter_map(|line| {
            let mut fields = line.split('\t');
            let number = fields.next()?.strip_prefix(prefix.as_str())?.parse().ok()?;
            let commit = fields.next()?.to_owned();
            let seconds: i64 = fields.next()?.parse().ok()?;
            Some(Snapshot {
                number,
                commit,
                at: Timestamp(seconds.saturating_mul(1000)),
            })
        })
        .collect();
    snapshots.sort_by_key(|snapshot| snapshot.number);
    Ok(snapshots)
}

/// The diff from `from` to `to`, as a patch, `now` being the tree of the session's files when one is
/// [`SnapshotPoint::Now`]: no external diff or text conversion runs.
pub(crate) async fn diff(
    git: &Git,
    dir: &Path,
    session: SessionKey,
    from: SnapshotPoint,
    to: SnapshotPoint,
    now: Option<&str>,
) -> Result<String> {
    let snapshots = list(git, dir, session).await?;
    let from = point(git, dir, session, &snapshots, now, from).await?;
    let to = point(git, dir, session, &snapshots, now, to).await?;
    let patch = git
        .bytes(
            Run::new(
                dir,
                [
                    "diff",
                    "--no-ext-diff",
                    "--no-textconv",
                    "--no-color",
                    from.as_str(),
                    to.as_str(),
                    "--",
                ],
            )
            .limit(MAX_DIFF_BYTES),
        )
        .await?;
    Ok(String::from_utf8_lossy(&patch).into_owned())
}

/// The tree or commit `point` is, `now` being the tree of the files.
async fn point(
    git: &Git,
    dir: &Path,
    session: SessionKey,
    snapshots: &[Snapshot],
    now: Option<&str>,
    point: SnapshotPoint,
) -> Result<String> {
    match point {
        SnapshotPoint::Snapshot(number) => snapshots
            .iter()
            .find(|snapshot| snapshot.number == number)
            .map(|snapshot| snapshot.commit.clone())
            .ok_or_else(|| Error::Git(format!("{session} has no snapshot {number}"))),
        SnapshotPoint::Base => {
            let base = match snapshots.first() {
                Some(first) => parent(git, dir, &first.commit).await,
                None => base(git, dir, session).await,
            };
            match base {
                Some(base) => Ok(base),
                None => empty_tree(git, dir).await,
            }
        }
        SnapshotPoint::Now => now
            .map(str::to_owned)
            .ok_or_else(|| Error::Git(format!("the files of {session} were not read"))),
    }
}

/// `HEAD`'s commit; `None` before the first commit.
async fn head(git: &dyn Runs, dir: &Path) -> Option<String> {
    verified(git, dir, "HEAD^{commit}").await
}

/// `commit`'s first parent; `None` for a root commit.
async fn parent(git: &Git, dir: &Path, commit: &str) -> Option<String> {
    verified(git, dir, &format!("{commit}^")).await
}

pub(super) async fn verified(git: &dyn Runs, dir: &Path, name: &str) -> Option<String> {
    git.output(Run::new(dir, ["rev-parse", "--verify", "--quiet", name]))
        .await
        .ok()
        .filter(|id| !id.is_empty())
}

/// The empty tree, in the repository's hash.
async fn empty_tree(git: &Git, dir: &Path) -> Result<String> {
    let index = TempIndex::new();
    git.output(Run::new(dir, ["write-tree"]).env("GIT_INDEX_FILE", index.0.as_os_str()))
        .await
}

/// The tree of the working tree at `dir` now: its files, untracked ones too, ignored ones not;
/// read into a temporary copy of its index, which is left alone.
pub(crate) async fn tree_now(git: &Git, dir: &Path) -> Result<String> {
    let index = git
        .output(Run::new(
            dir,
            ["rev-parse", "--path-format=absolute", "--git-path", "index"],
        ))
        .await?;
    let temporary = TempIndex::new();
    match tokio::fs::copy(&index, &temporary.0).await {
        Ok(_) => {}
        // Before the first `git add`: none.
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(Error::Git(format!("cannot copy the index {index}: {error}"))),
    }
    tree_through(git, dir, temporary.0.as_os_str()).await
}

/// The tree of the working tree at `dir` now, read into `index`, a copy of its own.
pub(super) async fn tree_through(git: &dyn Runs, dir: &Path, index: &OsStr) -> Result<String> {
    git.output(Run::new(dir, ["add", "--all", "--", "."]).env("GIT_INDEX_FILE", index))
        .await?;
    git.output(Run::new(dir, ["write-tree"]).env("GIT_INDEX_FILE", index))
        .await
}

/// A temporary index file, removed when dropped (with git's lock beside it, if any).
struct TempIndex(PathBuf);

impl TempIndex {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        Self(std::env::temp_dir().join(format!(
            "gargouille-index-{}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
            Timestamp::now().0
        )))
    }
}

impl Drop for TempIndex {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
        let mut lock = self.0.clone().into_os_string();
        lock.push(".lock");
        let _ = std::fs::remove_file(lock);
    }
}
