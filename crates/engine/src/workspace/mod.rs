//! Where a session works, and the life of that place: the only way `agents` reaches it.
//!
//! A [`Workspace`] is a folder of the user's, a folder made for the session, or a worktree of a
//! clone. It is prepared before the session's agent starts ([`Workspace::prepare`]), discarded
//! when it does not start, stored with the session, and removed with it, but for what is the
//! user's.
//!
//! One working in git is snapshotted at the end of each turn, and when its background work ends
//! while idle (each snapshot published as a [`Changed::Snapshot`](crate::Changed::Snapshot)), and
//! pushed on the user's click. What a session's agent worked on is offered for linking, in git or
//! not.
//!
//! - `turns`: a turn and a follow-up, from their start to their end, and what the agent tells
//!   between ([`Watcher`]);
//! - `background`: snapshots when an idle session's background work ends (ACP v2);
//! - `links`: what a session's agent worked on, found, offered, linked or dismissed;
//! - `push`: a session's branch pushed, a pull or merge request opened, logged like every write.
//!
//! A session's work in its workspace is one at a time ([`Workspaces::lock`]): a turn's end (its
//! snapshot, its links) is done before the next turn starts, and before its snapshots or links are
//! read; so is a snapshot when background work ends.
//!
//! Running git, the clones and the forge's tokens are `git`'s, which knows no session's life.

mod background;
mod links;
mod push;
mod turns;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use gargouille_model::Timestamp;
use gargouille_model::agent::{SessionKey, Snapshot, SnapshotPoint, UnsavedWork, Workplace, Worktree};
use gargouille_source::TokenUse;

pub(crate) use self::links::worked;
pub(crate) use self::turns::{Watcher, follow_up_ended, turn_ended, turn_starts};
use crate::git::{self, repo, snapshot};
use crate::{Engine, Error, Handle, Result, Shared};

/// The sessions' work in their workspaces: a lock per session, and the background work followed.
#[derive(Default)]
pub(crate) struct Workspaces {
    /// One work at a time per session.
    locks: Mutex<HashMap<SessionKey, Arc<tokio::sync::Mutex<()>>>>,
    /// The sessions whose background work ending is snapshotted.
    background: Arc<background::Background>,
    /// Held by a test: what the ends of turns do in the background waits.
    #[cfg(test)]
    ends: tokio::sync::RwLock<()>,
}

impl Workspaces {
    /// Session `session`'s lock: its work in its workspace is one at a time.
    pub(crate) fn lock(&self, session: SessionKey) -> Arc<tokio::sync::Mutex<()>> {
        Arc::clone(
            self.locks
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .entry(session)
                .or_default(),
        )
    }

    fn forget(&self, session: SessionKey) {
        self.locks
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&session);
    }

    /// What the ends of turns do in the background waits until the guard is dropped, as other git
    /// work of the session would make it.
    #[cfg(test)]
    pub(crate) async fn hold_ends(&self) -> tokio::sync::RwLockWriteGuard<'_, ()> {
        self.ends.write().await
    }

    /// Background snapshots wait until released (tests).
    #[cfg(test)]
    pub(crate) fn hold_background(&self) {
        self.background.hold();
    }

    /// The background snapshots held go.
    #[cfg(test)]
    pub(crate) fn release_background(&self) {
        self.background.release();
    }

    /// No background snapshot waits, nor runs.
    #[cfg(test)]
    pub(crate) fn background_settled(&self) -> bool {
        self.background.settled()
    }

    /// How many background snapshots were attempted.
    #[cfg(test)]
    pub(crate) fn background_attempts(&self) -> usize {
        self.background.attempts()
    }
}

/// Where a session works.
#[derive(Debug, Clone)]
pub(crate) struct Workspace {
    folder: PathBuf,
    kind: Kind,
}

/// What a workspace is, so what of it goes with its session.
#[derive(Debug, Clone)]
enum Kind {
    /// A folder of the user's: it stays.
    Theirs,
    /// A folder made for the session: it goes while empty. What the agent wrote there stays.
    Made,
    /// A clone, or a worktree of it: it goes when Gargouille created it, never the clone.
    Git(Worktree),
}

