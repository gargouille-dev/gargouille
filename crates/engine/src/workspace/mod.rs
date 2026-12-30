//! Where a session works, and the life of that place: the only way `agents` reaches it.
//!
//! A [`Workspace`] is a folder of the user's, a folder made for the session, a worktree of a
//! clone, or a repository in a sandbox of its own. It is prepared before the session's agent starts ([`Workspace::prepare`]), discarded
//! when it does not start, stored with the session, and removed with it, but for what is the
//! user's.
//!
//! One working in git is snapshotted at the end of each turn, and when its background work ends
//! while idle (each snapshot published as a [`Changed::Snapshot`](crate::Changed::Snapshot)), and
//! pushed on the user's click. What a session's agent worked on is offered for linking, in git or
//! not.
//!
//! - `checkout`: a session's git, on this machine or in a sandbox: snapshotted, compared, pushed
//!   from, the same way for what follows;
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
mod checkout;
mod links;
mod push;
mod turns;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use gargouille_model::Timestamp;
use gargouille_model::agent::{SessionKey, Snapshot, SnapshotPoint, UnsavedWork, Workplace, Worktree};
use gargouille_sandbox::{Sandbox, SandboxSpec};
use gargouille_source::TokenUse;

use self::checkout::Checkout;
pub(crate) use self::links::worked;
pub(crate) use self::turns::{Watcher, follow_up_ended, turn_ended, turn_starts};
use crate::git::sandboxed::Sandboxed;
use crate::git::{self, repo, snapshot};
use crate::{Engine, Error, Handle, Result, Shared};

/// The sessions' work in their workspaces: a lock per session, and the background work followed.
#[derive(Default)]
pub(crate) struct Workspaces {
    /// One work at a time per session.
    locks: Mutex<HashMap<SessionKey, Arc<tokio::sync::Mutex<()>>>>,
    /// The sandboxes of the sessions started by this run (#1174: those of another found again).
    sandboxed: Mutex<HashMap<SessionKey, Sandboxed>>,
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

    /// `session` works in `sandboxed`.
    fn keep(&self, session: SessionKey, sandboxed: Sandboxed) {
        let mut kept = self.sandboxed.lock().unwrap_or_else(PoisonError::into_inner);
        kept.insert(session, sandboxed);
    }

    /// Where `session` works, when it is a sandbox this run knows.
    pub(crate) fn sandboxed(&self, session: SessionKey) -> Option<Sandboxed> {
        let sandboxed = self.sandboxed.lock().unwrap_or_else(PoisonError::into_inner);
        sandboxed.get(&session).cloned()
    }

    fn forget(&self, session: SessionKey) {
        self.sandboxed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&session);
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
    /// A clone, or a worktree of it: it goes when Gargouille created it, never the clone. One in a
    /// sandbox goes with it.
    Git(Box<Checkout>),
}

