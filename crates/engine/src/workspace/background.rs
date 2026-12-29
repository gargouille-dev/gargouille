//! Snapshots when background work ends (ACP v2): a session working in a worktree whose agent
//! reports its background work is snapshotted, while idle, once an item of its list ends (a tool
//! call's final status, a terminal's exit status, a child told idle, an item leaving the list,
//! the list emptying), as at a turn's end. A tool call or terminal that told its ending, leaving
//! the list later, ends nothing more; a child may run again, its next idle ends it again.
//!
//! What its agent tells about the session ([`Background::observed`], from the engine's `Publish`,
//! in order) is followed per session: its latest list, whether a turn of Gargouille's runs, and
//! whether the agent says it works (a follow-up of its own). An ending while a turn of
//! Gargouille's runs is left to the turn's end; one while the agent works, to when it tells idle.
//! Otherwise it starts a batch, which the endings that follow join: one snapshot per batch,
//! [`DEBOUNCE`] after its first ending, under the session's git lock (never with a turn's end or
//! the next turn). A turn starting cancels the batch: its end snapshots the worktree. Nothing for
//! an agent that never listed its work, nor while its list is not known (left out after being
//! reported): what ends then cannot be told apart.
//!
//! Only the sessions working in a worktree are followed, from when their agent is attached
//! ([`Background::attached`]: its connection's epoch, so a former agent's events are ignored)
//! until it ends ([`Background::detached`]) and its batch is done, or the session is deleted.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use gargouille_model::agent::{
    BackgroundWork, Patch, SessionId, SessionKey, SessionState, SubagentState, ToolStatus, Update,
};
use tokio::sync::oneshot;

/// How long a batch waits after its first ending before its snapshot: endings close together
/// give one, and a chatty agent at most one per session this often.
pub(crate) const DEBOUNCE: Duration = Duration::from_millis(500);

/// Whether `update` may matter to [`Background::observed`]: its list, its state, an item's ending.
/// The rest (most of what an agent streams) is let through without a look at the sessions.
pub(crate) fn concerns(update: &Update) -> bool {
    match update {
        Update::Background(_) | Update::State(_) => true,
        Update::ToolCall(call) => call.status.is_some_and(ToolStatus::is_final),
        Update::Terminal(terminal) => matches!(terminal.exit, Patch::Set(_)),
        Update::Subagent(child) => matches!(child.state, Patch::Set(SubagentState::Idle { .. })),
        _ => false,
    }
}

/// The sessions followed.
#[derive(Default)]
pub(crate) struct Background {
    sessions: Mutex<HashMap<SessionKey, Watch>>,
    /// Numbers connections' epochs and batches.
    next: AtomicU64,
    /// Tests hold the batches until they release them, instead of [`DEBOUNCE`].
    #[cfg(test)]
    held: tokio::sync::watch::Sender<bool>,
    /// How many snapshots the batches attempted.
    attempts: std::sync::atomic::AtomicUsize,
    /// How many times [`Background::sessions`] was locked.
    #[cfg(test)]
    locks: std::sync::atomic::AtomicUsize,
}

/// One session, as its agent told.
struct Watch {
    /// The entry's own number (its first connection's epoch): a task of a session deleted, whose
    /// key is reused, is told apart.
    incarnation: u64,
    /// Its latest agent's connection, even once it ended: a turn of a former one is told apart.
    connection: u64,
    /// Its agent's connection; `None` once it ended.
    epoch: Option<u64>,
    /// Its latest list; `None`: never reported, or not known.
    listed: Option<Listed>,
    /// Gargouille's turns running (a turn's end snapshots the worktree), of `connection`.
    turns: u32,
    /// The agent says it works (`running`, `requires_action`) outside Gargouille's turns.
    busy: bool,
    /// Something ended while the agent worked: a batch when it tells idle.
    deferred: bool,
    /// The batch waiting.
    pending: Option<Pending>,
    /// Batches whose task has not returned yet.
    tasks: u32,
}

/// A batch waiting: dropped (cancelled, taken, or its session forgotten), its task wakes.
struct Pending {
    number: u64,
    _cancel: oneshot::Sender<()>,
}

