//! A session's turns in its workspace: what a turn's end needs, kept from its start; the end of a
//! turn, or of a follow-up of the agent's own, done in the background under the session's lock;
//! what the agent tells of its background work, followed to snapshot it when it ends.

use std::sync::{Arc, Weak};

use gargouille_model::agent::{SessionKey, Update, Worktree};

use super::links::{Worked, offer_stored, offer_unread, worked};
use super::{background, snapshot_locked, worktree_of};
use crate::Shared;
use crate::git::snapshot;

/// What a turn's end needs: the session's worktree when it started, if it had one.
pub(crate) struct Turn {
    worktree: Option<Worktree>,
    /// Counted as running for background snapshots until its end, or until dropped.
    turning: background::Turning,
}

/// Session `key` starts a turn: once the previous turn's end is done, what its end needs.
pub(crate) async fn turn_starts(shared: &Shared, key: SessionKey) -> Turn {
    // A background snapshot waiting is cancelled: the turn's end snapshots the worktree. First,
    // so that this returning or not (dropped meanwhile), the turn stops counting once it goes.
    let turning = shared.workspaces.background.turn_starts(key);
    let lock = shared.workspaces.lock(key);
    let _held = lock.lock().await;
    let worktree = match shared.store(move |store| store.read(|r| r.session_worktree(key))).await {
        Ok(worktree) => worktree,
        Err(error) => {
            tracing::warn!(%key, "cannot read the session's worktree: {error}");
            None
        }
    };
    if let Some(worktree) = &worktree
        && let Err(error) = snapshot::mark_base(&shared.git.git, &worktree.path, key).await
    {
        // Marked when it started; but for a start that could not.
        tracing::warn!(%key, "cannot mark where the session starts: {error}");
    }
    Turn { worktree, turning }
}

/// Session `key`'s follow-up ended (what it told written): the items it worked
/// on offered for linking, as at a turn's end ([`turn_ended`]): in the background, this
/// returning once it holds the session's lock. Nothing for a session deleted meanwhile.
pub(crate) async fn follow_up_ended(shared: &Arc<Shared>, key: SessionKey) {
    match shared.store(move |store| store.read(|r| r.session(key))).await {
        Ok(Some(_)) => {}
        Ok(None) => return,
        Err(error) => {
            tracing::warn!(%key, "cannot read the session: {error}");
            return;
        }
    }
    let worked = worked(shared, key).await;
    let held = shared.workspaces.lock(key).lock_owned().await;
    let shared = Arc::clone(shared);
    tokio::spawn(async move {
        let unread = offer_stored(&shared, key, &worked).await;
        drop(held);
        offer_unread(&shared, key, unread).await;
    });
}

/// Session `key`'s turn ended (its agent idle; what it told written): the items it `worked` on
/// ([`worked`]) offered for linking, its worktree snapshotted. Done in the background,
/// before anything else of the session's git work: this returns once it holds the session's lock.
pub(crate) async fn turn_ended(shared: &Arc<Shared>, key: SessionKey, turn: Turn, worked: Worked) {
    // Background work ending from now on is snapshotted after this one.
    turn.turning.end();
    let held = shared.workspaces.lock(key).lock_owned().await;
    let shared = Arc::clone(shared);
    tokio::spawn(async move {
        #[cfg(test)]
        let _ = shared.workspaces.ends.read().await;
        // First: a snapshot may take long.
        let unread = offer_stored(&shared, key, &worked).await;
        // Still its worktree: a session deleted meanwhile is left alone (its clone too).
        let worktree = match &turn.worktree {
            Some(worktree) => worktree_of(&shared, key).await.filter(|stored| stored == worktree),
            None => None,
        };
        if let Some(worktree) = &worktree {
            // Background work ending while idle is snapshotted the same way ([`Watcher`]).
            if let Err(error) = snapshot_locked(&shared, key, worktree).await {
                tracing::warn!(%key, "cannot snapshot the worktree: {error}");
            }
        }
        drop(held);
        offer_unread(&shared, key, unread).await;
    });
}

/// What the agent of a session working in a worktree tells about it, followed so that its
/// background work ending while idle is snapshotted (ACP v2), as at a turn's end: kept by the
/// agent's publisher, from when it is attached until it ends (dropped: what it listed is not known
/// any more).
pub(crate) struct Watcher {
    shared: Weak<Shared>,
    key: SessionKey,
    epoch: u64,
}

impl Watcher {
    /// Session `key`, working in a worktree, has a new agent: followed.
    pub(crate) fn new(shared: &Arc<Shared>, key: SessionKey) -> Self {
        Self {
            shared: Arc::downgrade(shared),
            key,
            epoch: shared.workspaces.background.attached(key),
        }
    }

    /// The agent told `update` about the session, in order: the first ending of a batch starts
    /// its snapshot, after a while ([`background::DEBOUNCE`]).
    /// What cannot matter (most of what an agent streams) is let through first, without a look
    /// at the sessions followed.
    pub(crate) fn observed(&self, update: &Update) {
        if !background::concerns(update) {
            return;
        }
        let Some(shared) = self.shared.upgrade() else {
            return;
        };
        let Some(batch) = shared.workspaces.background.observed(self.key, self.epoch, update) else {
            return;
        };
        match tokio::runtime::Handle::try_current() {
            Ok(runtime) => {
                runtime.spawn(background_ended(shared, self.key, batch));
            }
            // No runtime (the engine stopping): the batch is dropped.
            Err(_) => {
                shared.workspaces.background.due(self.key, batch.number());
            }
        }
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        if let Some(shared) = self.shared.upgrade() {
            shared.workspaces.background.detached(self.key, self.epoch);
        }
    }
}

/// Batch `batch` of background work ended in session `key`: after a while, its worktree
/// snapshotted under its lock, unless a turn started meanwhile (its end snapshots it), the agent
/// works (when it tells idle), or the session was deleted: cancelled, it returns at once.
async fn background_ended(shared: Arc<Shared>, key: SessionKey, mut batch: background::Batch) {
    let shared = &shared;
    if !shared.workspaces.background.debounce(&mut batch).await {
        return;
    }
    // Its lock looked up while the batch waits: a session deleted meanwhile gets none again.
    let Some(lock) = shared
        .workspaces
        .background
        .waiting(key, batch.number(), || shared.workspaces.lock(key))
    else {
        return;
    };
    let _held = lock.lock().await;
    if !shared.workspaces.background.due(key, batch.number()) {
        return;
    }
    let Some(worktree) = worktree_of(shared, key).await else {
        return;
    };
    shared.workspaces.background.attempt();
    if let Err(error) = snapshot_locked(shared, key, &worktree).await {
        tracing::warn!(%key, "cannot snapshot the worktree after background work: {error}");
    }
}