impl Workspace {
    /// Where a new session works, as `workplace` asks: made now when it has to be. Nothing is
    /// stored yet; a start that fails [`discard`](Self::discard)s it.
    pub(crate) async fn prepare(shared: &Arc<Shared>, workplace: &Workplace) -> Result<Self> {
        Ok(match workplace {
            Workplace::Folder(folder) => Self {
                folder: absolute(folder)?,
                kind: Kind::Theirs,
            },
            Workplace::NewFolderIn(root) => Self {
                folder: new_folder(&absolute(root)?).await?,
                kind: Kind::Made,
            },
            Workplace::Worktree { clone, request } => {
                Self::in_git(git::prepare(shared, &absolute(clone)?, request).await?)
            }
            Workplace::ToClone { request } => {
                let cloned =
                    git::clone_for_session(shared, &request.connection, &request.repository, std::future::pending());
                let clone = cloned.await.ok_or(Error::Stopped)??;
                Self::in_git(git::prepare(shared, &clone.path, request).await?)
            }
        })
    }

    fn in_git(worktree: Worktree) -> Self {
        Self {
            folder: worktree.path.clone(),
            kind: Kind::Git(worktree),
        }
    }

    /// Stored session `key`'s, in `folder`. What cannot be read is told as the user's own folder:
    /// it stays.
    pub(crate) async fn stored(shared: &Shared, key: SessionKey, folder: PathBuf) -> Self {
        let kind = shared
            .store(move |store| {
                store.read(|r| {
                    Ok(match r.session_worktree(key)? {
                        Some(worktree) => Kind::Git(worktree),
                        None if r.session_owns_folder(key)? => Kind::Made,
                        None => Kind::Theirs,
                    })
                })
            })
            .await
            .unwrap_or_else(|error| {
                tracing::warn!(%key, "cannot read where the session works, it stays: {error}");
                Kind::Theirs
            });
        Self { folder, kind }
    }

    /// Its folder, absolute: the agent's working directory.
    pub(crate) fn folder(&self) -> &Path {
        &self.folder
    }

    /// Stores it as session `key`'s, in the write that creates the session.
    pub(crate) fn store(&self, w: &mut gargouille_store::Writer<'_>, key: SessionKey) -> gargouille_store::Result<()> {
        match &self.kind {
            Kind::Theirs => Ok(()),
            Kind::Made => w.set_session_owns_folder(key),
            Kind::Git(worktree) => w.set_session_worktree(key, worktree),
        }
    }

    /// Session `key` started here: in git, where it starts is marked, the base of its snapshots.
    pub(crate) async fn started(&self, shared: &Shared, key: SessionKey) {
        let Kind::Git(worktree) = &self.kind else { return };
        let lock = shared.workspaces.lock(key);
        let _held = lock.lock().await;
        if let Err(error) = snapshot::mark_base(&shared.git.git, &worktree.path, key).await {
            tracing::warn!(%key, "cannot mark where the session starts: {error}");
        }
    }

    /// Follows what session `key`'s new agent tells, for the snapshots of its background work;
    /// `None` when it does not work in git.
    pub(crate) fn watcher(&self, shared: &Arc<Shared>, key: SessionKey) -> Option<Watcher> {
        matches!(self.kind, Kind::Git(_)).then(|| Watcher::new(shared, key))
    }

    /// The session it was prepared for did not start: what was made for it goes.
    pub(crate) async fn discard(self, shared: &Shared) {
        match &self.kind {
            Kind::Theirs => {}
            Kind::Made => {
                if let Err(error) = tokio::fs::remove_dir(&self.folder).await {
                    tracing::warn!(
                        "cannot remove {}, made for a session that did not start: {error}",
                        self.folder.display()
                    );
                }
            }
            Kind::Git(worktree) => git::discard(shared, worktree).await,
        }
    }