/// A session's list, by kind: looked up by borrowed ids. The tool calls and terminals that ended
/// while listed are kept apart, until a list without them comes: their leaving ends nothing more.
#[derive(Default)]
struct Listed {
    tool_calls: HashSet<String>,
    terminals: HashSet<String>,
    subagents: HashSet<SessionId>,
    others: HashSet<BackgroundWork>,
    /// Tool calls listed that told their final status.
    ended_tool_calls: HashSet<String>,
    /// Terminals listed that told their exit status.
    ended_terminals: HashSet<String>,
}

impl Listed {
    fn new(items: &[BackgroundWork]) -> Self {
        let mut listed = Self::default();
        for item in items {
            match item {
                BackgroundWork::ToolCall(id) => listed.tool_calls.insert(id.clone()),
                BackgroundWork::Terminal(id) => listed.terminals.insert(id.clone()),
                BackgroundWork::Subagent(child) => listed.subagents.insert(child.clone()),
                other @ BackgroundWork::Other { .. } => listed.others.insert(other.clone()),
            };
        }
        listed
    }

    /// Replaced by `now`: whether an item left, but for those that already ended (kept while
    /// still listed).
    fn replaced(&mut self, mut now: Self) -> bool {
        let left = self
            .tool_calls
            .iter()
            .any(|id| !now.tool_calls.contains(id) && !self.ended_tool_calls.contains(id))
            || self
                .terminals
                .iter()
                .any(|id| !now.terminals.contains(id) && !self.ended_terminals.contains(id))
            || self.subagents.iter().any(|child| !now.subagents.contains(child))
            || self.others.iter().any(|other| !now.others.contains(other));
        let (calls, terminals) = (&now.tool_calls, &now.terminals);
        now.ended_tool_calls = std::mem::take(&mut self.ended_tool_calls);
        now.ended_tool_calls.retain(|id| calls.contains(id));
        now.ended_terminals = std::mem::take(&mut self.ended_terminals);
        now.ended_terminals.retain(|id| terminals.contains(id));
        *self = now;
        left
    }

    /// Tool call `id` told its final status: whether it ends a listed item, the first time.
    fn tool_call_ended(&mut self, id: &str) -> bool {
        self.tool_calls.contains(id) && !self.ended_tool_calls.contains(id) && self.ended_tool_calls.insert(id.into())
    }

    /// Terminal `id` told its exit status: whether it ends a listed item, the first time.
    fn terminal_ended(&mut self, id: &str) -> bool {
        self.terminals.contains(id) && !self.ended_terminals.contains(id) && self.ended_terminals.insert(id.into())
    }
}

impl Watch {
    fn new(epoch: u64) -> Self {
        Self {
            incarnation: epoch,
            connection: epoch,
            epoch: None,
            listed: None,
            turns: 0,
            busy: false,
            deferred: false,
            pending: None,
            tasks: 0,
        }
    }

    /// Nothing more to follow: its agent ended, no turn, no batch.
    fn done(&self) -> bool {
        self.epoch.is_none() && self.turns == 0 && self.pending.is_none() && self.tasks == 0
    }
}

/// A batch started: its number, and its task's part (told done when dropped, however it returns
/// or if it never runs).
pub(crate) struct Batch {
    number: u64,
    /// Wakes once the batch is cancelled (or taken).
    cancelled: oneshot::Receiver<()>,
    _task: BatchTask,
}

impl Batch {
    /// Its number.
    pub(crate) fn number(&self) -> u64 {
        self.number
    }
}

/// A batch's task, counted in its session's until dropped.
struct BatchTask {
    background: Arc<Background>,
    key: SessionKey,
    incarnation: u64,
}

impl Drop for BatchTask {
    fn drop(&mut self) {
        self.background.task_done(self.key, self.incarnation);
    }
}

/// A turn of Gargouille's running, counted in its session's until dropped (ended, cancelled, or
/// panicking alike).
pub(crate) struct Turning {
    background: Arc<Background>,
    key: SessionKey,
    /// The connection it was counted for; `None`: not counted (the session not followed).
    connection: Option<u64>,
}

