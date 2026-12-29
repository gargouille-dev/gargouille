//! The bridge between the engine and the views: what the views read, kept current.
//!
//! The engine runs on its own threads and publishes what each write changed. One task here
//! drains those changes, asks the engine for the touched rows and items (off the main thread),
//! then applies them all in **one** update: every list and every open item a change touches is
//! notified in the same frame, so "done" in the item panel and the inbox row disappear together.
//!
//! Views never write data: they call the engine, and see the result through the bridge.
//!
//! Items the views name but no feed brought are read by their key ([`LiveItems`] asks, the
//! bridge reads them through the engine once the asks settle, [`QUIET`]), and join the items shown
//! live with the batch that stored them.
//!
//! Sessions with agents follow the same path ([`SessionList`], [`SessionModel`]): the list of sessions is read again
//! when one changed, and an open session reads only the entries from the first one that changed
//! on. What the agents are doing (running, waiting for the user, idle) is not stored: it comes
//! from the engine's agent events, as they say it.

mod agent_events;
mod changes;
mod follow;
mod round;

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use futures::channel::{mpsc, oneshot};
use gargouille_engine::{Engine, InboxQuery, RoundQuery, Search, Status, ViewId};
use gargouille_model::agent::{RequestId, SessionKey, SessionState};
use gargouille_model::{Care, ItemKey};
use gpui_kit::{App, AppContext as _, Context, Entity, SharedString, Task, WeakEntity};

use self::agent_events::follow_agent_events;
pub use self::follow::{PER_ROUND, QUIET};
use self::follow::{follow_interrupts, follow_status, follow_wants};
use self::round::follow_changes;
use super::{
    ItemModel, LiveItems, LiveQuery, RepositoryChoices, ReviewModel, SessionList, SessionModel, ViewList, ViewModel,
};

/// Where syncing stands, for the status bar.
#[derive(Debug, Default)]
pub struct SyncStatus {
    status: Status,
}

impl SyncStatus {
    /// The engine's status.
    #[must_use]
    pub fn get(&self) -> &Status {
        &self.status
    }
}

/// Keeps the lists, the open items and the open sessions current. One per window's engine.
pub struct Bridge {
    engine: Arc<Engine>,
    inbox: Entity<LiveQuery>,
    status: Entity<SyncStatus>,
    /// Open items; an entry leaves when its last panel releases the model.
    items: HashMap<ItemKey, WeakEntity<ItemModel>>,
    /// The views, with their counts.
    views: Entity<ViewList>,
    /// Open views; an entry leaves when its last tab releases the model.
    open_views: HashMap<ViewId, WeakEntity<ViewModel>>,
    /// The inbox searched, each kept current with it until released.
    searches: Vec<WeakEntity<LiveQuery>>,
    /// The sessions with agents.
    sessions: Entity<SessionList>,
    /// Open sessions; an entry leaves when its last view releases the model.
    open_sessions: HashMap<SessionKey, WeakEntity<SessionModel>>,
    /// Open sessions whose transcript was not read yet.
    unread_windows: HashSet<SessionKey>,
    /// Open reviews; an entry leaves when its last tab releases the model.
    reviews: HashMap<ItemKey, WeakEntity<ReviewModel>>,
    /// What each session's agent last said it is doing.
    states: HashMap<SessionKey, SessionState>,
    /// What the agents ask the user and is still waiting, with the session asking.
    asking: HashMap<RequestId, SessionKey>,
    /// The repositories a new session can work in, while a draft shows them.
    repository_choices: WeakEntity<RepositoryChoices>,
    /// Bumped as the connections change: what a source refused before may be had now.
    connections: u64,
    /// The items shown live, and the references found in text.
    live: Rc<LiveItems>,
    /// Wakes the task applying changes: a session was opened, or someone waits for it.
    wake: mpsc::UnboundedSender<()>,
    /// Told once the changes published before they asked are applied.
    settling: Vec<oneshot::Sender<()>>,
    _changes: Task<()>,
    _wants: Task<()>,
    _status: Task<()>,
    _interrupts: Task<()>,
    _agent_events: Task<()>,
}