    /// Session `key` is about to be deleted: what was made for it goes, its snapshots with it, so
    /// that once the session is gone, so are they. A failure is logged.
    pub(crate) async fn remove(self, shared: &Shared, key: SessionKey) {
        // First: a background snapshot waiting does not take its lock again.
        shared.workspaces.background.forget(key);
        let lock = shared.workspaces.lock(key);
        let held = lock.lock().await;
        match &self.kind {
            Kind::Theirs => {}
            Kind::Made => {
                if let Err(error) = tokio::fs::remove_dir(&self.folder).await {
                    tracing::debug!(%key, "the session's folder stays: {error}");
                }
            }
            Kind::Git(worktree) => {
                if let Err(error) = repo::delete_refs(&shared.git.git, &worktree.clone, &snapshot::prefix(key)).await {
                    tracing::warn!(%key, "cannot delete the session's snapshots: {error}");
                }
                git::discard(shared, worktree).await;
            }
        }
        drop(held);
        shared.workspaces.forget(key);
    }
}

/// `path`, absolute (from the engine's working directory).
pub(crate) fn absolute(path: &Path) -> Result<PathBuf> {
    std::path::absolute(path).map_err(|error| Error::Config(format!("{}: {error}", path.display())))
}

/// A new empty folder under `root` (made too when missing), named for now
/// (`2026-12-12T10-31-04Z`; `-2`, `-3`… after it when that one exists): never one already there.
async fn new_folder(root: &Path) -> Result<PathBuf> {
    let cannot = |path: &Path, error: std::io::Error| Error::Config(format!("{}: {error}", path.display()));
    tokio::fs::create_dir_all(root)
        .await
        .map_err(|error| cannot(root, error))?;
    // `:` is no file name's on Windows.
    let name = Timestamp::now().to_rfc3339().replace(':', "-");
    for n in 1_u32.. {
        let folder = if n == 1 {
            root.join(&name)
        } else {
            root.join(format!("{name}-{n}"))
        };
        match tokio::fs::create_dir(&folder).await {
            Ok(()) => return Ok(folder),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(cannot(&folder, error)),
        }
    }
    unreachable!("a free name comes before u32::MAX")
}

/// Snapshots `worktree`, session `key`'s, its lock held: one written is published
/// ([`Changed::Snapshot`](crate::Changed::Snapshot)), before its lock goes (whoever reads the
/// snapshots after the change reads it).
async fn snapshot_locked(shared: &Shared, key: SessionKey, worktree: &Worktree) -> Result<Option<Snapshot>> {
    let taken = snapshot::take(&shared.git.git, &worktree.path, key).await?;
    if taken.is_some() {
        snapshot_published(shared, key).await;
    }
    Ok(taken)
}

/// Tells the frontends session `key` has a new snapshot: a change of no write, at the store's
/// current revision (nothing is recorded: a snapshot is a git ref).
async fn snapshot_published(shared: &Shared, key: SessionKey) {
    shared
        .publish_unrecorded(gargouille_store::Entity::Snapshot, key.0.to_string())
        .await;
}

/// Session `key`'s worktree; `None` without one, or when it cannot be read, logged.
async fn worktree_of(shared: &Shared, key: SessionKey) -> Option<Worktree> {
    shared
        .store(move |store| store.read(|r| r.session_worktree(key)))
        .await
        .unwrap_or_else(|error| {
            tracing::warn!(%key, "cannot read the session's worktree: {error}");
            None
        })
}

/// Session `key`'s worktree: [`Error::NoWorktree`] without one.
async fn required(shared: &Shared, key: SessionKey) -> Result<Worktree> {
    shared
        .store(move |store| store.read(|r| r.session_worktree(key)))
        .await?
        .ok_or(Error::NoWorktree(key))
}