impl Turning {
    /// The turn ended (its end's snapshot to come, under the lock).
    pub(crate) fn end(self) {
        drop(self);
    }
}

impl Drop for Turning {
    fn drop(&mut self) {
        if let Some(connection) = self.connection {
            self.background.turn_ended(self.key, connection);
        }
    }
}

impl Background {
    fn lock(&self) -> MutexGuard<'_, HashMap<SessionKey, Watch>> {
        #[cfg(test)]
        self.locks.fetch_add(1, Ordering::Relaxed);
        self.sessions.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Session `key`, working in a worktree, has a new agent: followed from now on, nothing known
    /// of its list, no turn of a former agent counted. Its connection's epoch.
    pub(crate) fn attached(&self, key: SessionKey) -> u64 {
        let epoch = self.next.fetch_add(1, Ordering::Relaxed);
        let mut sessions = self.lock();
        let watch = sessions.entry(key).or_insert_with(|| Watch::new(epoch));
        watch.epoch = Some(epoch);
        watch.connection = epoch;
        watch.listed = None;
        watch.turns = 0;
        watch.busy = false;
        watch.deferred = false;
        epoch
    }

    /// Session `key`'s agent of `epoch` ended: what it listed is not known any more. Forgotten
    /// once its batch is done.
    pub(crate) fn detached(&self, key: SessionKey, epoch: u64) {
        let mut sessions = self.lock();
        let Some(watch) = sessions.get_mut(&key) else {
            return;
        };
        if watch.epoch != Some(epoch) {
            return;
        }
        watch.epoch = None;
        watch.listed = None;
        watch.busy = false;
        watch.deferred = false;
        if watch.done() {
            sessions.remove(&key);
        }
    }

    /// Session `key` was deleted: forgotten, its batch cancelled (its task wakes and returns).
    pub(crate) fn forget(&self, key: SessionKey) {
        self.lock().remove(&key);
    }

    /// Its agent of `epoch` told `update` about session `key`, in order: the batch to start, when
    /// it is the first ending of one. What cannot matter ([`concerns`]) is not looked at.
    pub(crate) fn observed(self: &Arc<Self>, key: SessionKey, epoch: u64, update: &Update) -> Option<Batch> {
        if !concerns(update) {
            return None;
        }
        let mut sessions = self.lock();
        let watch = sessions.get_mut(&key).filter(|watch| watch.epoch == Some(epoch))?;
        let ended = match update {
            Update::Background(listed) => {
                let now = listed.as_deref().map(Listed::new);
                match (&mut watch.listed, now) {
                    // An item leaving the list ended (the list emptying too).
                    (Some(before), Some(now)) => before.replaced(now),
                    (_, now) => {
                        watch.listed = now;
                        false
                    }
                }
            }
            Update::ToolCall(call) => watch
                .listed
                .as_mut()
                .is_some_and(|listed| listed.tool_call_ended(&call.id)),
            Update::Terminal(terminal) => watch
                .listed
                .as_mut()
                .is_some_and(|listed| listed.terminal_ended(&terminal.id)),
            // A child may run again: its ending stays one each time.
            Update::Subagent(child) => watch
                .listed
                .as_ref()
                .is_some_and(|listed| listed.subagents.contains(&child.child)),
            Update::State(state) => {
                watch.busy = matches!(state, SessionState::Running | SessionState::RequiresAction);
                !watch.busy && std::mem::take(&mut watch.deferred)
            }
            _ => false,
        };
        if !ended || watch.turns > 0 {
            return None;
        }
        if watch.busy {
            watch.deferred = true;
            return None;
        }
        if watch.pending.is_some() {
            return None;
        }
        let number = self.next.fetch_add(1, Ordering::Relaxed);
        let (cancel, cancelled) = oneshot::channel();
        watch.pending = Some(Pending {
            number,
            _cancel: cancel,
        });
        watch.tasks += 1;
        Some(Batch {
            number,
            cancelled,
            _task: BatchTask {
                background: Arc::clone(self),
                key,
                incarnation: watch.incarnation,
            },
        })
    }

