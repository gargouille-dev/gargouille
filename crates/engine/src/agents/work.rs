//! When a session's agent worked, whoever asked it to. A turn of Gargouille's ends when its
//! prompt is answered ([`super::accepted`]). An agent may also work on its own (ACP v2): it wakes
//! when its background work ends (the checks it waited for passed, say) and goes on, no prompt
//! sent: a follow-up. What it does then counts as much as in a turn: once it ends, what it worked
//! on is offered for linking ([`crate::workspace::follow_up_ended`]) and the session's items and those
//! the agent named are read again ([`crate::items::work_ended`]), as at a turn's end. (The worktree's snapshots
//! follow the background work itself: `workspace::background`.)
//!
//! A follow-up starts when the agent tells it works while no prompt waits for its answer, and
//! ends when it tells it no longer does, or goes away meanwhile (it crashed, its session was
//! closed). Idle told again ends nothing more. A prompt sent during one ends it there: the rest
//! of the work is that turn's. Only the agent's own session counts, never its sub-agents'.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use gargouille_model::agent::{SessionKey, SessionState, Update};
use tokio::task::JoinHandle;

use crate::Shared;

/// What one agent's session does, from when its agent is attached: shared by its publisher
/// ([`Follower`]) and the prompts sent to it.
pub(super) struct Work {
    shared: Weak<Shared>,
    key: SessionKey,
    now: Mutex<Now>,
}

#[derive(Default)]
struct Now {
    /// The prompts waiting for their answer.
    prompts: usize,
    /// The agent last told it works (or waits for the user, working).
    working: bool,
    /// A follow-up runs.
    follow_up: bool,
    /// The last follow-up's end, done once it holds the session's git lock.
    ending: Option<JoinHandle<()>>,
}

impl Work {
    pub(super) fn new(shared: &Arc<Shared>, key: SessionKey) -> Arc<Self> {
        Arc::new(Self {
            shared: Arc::downgrade(shared),
            key,
            now: Mutex::default(),
        })
    }

    fn lock(&self) -> MutexGuard<'_, Now> {
        self.now.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The agent told `state` of its own session, in order.
    fn told(&self, state: &SessionState) {
        let mut now = self.lock();
        let working = matches!(state, SessionState::Running | SessionState::RequiresAction);
        if std::mem::replace(&mut now.working, working) == working {
            return;
        }
        if !working {
            self.end(&mut now);
        } else if now.prompts == 0 {
            now.follow_up = true;
        }
    }

    /// The follow-up running, if one is, ends: the rest in the background, after the one before.
    fn end(&self, now: &mut Now) {
        if !std::mem::take(&mut now.follow_up) {
            return;
        }
        if let (Some(shared), Ok(runtime)) = (self.shared.upgrade(), tokio::runtime::Handle::try_current()) {
            let (key, previous) = (self.key, now.ending.take());
            now.ending = Some(runtime.spawn(async move {
                if let Some(previous) = previous {
                    let _ = previous.await;
                }
                // What it told, written: read for what it worked on.
                shared.transcripts.flush().await;
                crate::workspace::follow_up_ended(&shared, key).await;
                crate::items::work_ended(&shared, key).await;
            }));
        }
    }

    /// A prompt is about to be sent: the agent's work is its turn's until the guard returned is
    /// dropped (answered, failed, or given up). Resolves once the end of the follow-up before it,
    /// if any, comes first in the session's git work.
    pub(super) async fn prompted(self: &Arc<Self>) -> Prompted {
        let (guard, ending) = {
            let mut now = self.lock();
            now.prompts += 1;
            self.end(&mut now);
            (Prompted(Arc::clone(self)), now.ending.take())
        };
        if let Some(ending) = ending {
            let _ = ending.await;
        }
        guard
    }

    /// Whether a follow-up runs.
    #[cfg(test)]
    pub(super) fn follows_up(&self) -> bool {
        self.lock().follow_up
    }
}

/// A prompt waiting for its answer, until dropped.
pub(super) struct Prompted(Arc<Work>);

impl Drop for Prompted {
    fn drop(&mut self) {
        let mut now = self.0.lock();
        now.prompts -= 1;
        // It went on at once, before this was dropped: a follow-up.
        if now.prompts == 0 && now.working {
            now.follow_up = true;
        }
    }
}

/// What an agent tells of its own session, followed: kept by its publisher until the agent ends.
pub(super) struct Follower(Arc<Work>);

impl Follower {
    pub(super) fn new(work: Arc<Work>) -> Self {
        Self(work)
    }

    /// The agent told `update` of its own session, in order.
    pub(super) fn observed(&self, update: &Update) {
        if let Update::State(state) = update {
            self.0.told(state);
        }
    }
}

impl Drop for Follower {
    /// The agent is gone: whatever it was doing ended.
    fn drop(&mut self) {
        let mut now = self.0.lock();
        now.working = false;
        self.0.end(&mut now);
    }
}