/// Something that needs the user now, told once: a new item that needs them (once per version:
/// the engine dedupes, across restarts), or what an agent asks in a session (once per request).
#[derive(Debug, Clone, PartialEq)]
pub enum Interrupt {
    /// A new item that needs the user.
    Item {
        /// The item.
        key: ItemKey,
        /// Its title (untrusted text).
        title: SharedString,
    },
    /// An agent asks the user something in a session, and waits.
    Asks {
        /// The session.
        session: SessionKey,
        /// The request.
        request: RequestId,
        /// A permission or a question.
        ask: Ask,
        /// What it asks, the agent's words (untrusted text); empty when it said nothing.
        what: SharedString,
    },
}

/// What an agent asks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ask {
    /// To allow something.
    Permission,
    /// A question (a form).
    Question,
}

impl gpui_kit::EventEmitter<Interrupt> for Bridge {}

/// The engine's connections changed, or one was tried: what a connection could not give, another may.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ConnectionsChanged;

impl gpui_kit::EventEmitter<ConnectionsChanged> for Bridge {}

impl std::fmt::Debug for Bridge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Bridge")
            .field("items", &self.items.len())
            .finish_non_exhaustive()
    }
}

impl Bridge {
    /// Starts following `engine`.
    pub fn new(engine: Arc<Engine>, cx: &mut App) -> Entity<Self> {
        cx.new(|cx| {
            let inbox = cx.new(|_| {
                // Done too: the inbox shows it in a group of its own.
                let query = InboxQuery {
                    include_done: true,
                    ..InboxQuery::default()
                };
                LiveQuery::new(query, false)
            });
            let status = cx.new(|_| SyncStatus::default());
            let views = cx.new(|_| ViewList::default());
            let sessions = cx.new(|_| SessionList::new(Arc::clone(&engine)));
            let live = Rc::new(LiveItems::new(Arc::clone(&engine)));
            let (wants, wanted) = mpsc::unbounded();
            live.set_wants(wants);
            let wants_task = follow_wants(Arc::clone(&engine), Rc::clone(&live), wanted, cx);
            let (wake, woken) = mpsc::unbounded();
            let changes = follow_changes(Arc::clone(&engine), woken, cx);
            let status_task = follow_status(&engine, cx);
            let interrupts = follow_interrupts(&engine, cx);
            let agent_events = follow_agent_events(&engine, cx);
            // Listening to changes and notifications now: what the feeds bring reaches us.
            engine.sync_in_background();
            Self {
                engine,
                inbox,
                status,
                items: HashMap::new(),
                views,
                open_views: HashMap::new(),
                searches: Vec::new(),
                sessions,
                open_sessions: HashMap::new(),
                unread_windows: HashSet::new(),
                reviews: HashMap::new(),
                repository_choices: WeakEntity::new_invalid(),
                connections: 0,
                states: HashMap::new(),
                asking: HashMap::new(),
                live,
                wake,
                settling: Vec::new(),
                _changes: changes,
                _wants: wants_task,
                _status: status_task,
                _interrupts: interrupts,
                _agent_events: agent_events,
            }
        })
    }

    /// The engine, to call.
    #[must_use]
    pub fn engine(&self) -> &Arc<Engine> {
        &self.engine
    }

    /// The inbox: every item, done or not.
    #[must_use]
    pub fn inbox(&self) -> &Entity<LiveQuery> {
        &self.inbox
    }

    /// The views, with how many items each keeps.
    #[must_use]
    pub fn views(&self) -> &Entity<ViewList> {
        &self.views
    }

    /// The model of view `id`, shared with every other tab showing it; read now, then kept
    /// current with the inbox.
    pub fn open_view(&mut self, id: ViewId, cx: &mut Context<Self>) -> Entity<ViewModel> {
        if let Some(model) = self.open_views.get(&id).and_then(WeakEntity::upgrade) {
            return model;
        }
        let model = cx.new(|_| ViewModel::new(id.clone()));
        let released = id.clone();
        cx.observe_release(&model, move |bridge, _, _| {
            bridge.open_views.remove(&released);
        })
        .detach();
        self.open_views.insert(id.clone(), model.downgrade());
        // Asked now: the task holds the answer, never the engine.
        let read = self.engine.round(RoundQuery {
            view_rows: vec![id],
            ..RoundQuery::default()
        });
        let engine = Arc::downgrade(&self.engine);
        let weak = model.downgrade();
        // One-shot: it ends with its answer, and does nothing once the model is gone.
        #[allow(clippy::disallowed_methods, reason = "one-shot read; the model holds no task")]
        cx.spawn(async move |_, cx| {
            let read = read.await;
            let _ = weak.update(cx, |model, cx| match read {
                Ok(round) => {
                    if let (Some(engine), Some((_, rows))) = (engine.upgrade(), round.view_rows.into_iter().next()) {
                        model.apply(&engine, round.revision, rows, cx);
                    }
                }
                Err(error) => model.set_error(error.to_string().into(), cx),
            });
        })
        .detach();
        model
    }