    /// A task of session `key`'s batches returned (or never ran), of its `incarnation`.
    fn task_done(&self, key: SessionKey, incarnation: u64) {
        let mut sessions = self.lock();
        if let Some(watch) = sessions.get_mut(&key).filter(|watch| watch.incarnation == incarnation) {
            watch.tasks = watch.tasks.saturating_sub(1);
            if watch.done() {
                sessions.remove(&key);
            }
        }
    }

    /// A turn of Gargouille's starts in session `key`: its batch cancelled (the turn's end
    /// snapshots the worktree). Counted until the guard returned is dropped.
    pub(crate) fn turn_starts(self: &Arc<Self>, key: SessionKey) -> Turning {
        let connection = self.lock().get_mut(&key).map(|watch| {
            watch.turns += 1;
            watch.pending = None;
            watch.deferred = false;
            watch.connection
        });
        Turning {
            background: Arc::clone(self),
            key,
            connection,
        }
    }

    /// A turn counted for `connection` ended.
    fn turn_ended(&self, key: SessionKey, connection: u64) {
        let mut sessions = self.lock();
        if let Some(watch) = sessions.get_mut(&key).filter(|watch| watch.connection == connection) {
            watch.turns = watch.turns.saturating_sub(1);
            if watch.done() {
                sessions.remove(&key);
            }
        }
    }

    /// Whether batch `batch` of session `key` still waits; then `then` (taking the session's git
    /// lock, say) while that holds.
    pub(crate) fn waiting<T>(&self, key: SessionKey, batch: u64, then: impl FnOnce() -> T) -> Option<T> {
        let sessions = self.lock();
        let waits = sessions
            .get(&key)
            .and_then(|watch| watch.pending.as_ref())
            .is_some_and(|pending| pending.number == batch);
        waits.then(then)
    }

    /// Batch `batch` of session `key` is due, the session's git lock held: whether its snapshot
    /// is taken now (not cancelled; the session idle). The agent working, it waits until it tells
    /// idle.
    pub(crate) fn due(&self, key: SessionKey, batch: u64) -> bool {
        let mut sessions = self.lock();
        let Some(watch) = sessions.get_mut(&key) else {
            return false;
        };
        if watch.pending.as_ref().is_none_or(|pending| pending.number != batch) {
            return false;
        }
        watch.pending = None;
        if watch.turns > 0 {
            return false;
        }
        if watch.busy {
            watch.deferred = true;
            return false;
        }
        true
    }

    /// Waits [`DEBOUNCE`] (in tests, while held, until released) for `batch`: whether it is due,
    /// or was cancelled meanwhile (returning at once).
    pub(crate) async fn debounce(&self, batch: &mut Batch) -> bool {
        let wait = async {
            #[cfg(test)]
            {
                let mut held = self.held.subscribe();
                if *held.borrow() {
                    let _ = held.wait_for(|held| !*held).await;
                    return;
                }
            }
            tokio::time::sleep(DEBOUNCE).await;
        };
        tokio::select! {
            () = wait => true,
            // Never sent: its sender dropped.
            _ = &mut batch.cancelled => false,
        }
    }

    /// A batch attempts its snapshot.
    pub(crate) fn attempt(&self) {
        self.attempts.fetch_add(1, Ordering::Relaxed);
    }

    /// Batches wait until [`Background::release`] instead of [`DEBOUNCE`].
    #[cfg(test)]
    pub(crate) fn hold(&self) {
        self.held.send_replace(true);
    }

    /// The batches held go.
    #[cfg(test)]
    pub(crate) fn release(&self) {
        self.held.send_replace(false);
    }

    /// No batch waits, nor runs.
    #[cfg(test)]
    pub(crate) fn settled(&self) -> bool {
        self.lock()
            .values()
            .all(|watch| watch.pending.is_none() && watch.tasks == 0)
    }

    /// How many times the sessions followed were locked.
    #[cfg(test)]
    fn locks(&self) -> usize {
        self.locks.load(Ordering::Relaxed)
    }