impl Workspace {
    /// Where a new session works, as `workplace` asks: made now when it has to be. Nothing is
    /// stored yet; a start that fails [`discard`](Self::discard)s it.
    pub(crate) async fn prepare(shared: &Shared, workplace: &Workplace) -> Result<Self> {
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
                let checkout = if shared.host.capabilities().folders {
                    Checkout::here(git::prepare(shared, &absolute(clone)?, request).await?)
                } else {
                    Checkout::in_new_sandbox(shared, request).await?
                };
                Self {
                    folder: checkout.worktree().path.clone(),
                    kind: Kind::Git(Box::new(checkout)),
                }
            }
        })
    }

    /// Stored session `key`'s, in `folder`. What cannot be read is told as the user's own folder:
    /// it stays.
    pub(crate) async fn stored(shared: &Shared, key: SessionKey, folder: PathBuf) -> Self {
        let read = shared
            .store(move |store| store.read(|r| Ok((r.session_worktree(key)?, r.session_owns_folder(key)?))))
            .await;
        let kind = match read {
            Ok((Some(worktree), _)) => Kind::Git(Box::new(Checkout::stored(shared, key, worktree))),
            Ok((None, true)) => Kind::Made,
            Ok((None, false)) => Kind::Theirs,
            Err(error) => {
                tracing::warn!(%key, "cannot read where the session works, it stays: {error}");
                Kind::Theirs
            }
        };
        Self { folder, kind }
    }

    /// Its folder, absolute, in the sandbox its agent runs in: the agent's working directory.
    pub(crate) fn folder(&self) -> &Path {
        &self.folder
    }

    /// Where its agent runs: the sandbox it is in, or its folder as one of this machine.
    pub(crate) async fn sandbox(&self, shared: &Shared) -> Result<Arc<dyn Sandbox>> {
        if let Kind::Git(checkout) = &self.kind
            && let Some(sandboxed) = checkout.sandboxed()?
        {
            return Ok(Arc::clone(sandboxed.sandbox()));
        }
        let spec = SandboxSpec::in_folder(self.folder.clone());
        Ok(shared.host.create(&spec).await?)
    }

    /// Stores it as session `key`'s, in the write that creates the session.
    pub(crate) fn store(&self, w: &mut gargouille_store::Writer<'_>, key: SessionKey) -> gargouille_store::Result<()> {
        match &self.kind {
            Kind::Theirs => Ok(()),
            Kind::Made => w.set_session_owns_folder(key),
            Kind::Git(checkout) => w.set_session_worktree(key, checkout.worktree()),
        }
    }

    /// Session `key` started here: in git, where it starts is marked, the base of its snapshots.
    pub(crate) async fn started(&self, shared: &Shared, key: SessionKey) {
        let Kind::Git(checkout) = &self.kind else { return };
        if let Ok(Some(sandboxed)) = checkout.sandboxed() {
            shared.workspaces.keep(key, sandboxed.clone());
        }
        let lock = shared.workspaces.lock(key);
        let _held = lock.lock().await;
        if let Err(error) = checkout.mark_base(shared, key).await {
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
            Kind::Git(checkout) => checkout.discard(shared).await,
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
            Kind::Git(checkout) => {
                let clone = &checkout.worktree().clone;
                if let Err(error) = repo::delete_refs(&shared.git.git, clone, &snapshot::prefix(key)).await {
                    tracing::warn!(%key, "cannot delete the session's snapshots: {error}");
                }
                checkout.discard(shared).await;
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

/// Snapshots `checkout`, session `key`'s, its lock held: one written is published
/// ([`Changed::Snapshot`](crate::Changed::Snapshot)), before its lock goes (whoever reads the
/// snapshots after the change reads it).
async fn snapshot_locked(shared: &Shared, key: SessionKey, checkout: &Checkout) -> Result<Option<Snapshot>> {
    let taken = checkout.snapshot(shared, key).await?;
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

/// Where session `key` works in git; `None` when it does not, or when it cannot be read, logged.
async fn checkout_of(shared: &Shared, key: SessionKey) -> Option<Checkout> {
    stored_checkout(shared, key).await.unwrap_or_else(|error| {
        tracing::warn!(%key, "cannot read the session's worktree: {error}");
        None
    })
}

/// Where session `key` works in git: [`Error::NoWorktree`] when it does not.
async fn required(shared: &Shared, key: SessionKey) -> Result<Checkout> {
    stored_checkout(shared, key).await?.ok_or(Error::NoWorktree(key))
}

async fn stored_checkout(shared: &Shared, key: SessionKey) -> Result<Option<Checkout>> {
    let worktree = shared
        .store(move |store| store.read(|r| r.session_worktree(key)))
        .await?;
    Ok(worktree.map(|worktree| Checkout::stored(shared, key, worktree)))
}

/// What deleting session `key` would lose of what it works on in git, its lock held.
async fn unsaved_work(shared: &Shared, key: SessionKey) -> Result<Option<UnsavedWork>> {
    let lock = shared.workspaces.lock(key);
    let _held = lock.lock().await;
    match stored_checkout(shared, key).await? {
        Some(checkout) => checkout.unsaved(shared, key).await,
        None => Ok(None),
    }
}

impl Engine {
    /// The default branch of the repository `session` works on, as the source has it (`main`),
    /// asked with the connection's read token. [`Error::NoWorktree`] for a session not working in
    /// git.
    pub fn default_branch(&self, session: SessionKey) -> Handle<String> {
        self.spawn(move |shared| {
            Box::pin(async move {
                let checkout = required(&shared, session).await?;
                let Worktree {
                    connection, repository, ..
                } = checkout.worktree();
                let forge = git::forge(&shared, connection, repository, TokenUse::Read).await?;
                let (dir, credentials) = (checkout.repository(), forge.credentials.as_ref());
                let branch = repo::default_branch(&shared.git.git, dir, &forge.url, credentials).await?;
                Ok(branch.strip_prefix("refs/heads/").unwrap_or(&branch).to_owned())
            })
        })
    }

    /// What deleting `session` would lose of the worktree Gargouille created for it, to warn
    /// first: changes not committed, untracked files (ignored ones not), commits since it
    /// started that were never pushed (to a branch the clone tracks, or by Gargouille). `None`
    /// when nothing would be: no worktree, the clone itself (it stays), or all saved. Of a sandbox,
    /// it is known while it runs: [`Error::SandboxAway`] otherwise.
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
                let checkout = required(&shared, session).await?;
                snapshot::list(&shared.git.git, checkout.repository(), session).await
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
                let checkout = required(&shared, session).await?;
                snapshot_locked(&shared, session, &checkout).await
            })
        })
    }

    /// The changes of `session`'s worktree from `from` to `to`, as a patch (32 MiB at most):
    /// between two snapshots, since the last one ([`SnapshotPoint::Now`]), from where the session
    /// started ([`SnapshotPoint::Base`]: its worktree's `HEAD` then, commits made since included).
    /// [`Error::SandboxAway`] for [`SnapshotPoint::Now`] in a sandbox that does not run.
    pub fn snapshot_diff(&self, session: SessionKey, from: SnapshotPoint, to: SnapshotPoint) -> Handle<String> {
        self.spawn(move |shared| {
            Box::pin(async move {
                let lock = shared.workspaces.lock(session);
                let _held = lock.lock().await;
                let checkout = required(&shared, session).await?;
                checkout.diff(&shared, session, from, to).await
            })
        })
    }
}