    /// The inbox searched with `search`, done items included: read now, then kept current with
    /// the inbox until the last holder releases it.
    pub fn search(&mut self, search: Search, cx: &mut Context<Self>) -> Entity<LiveQuery> {
        let query = InboxQuery {
            include_done: true,
            search,
            ..InboxQuery::default()
        };
        // Sorted as the inbox is: its groups are the inbox's.
        let agent_sorted = self.inbox.read(cx).agent_sorted();
        let model = cx.new(|_| LiveQuery::new(query.clone(), agent_sorted));
        self.searches.retain(|search| search.upgrade().is_some());
        self.searches.push(model.downgrade());
        // Asked now: the task holds the answer, never the engine.
        let read = self.engine.round(RoundQuery {
            searches: vec![query],
            ..RoundQuery::default()
        });
        let engine = Arc::downgrade(&self.engine);
        let weak = model.downgrade();
        // One-shot: it ends with its answer, and does nothing once the search is gone.
        #[allow(clippy::disallowed_methods, reason = "one-shot read; the search holds no task")]
        cx.spawn(async move |_, cx| match read.await {
            Ok(round) => {
                if let (Some(engine), Some(list)) = (engine.upgrade(), round.searches.into_iter().next()) {
                    let _ = weak.update(cx, |search, cx| search.apply(&engine, round.revision, &list, cx));
                }
            }
            Err(error) => tracing::warn!("cannot search the inbox: {error}"),
        })
        .detach();
        model
    }

    /// The items shown live (one entity each, kept current here) and the resolver of
    /// references: what the app's `live` globals read.
    #[must_use]
    pub fn live(&self) -> &Rc<LiveItems> {
        &self.live
    }

    /// Where syncing stands.
    #[must_use]
    pub fn status(&self) -> &Entity<SyncStatus> {
        &self.status
    }

    /// The sessions with agents, and the configured agents.
    #[must_use]
    pub fn sessions(&self) -> &Entity<SessionList> {
        &self.sessions
    }

    /// The model of session `key`, shared with every other view showing it; its last entries are
    /// read now, by the task applying changes (so no change is missed meanwhile).
    pub fn open_session(&mut self, key: SessionKey, cx: &mut Context<Self>) -> Entity<SessionModel> {
        if let Some(model) = self.open_sessions.get(&key).and_then(WeakEntity::upgrade) {
            return model;
        }
        // A sub-agent is not in the list: an open parent's sub-agents may say what it is.
        let summary = self.sessions.read(cx).summary(key).cloned().or_else(|| {
            self.open_sessions.values().find_map(|model| {
                let model = model.upgrade()?;
                let model = model.read(cx);
                model
                    .subagents()?
                    .iter()
                    .find(|child| child.summary.key == key)
                    .map(|child| child.summary.clone())
            })
        });
        let state = self.states.get(&key).cloned();
        let engine = Arc::clone(&self.engine);
        let model = cx.new(|cx| {
            let mut model = SessionModel::new(key, engine, summary);
            model.set_state(state, cx);
            model
        });
        cx.observe_release(&model, move |bridge, _, _| {
            bridge.open_sessions.remove(&key);
            bridge.unread_windows.remove(&key);
        })
        .detach();
        self.open_sessions.insert(key, model.downgrade());
        self.unread_windows.insert(key);
        // The task may be waiting for changes: it reads the window now.
        let _ = self.wake.unbounded_send(());
        model
    }

    /// Resolves once every change the engine published before now is applied (an item's
    /// details read again, say); cancelled when the bridge goes.
    pub fn settled(&mut self) -> oneshot::Receiver<()> {
        let (sender, receiver) = oneshot::channel();
        self.settling.push(sender);
        let _ = self.wake.unbounded_send(());
        receiver
    }

    /// The model of `key` when a panel shows it; only looks up.
    #[must_use]
    pub fn item_model(&self, key: &ItemKey) -> Option<Entity<ItemModel>> {
        self.items.get(key).and_then(WeakEntity::upgrade)
    }