    /// How many snapshots the batches attempted.
    #[cfg(test)]
    pub(crate) fn attempts(&self) -> usize {
        self.attempts.load(Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use gargouille_model::agent::{
        ExitStatus, SessionId, StopReason, SubagentUpdate, TerminalUpdate, ToolCall, ToolStatus,
    };

    use super::*;
    use std::sync::Arc;

    const KEY: SessionKey = SessionKey(7);

    fn terminal(id: &str) -> BackgroundWork {
        BackgroundWork::Terminal(id.into())
    }

    fn listed(items: &[BackgroundWork]) -> Update {
        Update::Background(Some(items.to_vec()))
    }

    fn exited(id: &str) -> Update {
        Update::Terminal(TerminalUpdate {
            id: id.into(),
            exit: Patch::Set(ExitStatus::default()),
            ..TerminalUpdate::default()
        })
    }

    fn state(state: SessionState) -> Update {
        Update::State(state)
    }

    fn idle() -> Update {
        state(SessionState::Idle {
            stop_reason: StopReason::EndTurn,
            error: None,
        })
    }

    #[test]
    fn an_item_ending_starts_one_batch_that_the_next_ones_join() {
        let background = Arc::new(Background::default());
        let epoch = background.attached(KEY);
        let items = [terminal("a"), terminal("b"), BackgroundWork::ToolCall("c".into())];
        assert!(background.observed(KEY, epoch, &listed(&items)).is_none());
        let batch = background.observed(KEY, epoch, &exited("a")).expect("a batch").number();
        // Joined.
        assert!(background.observed(KEY, epoch, &listed(&items[1..])).is_none());
        let ended = Update::ToolCall(ToolCall {
            id: "c".into(),
            status: Some(ToolStatus::Completed),
            ..ToolCall::default()
        });
        assert!(background.observed(KEY, epoch, &ended).is_none());
        assert!(background.due(KEY, batch));
        assert!(!background.due(KEY, batch), "taken once");
        // The next ending, a new batch: the list emptying.
        assert!(background.observed(KEY, epoch, &listed(&[])).is_some());
    }

    #[test]
    fn nothing_starts_a_batch_without_a_known_list() {
        let background = Arc::new(Background::default());
        let epoch = background.attached(KEY);
        // Never listed.
        assert!(background.observed(KEY, epoch, &exited("a")).is_none());
        assert!(background.observed(KEY, epoch, &listed(&[])).is_none());
        // Listed, then not known: what ends, and the list coming back shorter, start nothing.
        background.observed(KEY, epoch, &listed(&[terminal("a"), terminal("b")]));
        background.observed(KEY, epoch, &Update::Background(None));
        assert!(background.observed(KEY, epoch, &exited("a")).is_none());
        assert!(background.observed(KEY, epoch, &listed(&[terminal("b")])).is_none());
        // What is not listed ending starts nothing either.
        assert!(background.observed(KEY, epoch, &exited("z")).is_none());
    }

    #[test]
    fn a_child_told_idle_ends_its_item() {
        let background = Arc::new(Background::default());
        let epoch = background.attached(KEY);
        let child = SessionId("child".into());
        background.observed(KEY, epoch, &listed(&[BackgroundWork::Subagent(child.clone())]));
        let told = |state| {
            Update::Subagent(SubagentUpdate {
                child: child.clone(),
                title: Patch::Unchanged,
                description: Patch::Unchanged,
                cwd: Patch::Unchanged,
                additional_directories: Patch::Unchanged,
                capabilities: Patch::Unchanged,
                state: Patch::Set(state),
                background: None,
            })
        };
        assert!(background.observed(KEY, epoch, &told(SubagentState::Running)).is_none());
        assert!(
            background
                .observed(KEY, epoch, &told(SubagentState::Idle { stop_reason: None }))
                .is_some()
        );
    }

    #[test]
    fn a_turn_cancels_the_batch_and_what_ends_during_it_is_its_ends() {
        let background = Arc::new(Background::default());
        let epoch = background.attached(KEY);
        background.observed(KEY, epoch, &listed(&[terminal("a"), terminal("b")]));
        let batch = background.observed(KEY, epoch, &exited("a")).unwrap().number();
        let turn = background.turn_starts(KEY);
        assert!(background.observed(KEY, epoch, &exited("b")).is_none());
        turn.end();
        assert!(!background.due(KEY, batch), "cancelled");
    }

    #[test]
    fn what_ends_while_the_agent_works_waits_until_it_tells_idle() {
        let background = Arc::new(Background::default());
        let epoch = background.attached(KEY);
        background.observed(KEY, epoch, &listed(&[terminal("a"), terminal("b")]));
        // A batch that comes due while the agent works (a follow-up of its own) waits too.
        let batch = background.observed(KEY, epoch, &exited("a")).unwrap().number();
        background.observed(KEY, epoch, &state(SessionState::Running));
        assert!(!background.due(KEY, batch));
        assert!(background.observed(KEY, epoch, &exited("b")).is_none());
        let again = background.observed(KEY, epoch, &idle()).expect("once idle");
        assert!(background.due(KEY, again.number()));
        // Idle again, nothing ended: nothing.
        assert!(background.observed(KEY, epoch, &idle()).is_none());
    }

    #[test]
    fn a_former_agent_is_not_followed_and_a_session_is_forgotten_once_done() {
        let background = Arc::new(Background::default());
        let former = background.attached(KEY);
        let epoch = background.attached(KEY);
        background.observed(KEY, epoch, &listed(&[terminal("a")]));
        assert!(background.observed(KEY, former, &listed(&[])).is_none());
        background.detached(KEY, former);
        let batch = background.observed(KEY, epoch, &exited("a")).unwrap();
        // Its agent ended, its batch still goes; then it is forgotten.
        background.detached(KEY, epoch);
        assert!(background.due(KEY, batch.number()));
        drop(batch);
        assert!(background.lock().is_empty());
        // Deleted: forgotten at once, its batch cancelled.
        let epoch = background.attached(KEY);
        background.observed(KEY, epoch, &listed(&[terminal("a")]));
        let batch = background.observed(KEY, epoch, &exited("a")).unwrap().number();
        background.forget(KEY);
        assert_eq!(background.waiting(KEY, batch, || ()), None);
        assert!(!background.due(KEY, batch));
    }

    #[test]
    fn what_ends_nothing_never_takes_the_lock() {
        let background = Arc::new(Background::default());
        let epoch = background.attached(KEY);
        background.observed(
            KEY,
            epoch,
            &listed(&[terminal("a"), BackgroundWork::ToolCall("c".into())]),
        );
        let before = background.locks();
        let running = Update::ToolCall(ToolCall {
            id: "c".into(),
            status: Some(ToolStatus::InProgress),
            ..ToolCall::default()
        });
        let output = Update::Terminal(TerminalUpdate {
            id: "a".into(),
            ..TerminalUpdate::default()
        });
        let unchanged = Update::ToolCall(ToolCall {
            id: "c".into(),
            ..ToolCall::default()
        });
        for update in [running, output, unchanged] {
            assert!(background.observed(KEY, epoch, &update).is_none());
        }
        assert_eq!(background.locks(), before, "no-op updates took the lock");
        // What matters still does.
        let batch = background.observed(KEY, epoch, &exited("a"));
        assert!(batch.is_some());
        assert_eq!(background.locks(), before + 1);
    }

    #[test]
    fn a_stale_task_of_a_deleted_session_does_not_count_for_the_next() {
        let background = Arc::new(Background::default());
        let epoch = background.attached(KEY);
        background.observed(KEY, epoch, &listed(&[terminal("a")]));
        let stale = background.observed(KEY, epoch, &exited("a")).unwrap();
        background.forget(KEY);
        // The key reused: a new session.
        let epoch = background.attached(KEY);
        background.observed(KEY, epoch, &listed(&[terminal("a")]));
        let batch = background.observed(KEY, epoch, &exited("a")).unwrap();
        // Its snapshot being taken: its task runs.
        assert!(background.due(KEY, batch.number()));
        // The deleted session's task returns late.
        drop(stale);
        assert!(!background.settled(), "the new session's task still counts");
    }

    #[test]
    fn a_turn_dropped_without_its_end_does_not_hold_back_snapshots() {
        let background = Arc::new(Background::default());
        let epoch = background.attached(KEY);
        background.observed(KEY, epoch, &listed(&[terminal("a")]));
        let turn = background.turn_starts(KEY);
        // Cancelled, dropped, or panicking: never told it ended.
        drop(turn);
        assert!(background.observed(KEY, epoch, &exited("a")).is_some());
    }

    #[test]
    fn a_turn_of_a_former_connection_does_not_hold_back_snapshots() {
        let background = Arc::new(Background::default());
        background.attached(KEY);
        let former = background.turn_starts(KEY);
        // Resumed: a new connection, the former turn never ended.
        let epoch = background.attached(KEY);
        background.observed(KEY, epoch, &listed(&[terminal("a"), terminal("b")]));
        let batch = background.observed(KEY, epoch, &exited("a")).expect("not held back");
        assert!(background.due(KEY, batch.number()));
        // A turn of the new connection holds back; the former one ending changes nothing of it.
        let turn = background.turn_starts(KEY);
        drop(former);
        assert!(background.observed(KEY, epoch, &exited("b")).is_none());
        turn.end();
    }

    #[test]
    fn an_item_that_ended_leaving_the_list_gives_no_second_batch() {
        let background = Arc::new(Background::default());
        let epoch = background.attached(KEY);
        background.observed(
            KEY,
            epoch,
            &listed(&[terminal("a"), BackgroundWork::ToolCall("c".into())]),
        );
        let batch = background.observed(KEY, epoch, &exited("a")).expect("a batch");
        assert!(background.due(KEY, batch.number()));
        // The agent drops it from its list after the batch ran: nothing new ended.
        assert!(
            background
                .observed(KEY, epoch, &listed(&[BackgroundWork::ToolCall("c".into())]))
                .is_none()
        );
        // Told again (a duplicate), nothing either.
        assert!(background.observed(KEY, epoch, &exited("a")).is_none());
        // Something else leaving still ends.
        assert!(background.observed(KEY, epoch, &listed(&[])).is_some());
    }

    #[test]
    fn a_child_stays_retriggerable() {
        let background = Arc::new(Background::default());
        let epoch = background.attached(KEY);
        let child = SessionId("child".into());
        background.observed(KEY, epoch, &listed(&[BackgroundWork::Subagent(child.clone())]));
        let idle = Update::Subagent(SubagentUpdate {
            child: child.clone(),
            title: Patch::Unchanged,
            description: Patch::Unchanged,
            cwd: Patch::Unchanged,
            additional_directories: Patch::Unchanged,
            capabilities: Patch::Unchanged,
            state: Patch::Set(SubagentState::Idle { stop_reason: None }),
            background: None,
        });
        let batch = background.observed(KEY, epoch, &idle).unwrap();
        assert!(background.due(KEY, batch.number()));
        // It ran again, and is idle again.
        assert!(background.observed(KEY, epoch, &idle).is_some());
    }

    #[tokio::test(start_paused = true)]
    async fn a_cancelled_batch_returns_at_once() {
        for by_a_turn in [true, false] {
            let background = Arc::new(Background::default());
            let epoch = background.attached(KEY);
            background.observed(KEY, epoch, &listed(&[terminal("a")]));
            let mut batch = background.observed(KEY, epoch, &exited("a")).unwrap();
            let start = tokio::time::Instant::now();
            let task = tokio::spawn({
                let background = Arc::clone(&background);
                async move { background.debounce(&mut batch).await }
            });
            // Parked in its debounce.
            tokio::task::yield_now().await;
            let turn = by_a_turn.then(|| background.turn_starts(KEY));
            if !by_a_turn {
                background.forget(KEY);
            }
            assert!(!task.await.unwrap(), "cancelled");
            // No time went by: it did not sleep the debounce out.
            assert_eq!(start.elapsed(), Duration::ZERO);
            assert!(background.settled(), "its task done");
            drop(turn);
            assert_eq!(Arc::strong_count(&background), 1, "nothing kept");
        }
    }
}
