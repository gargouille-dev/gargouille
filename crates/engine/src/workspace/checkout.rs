//! A session's git: a worktree of this machine, or a repository in a sandbox, which the engine reads
//! through its own copy ([`sandboxed`]). What is asked of it is the same, its session's lock held.

use std::path::Path;
use std::sync::Arc;

use gargouille_model::agent::{SessionKey, Snapshot, SnapshotPoint, UnsavedWork, Worktree, WorktreeRequest};
use gargouille_sandbox::{Sandbox, SandboxSpec};

use crate::git::sandboxed::{self, LIMITS, Sandboxed};
use crate::git::{self, repo, snapshot};
use crate::{Error, Result, Shared};

/// Where a session works in git.
#[derive(Debug, Clone)]
pub(super) struct Checkout {
    worktree: Worktree,
    place: Place,
}

/// On which side its files are.
#[derive(Debug, Clone)]
enum Place {
    /// A worktree of this machine.
    Here,
    /// A sandbox, the worktree's `path` being there, and its `clone` the engine's copy.
    Sandbox(Sandboxed),
    /// A sandbox of another run, not found again (#1174): what was copied is all there is.
    Away,
}

impl Checkout {
    /// `worktree`, of this machine.
    pub(super) fn here(worktree: Worktree) -> Self {
        Self {
            worktree,
            place: Place::Here,
        }
    }

    /// A new sandbox, given the repository `request` asks for: none is left when it can't be.
    pub(super) async fn in_new_sandbox(shared: &Shared, request: &WorktreeRequest) -> Result<Self> {
        let sandbox = shared.host.create(&SandboxSpec::default()).await?;
        match sandboxed::prepare(shared, Arc::clone(&sandbox), request).await {
            Ok((worktree, sandboxed)) => Ok(Self {
                worktree,
                place: Place::Sandbox(sandboxed),
            }),
            Err(error) => {
                destroy(shared, &*sandbox).await;
                Err(error)
            }
        }
    }

    /// Session `key`'s, stored as `worktree`.
    pub(super) fn stored(shared: &Shared, key: SessionKey, worktree: Worktree) -> Self {
        let place = if shared.git.is_copy(&worktree.clone) {
            shared.workspaces.sandboxed(key).map_or(Place::Away, Place::Sandbox)
        } else {
            Place::Here
        };
        Self { worktree, place }
    }

    pub(super) fn worktree(&self) -> &Worktree {
        &self.worktree
    }

    /// Its sandbox; `None` on this machine.
    pub(super) fn sandboxed(&self) -> Result<Option<&Sandboxed>> {
        match &self.place {
            Place::Here => Ok(None),
            Place::Sandbox(sandboxed) => Ok(Some(sandboxed)),
            Place::Away => Err(Error::SandboxAway("Gargouille restarted since".into())),
        }
    }

    /// The repository of this machine its session's refs are in: what is read, and pushed from.
    pub(super) fn repository(&self) -> &Path {
        match self.place {
            Place::Here => &self.worktree.path,
            Place::Sandbox(_) | Place::Away => &self.worktree.clone,
        }
    }

    /// Marks where session `key` starts, unless marked already: the base of its snapshots.
    pub(super) async fn mark_base(&self, shared: &Shared, key: SessionKey) -> Result<()> {
        let git = &shared.git.git;
        match self.sandboxed()? {
            None => snapshot::mark_base(git, self.repository(), key).await,
            Some(sandboxed) => snapshot::mark_base_at(git, self.repository(), key, sandboxed.start()).await,
        }
    }

    /// The tree of its files now, untracked ones too, ignored ones not, in [`Self::repository`].
    async fn tree_now(&self, shared: &Shared, key: SessionKey) -> Result<String> {
        let git = &shared.git.git;
        match self.sandboxed()? {
            None => snapshot::tree_now(git, self.repository()).await,
            Some(sandboxed) => sandboxed.copy_out(git, self.repository(), key, LIMITS).await,
        }
    }

    /// Snapshots it for session `key`: `None` when nothing changed since the last one.
    pub(super) async fn snapshot(&self, shared: &Shared, key: SessionKey) -> Result<Option<Snapshot>> {
        let tree = self.tree_now(shared, key).await?;
        snapshot::record(&shared.git.git, self.repository(), key, &tree).await
    }

    /// The changes of session `key` from `from` to `to`, as a patch.
    pub(super) async fn diff(
        &self,
        shared: &Shared,
        key: SessionKey,
        from: SnapshotPoint,
        to: SnapshotPoint,
    ) -> Result<String> {
        // Read only when it is asked for: a sandbox that does not run has none to give.
        let now = if [from, to].contains(&SnapshotPoint::Now) {
            Some(Box::pin(self.tree_now(shared, key)).await?)
        } else {
            None
        };
        snapshot::diff(&shared.git.git, self.repository(), key, from, to, now.as_deref()).await
    }

    /// The commit session `key` is at, there to be pushed. Of a sandbox that can't be read now, the
    /// one it was at when last copied: at the end of its last turn.
    pub(super) async fn head(&self, shared: &Shared, key: SessionKey) -> Result<String> {
        let git = &shared.git.git;
        let copied = match self.sandboxed() {
            Ok(None) => return repo::head(git, self.repository()).await,
            Ok(Some(sandboxed)) => sandboxed.copy_out(git, self.repository(), key, LIMITS).await.map(drop),
            Err(error) => Err(error),
        };
        match copied {
            Err(Error::SandboxAway(why)) => tracing::info!(%key, "pushing what was last copied: {why}"),
            copied => copied?,
        }
        sandboxed::copied_head(git, self.repository(), key).await
    }

    /// What deleting session `key` would lose of it; `None` for the clone itself, which stays, and
    /// a worktree already gone.
    pub(super) async fn unsaved(&self, shared: &Shared, key: SessionKey) -> Result<Option<UnsavedWork>> {
        let git = &shared.git.git;
        let known = [snapshot::base_ref(key), snapshot::pushed_ref(key)];
        let work = match self.sandboxed()? {
            None if !self.worktree.created || !self.worktree.path.exists() => return Ok(None),
            None => {
                let work = repo::unsaved(git, &self.worktree.path, &known).await?;
                // The branch it is on now: the agent may have made another, or left it on none.
                let branch = repo::current_branch(git, &self.worktree.path).await?;
                UnsavedWork { branch, ..work }
            }
            Some(sandboxed) => {
                // It has the commits, not the session's refs.
                let mut commits = Vec::new();
                for name in known {
                    commits.extend(repo::resolve(git, self.repository(), &format!("{name}^{{commit}}")).await);
                }
                sandboxed.unsaved(&commits, LIMITS).await?
            }
        };
        Ok((!work.is_empty()).then_some(work))
    }

    /// What was made for its session goes: the worktree Gargouille created, or the sandbox.
    pub(super) async fn discard(&self, shared: &Shared) {
        match &self.place {
            Place::Here => git::discard(shared, &self.worktree).await,
            Place::Sandbox(sandboxed) => destroy(shared, &**sandboxed.sandbox()).await,
            Place::Away => tracing::warn!("a sandbox of another run is left: nothing tells which it is"),
        }
    }
}

async fn destroy(shared: &Shared, sandbox: &dyn Sandbox) {
    if let Err(error) = shared.host.destroy(sandbox.id()).await {
        tracing::warn!("cannot destroy a sandbox: {error}");
    }
}