    /// The review of `key`, shared with every view of it: its changes read now from the source,
    /// its drafts and viewed files kept current.
    pub fn open_review(&mut self, key: ItemKey, cx: &mut Context<Self>) -> Entity<ReviewModel> {
        if let Some(model) = self.reviews.get(&key).and_then(WeakEntity::upgrade) {
            return model;
        }
        let engine = Arc::clone(&self.engine);
        let model = cx.new(|cx| ReviewModel::new(engine, key.clone(), cx));
        let released = key.clone();
        cx.observe_release(&model, move |bridge, _, _| {
            bridge.reviews.remove(&released);
        })
        .detach();
        self.reviews.insert(key, model.downgrade());
        model
    }

    /// The repositories a new session can work in, shared with every draft that shows them:
    /// read now when none holds them, kept current while one does.
    pub fn repository_choices(&mut self, cx: &mut Context<Self>) -> Entity<RepositoryChoices> {
        if let Some(choices) = self.repository_choices.upgrade() {
            return choices;
        }
        let engine = Arc::clone(&self.engine);
        let choices = cx.new(|cx| RepositoryChoices::new(engine, cx));
        self.repository_choices = choices.downgrade();
        choices
    }

    /// The model of `key`, shared with every other panel showing it; read now, and its details
    /// fetched from the source.
    pub fn open(&mut self, key: ItemKey, cx: &mut Context<Self>) -> Entity<ItemModel> {
        if let Some(model) = self.items.get(&key).and_then(WeakEntity::upgrade) {
            return model;
        }
        let model = cx.new(|_| ItemModel::new(key.clone()));
        let released = key.clone();
        cx.observe_release(&model, move |bridge, _, _| {
            bridge.items.remove(&released);
        })
        .detach();
        self.items.insert(key.clone(), model.downgrade());

        // The round reads what is stored; the details read from the source come back as a change,
        // applied in their own round.
        let read = self.engine.round(RoundQuery {
            items: vec![key],
            ..RoundQuery::default()
        });
        let weak = model.downgrade();
        // One-shot: it ends with its answer, and does nothing once the model is gone.
        #[allow(clippy::disallowed_methods, reason = "one-shot read; the model holds no task")]
        cx.spawn(async move |_, cx| {
            let read = read.await;
            let _ = weak.update(cx, |model, cx| match read {
                Ok(round) => {
                    if let Some((_, view)) = round.items.into_iter().next() {
                        model.apply(round.revision, view, cx);
                    }
                }
                Err(error) => model.set_error(Some(error.to_string().into()), cx),
            });
        })
        .detach();
        self.read_details(&model, cx);
        model
    }

    /// Reads the details of `model`'s item from its source; it says so once they are applied, or
    /// why they could not be read; read again when they could not and the connections changed
    /// meanwhile. The task holds the answer, never the engine.
    fn read_details(&self, model: &Entity<ItemModel>, cx: &mut Context<Self>) {
        let refreshed = self.engine.refresh_details(model.read(cx).key().clone());
        let (weak, connections) = (model.downgrade(), self.connections);
        #[allow(clippy::disallowed_methods, reason = "one-shot read; the model holds no task")]
        cx.spawn(async move |bridge, cx| {
            // The fresh details arrive as a change, through the bridge: fresh once it is applied.
            let refreshed = refreshed.await;
            if let Ok(settled) = bridge.update(cx, |bridge, _| bridge.settled()) {
                let _ = settled.await;
            }
            let failed = refreshed.is_err();
            let _ = weak.update(cx, |model, cx| {
                model.refreshed(refreshed.err().map(|error| error.to_string().into()), cx);
            });
            let _ = bridge.update(cx, |bridge, cx| {
                if let Some(model) = weak.upgrade()
                    && failed
                    && bridge.connections != connections
                {
                    bridge.read_details(&model, cx);
                }
            });
        })
        .detach();
    }

    /// How many requests of the agents wait for the user.
    #[must_use]
    pub fn asking(&self) -> usize {
        self.asking.len()
    }

    /// How many things need the user: the items that need them, not done, and what the agents
    /// ask them and still waits.
    #[must_use]
    pub fn needs_you(&self, cx: &App) -> usize {
        let items = self
            .inbox
            .read(cx)
            .rows()
            .iter()
            .filter(|row| row.care == Care::NeedsMe && !row.done)
            .count();
        items + self.asking()
    }
}