/// What deleting session `key` would lose of its worktree, its lock held: `None` without a
/// worktree Gargouille created (the clone itself stays), one already gone, or nothing to lose.
async fn unsaved_work(shared: &Shared, key: SessionKey) -> Result<Option<UnsavedWork>> {
    let lock = shared.workspaces.lock(key);
    let _held = lock.lock().await;
    let Some(worktree) = shared
        .store(move |store| store.read(|r| r.session_worktree(key)))
        .await?
    else {
        return Ok(None);
    };
    if !worktree.created || !worktree.path.exists() {
        return Ok(None);
    }
    let known = [snapshot::base_ref(key), snapshot::pushed_ref(key)];
    let work = repo::unsaved(&shared.git.git, &worktree.path, &known).await?;
    if work.is_empty() {
        return Ok(None);
    }
    // The branch it is on now: the agent may have made another, or left it on none.
    let branch = repo::current_branch(&shared.git.git, &worktree.path).await?;
    Ok(Some(UnsavedWork { branch, ..work }))
}

impl Engine {
    /// The default branch of the repository `session` works on, as the source has it (`main`),
    /// asked with the connection's read token. [`Error::NoWorktree`] for a session not working in
    /// git.
    pub fn default_branch(&self, session: SessionKey) -> Handle<String> {
        self.spawn(move |shared| {
            Box::pin(async move {
                let worktree = required(&shared, session).await?;
                let forge = git::forge(&shared, &worktree.connection, &worktree.repository, TokenUse::Read).await?;
                let branch =
                    repo::default_branch(&shared.git.git, &worktree.path, &forge.url, forge.credentials.as_ref())
                        .await?;
                Ok(branch.strip_prefix("refs/heads/").unwrap_or(&branch).to_owned())
            })
        })
    }

    /// What deleting `session` would lose of the worktree Gargouille created for it, to warn
    /// first: changes not committed, untracked files (ignored ones not), commits since it
    /// started that were never pushed (to a branch the clone tracks, or by Gargouille). `None`
    /// when nothing would be: no worktree, the clone itself (it stays), or all saved.
    pub fn unsaved_work(&self, session: SessionKey) -> Handle<Option<UnsavedWork>> {
        self.spawn(move |shared| Box::pin(async move { unsaved_work(&shared, session).await }))
    }

    /// Where `session` works in git; `None` when it was started without a worktree.
    pub fn worktree(&self, session: SessionKey) -> Handle<Option<Worktree>> {
        self.spawn(move |shared| {
            Box::pin(async move {
                shared
                    .store(move |store| store.read(|r| r.session_worktree(session)))
                    .await
            })
        })
    }

    /// `session`'s snapshots, one per turn that changed its worktree (and per batch of background
    /// work that ended while it was idle, ACP v2), in order; once the last turn's end is done.
    /// Each new one is published as a [`Changed::Snapshot`](crate::Changed::Snapshot) before it
    /// can be read. [`Error::NoWorktree`] for a session not working in git.
    pub fn snapshots(&self, session: SessionKey) -> Handle<Vec<Snapshot>> {
        self.spawn(move |shared| {
            Box::pin(async move {
                let lock = shared.workspaces.lock(session);
                let _held = lock.lock().await;
                let worktree = required(&shared, session).await?;
                snapshot::list(&shared.git.git, &worktree.path, session).await
            })
        })
    }

    /// Snapshots `session`'s worktree now, as at the end of a turn (published the same way):
    /// `None` when nothing changed since the last snapshot.
    pub fn snapshot(&self, session: SessionKey) -> Handle<Option<Snapshot>> {
        self.spawn(move |shared| {
            Box::pin(async move {
                let lock = shared.workspaces.lock(session);
                let _held = lock.lock().await;
                let worktree = required(&shared, session).await?;
                snapshot_locked(&shared, session, &worktree).await
            })
        })
    }

    /// The changes of `session`'s worktree from `from` to `to`, as a patch (32 MiB at most):
    /// between two snapshots, since the last one ([`SnapshotPoint::Now`]), from where the session
    /// started ([`SnapshotPoint::Base`]: its worktree's `HEAD` then, commits made since included).
    pub fn snapshot_diff(&self, session: SessionKey, from: SnapshotPoint, to: SnapshotPoint) -> Handle<String> {
        self.spawn(move |shared| {
            Box::pin(async move {
                let lock = shared.workspaces.lock(session);
                let _held = lock.lock().await;
                let worktree = required(&shared, session).await?;
                snapshot::diff(&shared.git.git, &worktree.path, session, from, to).await
            })
        })
    }
}
