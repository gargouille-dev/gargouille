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

mod agents;
mod changing;
mod clones;
mod connections;
mod engine_runner;
mod errors;
mod facts;
#[cfg(test)]
mod fixture;
mod git;
mod groups;
mod live;
mod providers;
mod review;
mod sessions;
mod views;

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use futures::StreamExt as _;
use futures::channel::{mpsc, oneshot};
use futures::future::Either;
use gargouille_engine::{
    BriefGroup, Change, Changed, Engine, InboxList, InboxQuery, InboxRow, ItemView, RecvError, Round, RoundQuery,
    Search, SessionWindow, Status, TryRecvError, ViewId, ViewInfo, ViewRow,
};
use gargouille_model::agent::{RequestId, SessionKey, SessionState, Update, Window};
use gargouille_model::{Care, ItemKey, ItemState, ItemType, Revision, Timestamp};
use gargouille_ui::Tone;
use gpui_kit::{App, AppContext as _, Context, Entity, SharedString, Task, WeakEntity};

pub(crate) use self::agents::{AgentCheck, AgentsStore, Unwritten};
pub use self::clones::{ChoicesRead, RepositoryChoices};
pub(crate) use self::connections::{AccountCheck, ConnectionsStore, EngineFilesChanged, TokenKept};
pub use self::engine_runner::EngineRunner;
pub use self::errors::explain;
pub use self::git::{DiffPair, DiffRead, FileChange};
pub use self::groups::Group;
pub(crate) use self::groups::{GROUPS, move_to, moves};
pub use self::live::{ASK_AGAIN, LiveItems, SUGGESTED};
pub(crate) use self::providers::{ProviderCheck, ProvidersStore, SignInState, SigningIn};
pub use self::review::{ChangesRead, ReviewFiles, ReviewModel};
pub use self::sessions::{
    SessionList, SessionModel, SessionRow, TRANSCRIPT_PAGE, agent_for, background_count, subagent_state,
    title as session_title,
};
pub use self::views::{ViewItem, ViewList, ViewModel};

/// What went wrong with Gargouille's git, as the user is told: a connection not connected, a
/// repository it does not reach, git's own words.
#[must_use]
pub fn explain_git(error: &gargouille_engine::Error) -> SharedString {
    use gargouille_engine::Error;
    match error {
        Error::NotConnected(connection) => rust_i18n::t!("git.error.not_connected", connection = connection)
            .into_owned()
            .into(),
        Error::NoWorktree(_) => text("git.error.no_worktree"),
        Error::GitTooLarge { .. } => text("git.error.too_large"),
        Error::Git(said) => rust_i18n::t!("git.error.git", said = said).into_owned().into(),
        error => error.to_string().into(),
    }
}

use crate::common::links::web_url;
use crate::common::words::{full_time, short_time, text};
use crate::ui_state::BriefsOffDismissed;

/// How long the asks for items not held must stop before the bridge reads them: a text being
/// typed asks for every reference it holds on the way.
pub const QUIET: std::time::Duration = std::time::Duration::from_millis(300);
/// How many items not held one round reads, the last asked for; the others may be asked again.
pub const PER_ROUND: usize = 8;

/// One row of a list, ready to draw: strings converted once, here, not in `render`.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    /// The item.
    pub key: ItemKey,
    /// Its title.
    pub title: SharedString,
    /// Pull request, issue, ticket…
    pub item_type: ItemType,
    /// Open, merged…
    pub state: ItemState,
    /// Whether it needs the user.
    pub care: Care,
    /// Where it is: `acme/widget#12`.
    pub reference: SharedString,
    /// Why it is here, in a word and its tone: what its brief's rules found, else what its
    /// reviews or its feeds say.
    pub reason: Option<(SharedString, Tone)>,
    /// Who wrote it.
    pub author: Option<SharedString>,
    /// The local file of their picture, once kept: their initials until then.
    pub author_picture: Option<Arc<Path>>,
    /// What the model wrote of it, in a line.
    pub brief: Option<SharedString>,
    /// When it last changed: short, and in full.
    pub time: (SharedString, SharedString),
    /// Where its brief puts it.
    pub group: Option<BriefGroup>,
    /// The user moved it by hand, and their verdict holds.
    pub moved: bool,
    /// Marked done.
    pub done: bool,
    /// Its page on the web, when it has one.
    pub url: Option<SharedString>,
}

impl Row {
    /// `row` as a list shows it, its time said as seen at `now`.
    fn from_inbox(engine: &Engine, row: &InboxRow, now: Timestamp) -> Self {
        let item = &row.item;
        Self {
            brief: row
                .brief
                .as_ref()
                .and_then(|brief| brief.written.as_ref())
                .map(|written| SharedString::from(written.title.clone())),
            reason: facts::reason(row),
            author: item.author.clone().map(SharedString::from),
            author_picture: row.author_picture.as_deref().map(Arc::from),
            time: (short_time(item.updated_at, now), full_time(item.updated_at)),
            group: row.brief.as_ref().and_then(|brief| brief.group),
            moved: row.moved,
            key: item.key.clone(),
            title: item.title.clone().into(),
            item_type: item.item_type,
            state: item.state,
            care: row.care,
            reference: engine.reference(&item.key).into(),
            done: row.done,
            url: web_url(&item.url),
        }
    }
}

/// Whether the notice that briefs are off shows, the inbox's hint and an item page's card alike:
/// no model briefs the items, as `inbox` (the whole inbox) read it, and the user did not dismiss
/// it. The one rule for both.
#[must_use]
pub fn briefs_off_shown(inbox: &LiveQuery, cx: &App) -> bool {
    inbox.rules_only() && !BriefsOffDismissed::get(cx)
}

/// The store's revision what a model shows was read at. An answer read at an earlier one is
/// older than what it shows, and dropped: a model's first read, made on its own, may end after a
/// round that read more recently (#675). One read at the same revision is taken: what the store
/// does not hold (the pictures kept, `providers.toml`) changes without a new revision.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct ReadAt(Revision);

impl ReadAt {
    /// Whether an answer read `at` is to be shown: as new as what is shown, or newer. When it is,
    /// what is shown is of `at` from then on.
    fn take(&mut self, at: Revision) -> bool {
        if at < self.0 {
            return false;
        }
        self.0 = at;
        true
    }
}

/// A list kept current: the inbox, and the inbox searched. Views observe it.
#[derive(Debug)]
pub struct LiveQuery {
    query: InboxQuery,
    rows: Vec<Row>,
    loaded: bool,
    /// A model briefs the items: the inbox is sorted by the agent.
    agent_sorted: bool,
    /// How many items it does not list yet: the agent is sorting them (#583).
    sorting: usize,
    read_at: ReadAt,
}

impl LiveQuery {
    /// What it keeps.
    #[must_use]
    pub fn query(&self) -> &InboxQuery {
        &self.query
    }

    /// Its rows, in order.
    #[must_use]
    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    /// Whether it was read once (before that, it is loading, not empty).
    #[must_use]
    pub fn loaded(&self) -> bool {
        self.loaded
    }

    /// Whether a model briefs the items: the inbox is sorted by the agent.
    #[must_use]
    pub fn agent_sorted(&self) -> bool {
        self.agent_sorted
    }

    /// Whether no model briefs the items, as read: sorted by the rules only. `false` until the
    /// list was read once: not known yet.
    #[must_use]
    pub fn rules_only(&self) -> bool {
        self.loaded && !self.agent_sorted
    }

    /// How many items it does not list yet, the agent sorting them: each is listed once its brief
    /// places it ([`gargouille_engine::InboxList::sorting`]).
    #[must_use]
    pub fn sorting(&self) -> usize {
        self.sorting
    }

    /// Says how many items the agent is sorting (the bridge, and tests).
    pub fn set_sorting(&mut self, sorting: usize, cx: &mut Context<Self>) {
        if self.sorting != sorting {
            self.sorting = sorting;
            cx.notify();
        }
    }

    /// Says whether a model briefs the items (the bridge, and tests).
    pub fn set_agent_sorted(&mut self, sorted: bool, cx: &mut Context<Self>) {
        if self.agent_sorted != sorted {
            self.agent_sorted = sorted;
            cx.notify();
        }
    }

    /// Replaces its rows (the bridge, and tests).
    pub fn set(&mut self, rows: Vec<Row>, cx: &mut Context<Self>) {
        // Read the first time, it says so even with no rows: it is empty, not loading.
        let first = !std::mem::replace(&mut self.loaded, true);
        if first || self.rows != rows {
            self.rows = rows;
            cx.notify();
        }
    }
}

/// An item open in a panel: shared by every panel showing it, kept current by the bridge.
#[derive(Debug)]
pub struct ItemModel {
    key: ItemKey,
    view: Option<ItemView>,
    error: Option<SharedString>,
    /// Its details were read from its source since it was opened, and what they changed applied
    /// (or the read failed): what it shows from then on is what the user saw.
    fresh: bool,
    read_at: ReadAt,
}

impl ItemModel {
    /// The item.
    #[must_use]
    pub fn key(&self) -> &ItemKey {
        &self.key
    }

    /// What the engine knows of it; `None` until read, or when it is gone.
    #[must_use]
    pub fn view(&self) -> Option<&ItemView> {
        self.view.as_ref()
    }

    /// Why its details could not be read.
    #[must_use]
    pub fn error(&self) -> Option<&SharedString> {
        self.error.as_ref()
    }

    /// Whether its details were read from its source since it was opened, or could not be:
    /// until then, it shows what was stored.
    #[must_use]
    pub fn fresh(&self) -> bool {
        self.fresh
    }

    /// Shows what a read `at` answered, unless what it shows was read more recently.
    fn apply(&mut self, at: Revision, read: gargouille_engine::Result<Option<ItemView>>, cx: &mut Context<Self>) {
        if !self.read_at.take(at) {
            return;
        }
        match read {
            Ok(view) => self.set(view, cx),
            Err(error) => self.set_error(Some(error.to_string().into()), cx),
        }
    }

    fn set(&mut self, view: Option<ItemView>, cx: &mut Context<Self>) {
        if self.view != view {
            self.view = view;
            cx.notify();
        }
    }

    fn set_error(&mut self, error: Option<SharedString>, cx: &mut Context<Self>) {
        if self.error != error {
            self.error = error;
            cx.notify();
        }
    }
}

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
            let inbox = cx.new(|_| LiveQuery {
                // Done too: the inbox shows it in a group of its own.
                query: InboxQuery {
                    include_done: true,
                    ..InboxQuery::default()
                },
                rows: Vec::new(),
                loaded: false,
                agent_sorted: false,
                sorting: 0,
                read_at: ReadAt::default(),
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
        // Asked now: the task holds the answer, never the engine (a restart waits for no read).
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
                        apply_view(&engine, model, round.revision, rows, cx);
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
        let agent_sorted = self.inbox.read(cx).agent_sorted;
        let model = cx.new(|_| LiveQuery {
            query: query.clone(),
            rows: Vec::new(),
            loaded: false,
            agent_sorted,
            sorting: 0,
            read_at: ReadAt::default(),
        });
        self.searches.retain(|search| search.upgrade().is_some());
        self.searches.push(model.downgrade());
        // Asked now: the task holds the answer, never the engine (a restart waits for no read).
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
                    let _ = weak.update(cx, |search, cx| {
                        apply_search(&engine, search, round.revision, &list, cx);
                    });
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

    /// The repositories a new session can work in, while shown, read again when the clones found
    /// changed (whatever changed, when changes were `missed`).
    fn refresh_repository_choices(&self, touched: &[Change], missed: bool, cx: &mut Context<Self>) {
        if (missed || touched.iter().any(|change| change.entity == Changed::LocalClones))
            && let Some(choices) = self.repository_choices.upgrade()
        {
            choices.update(cx, |choices, cx| choices.refresh(cx));
        }
    }

    /// The open reviews whose drafts or viewed files `touched` changed (all of them when changes
    /// were `missed`) read them again; those whose item's pictures changed read theirs.
    fn refresh_reviews(&self, touched: &[Change], missed: bool, cx: &mut Context<Self>) {
        for (key, model) in &self.reviews {
            let name = key.to_string();
            let changed = |entity: Changed| {
                missed
                    || touched
                        .iter()
                        .any(|change| change.entity == entity && change.key == name)
            };
            let (own, avatars) = (changed(Changed::Review), changed(Changed::Avatars));
            if (own || avatars)
                && let Some(model) = model.upgrade()
            {
                model.update(cx, |model, cx| {
                    if own {
                        model.refresh_own(cx);
                    }
                    if avatars {
                        model.refresh_avatars(cx);
                    }
                });
            }
        }
    }

    /// The model of `key`, shared with every other panel showing it; read now, and its details
    /// fetched from the source.
    pub fn open(&mut self, key: ItemKey, cx: &mut Context<Self>) -> Entity<ItemModel> {
        if let Some(model) = self.items.get(&key).and_then(WeakEntity::upgrade) {
            return model;
        }
        let model = cx.new(|_| ItemModel {
            key: key.clone(),
            view: None,
            error: None,
            fresh: false,
            read_at: ReadAt::default(),
        });
        let released = key.clone();
        cx.observe_release(&model, move |bridge, _, _| {
            bridge.items.remove(&released);
        })
        .detach();
        self.items.insert(key.clone(), model.downgrade());

        // Both asked now: the task holds their answers, never the engine, so a restart waits for
        // no source read (#847). The round reads what is stored; the details read from the source
        // come back as a change, applied in their own round.
        let read = self.engine.round(RoundQuery {
            items: vec![key.clone()],
            ..RoundQuery::default()
        });
        let refreshed = self.engine.refresh_details(key);
        let weak = model.downgrade();
        // One-shot: it ends with its answers, and does nothing once the model is gone.
        #[allow(clippy::disallowed_methods, reason = "one-shot read; the model holds no task")]
        cx.spawn(async move |bridge, cx| {
            let read = read.await;
            let _ = weak.update(cx, |model, cx| match read {
                Ok(round) => {
                    if let Some((_, view)) = round.items.into_iter().next() {
                        model.apply(round.revision, view, cx);
                    }
                }
                Err(error) => model.set_error(Some(error.to_string().into()), cx),
            });
            // The fresh details arrive as a change, through the bridge: fresh once it is applied.
            let refreshed = refreshed.await;
            if let Ok(settled) = bridge.update(cx, |bridge, _| bridge.settled()) {
                let _ = settled.await;
            }
            let _ = weak.update(cx, |model, cx| {
                model.set_error(refreshed.err().map(|error| error.to_string().into()), cx);
                model.fresh = true;
                cx.notify();
            });
        })
        .detach();
        model
    }
}

/// What one round reads for an open session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SessionRead {
    /// Its first read: its last entries.
    Last,
    /// The entries from this one on, after a change.
    From(i64),
    /// Its row only (config options, commands, usage, background list): a change named no
    /// entry.
    Head,
}

/// Whether a change of `entity` may change what texts are read against: the containers of the
/// items known, the connections.
fn touches_references(entity: Changed) -> bool {
    matches!(entity, Changed::Item | Changed::Feed | Changed::Connection)
}

/// Whether `change` may change what open item `name` shows: anything keyed by it (its
/// discussion's folds among them) but its review (a draft, a file viewed), which the review reads
/// itself.
fn touches_item(change: &Change, name: &str) -> bool {
    change.key == name && change.entity != Changed::Review
}

/// Whether a change of `entity` may change the views: their list, what the open ones keep.
fn touches_views(entity: Changed) -> bool {
    entity == Changed::View || touches_inbox(entity)
}

/// Whether any of `touched` may change the views.
fn touches_views_any(touched: &[Change]) -> bool {
    touched.iter().any(|change| touches_views(change.entity))
}

/// The agents, read again when `agents.toml` changed (a session starts with what it says), or
/// when `always`.
async fn read_agents(
    engine: &Engine,
    always: bool,
    touched: &[Change],
) -> Option<gargouille_engine::Result<Vec<gargouille_model::agent::ConfiguredAgent>>> {
    if always || touched.iter().any(|change| change.entity == Changed::Agents) {
        Some(engine.agents().await)
    } else {
        None
    }
}

/// The entities a change of `entity` touches in the inbox's list.
fn touches_inbox(entity: Changed) -> bool {
    // Details touch it too: the rules read an item's reviews; pictures, as its rows show their
    // authors'. Sessions, agents and clones have their own lists; how
    // the user left an item's comments bears on no list.
    !matches!(
        entity,
        Changed::Session
            | Changed::Transcript
            | Changed::Snapshot
            | Changed::Review
            | Changed::Discussion
            | Changed::View
            | Changed::Agents
            | Changed::LocalClones
    )
}

/// An open session, as a round reads it: its key, whether its first read is due, whether it
/// was read, the first entry it holds.
type OpenSession = (SessionKey, bool, bool, Option<i64>);

/// The sessions whose sub-agents a round reads: each open session of the top level, and the
/// parent of each open sub-agent, when its first read is due (`due`), when changes were missed
/// (`everything`), or when the list of sessions changed for it or for a session that is not of
/// the top level (a sub-agent's: `touched` keys, `top` those of the top level).
fn subagent_reads(
    parents: &[(SessionKey, bool)],
    touched: &[Change],
    top: Option<&HashSet<String>>,
    everything: bool,
) -> Vec<SessionKey> {
    let Some(top) = top else {
        // The list was not read again (or could not be): nothing of it changed, but a first
        // read; every one's when changes were missed.
        return parents
            .iter()
            .filter(|(_, due)| *due || everything)
            .map(|(key, _)| *key)
            .collect();
    };
    let sessions: Vec<&str> = touched
        .iter()
        .filter(|change| change.entity == Changed::Session)
        .map(|change| change.key.as_str())
        .collect();
    let a_child_changed = sessions.iter().any(|key| !top.contains(*key));
    parents
        .iter()
        .filter(|(key, due)| *due || everything || a_child_changed || sessions.contains(&key.0.to_string().as_str()))
        .map(|(key, _)| *key)
        .collect()
}

/// What to read for each open session in this round: its first read, or the entries from the
/// first one a change touched (from the first it holds when that is later: it shows nothing
/// before; all it holds when changes were missed).
fn session_reads(open: &[OpenSession], touched: &[Change], everything: bool) -> Vec<(SessionKey, SessionRead)> {
    open.iter()
        .filter_map(|&(key, due, loaded, first)| {
            if due {
                return Some((key, SessionRead::Last));
            }
            if !loaded {
                return None;
            }
            if everything {
                return Some((key, first.map_or(SessionRead::Last, SessionRead::From)));
            }
            let name = key.0.to_string();
            let mut changes = touched
                .iter()
                .filter(|change| change.entity == Changed::Transcript && change.key == name)
                .peekable();
            changes.peek()?;
            // A change of its row alone names no entry.
            let read = match changes.filter_map(|change| change.from_seq).min() {
                Some(from) => SessionRead::From(first.map_or(from, |first| from.max(first))),
                None => SessionRead::Head,
            };
            Some((key, read))
        })
        .collect()
}

impl SessionRead {
    /// The window of its transcript it reads.
    fn window(self) -> Window {
        match self {
            Self::Last => Window::Last(TRANSCRIPT_PAGE),
            Self::From(seq) => Window::From(seq),
            Self::Head => Window::Last(0),
        }
    }
}

/// The items stored that a round reads by their key: those its changes touched (`touched`), and
/// those held (`held`) when changes were missed. Those the inbox holds are left to its rows
/// ([`items_outside`]).
fn fetched_reads(touched: &[Change], held: Vec<ItemKey>, everything: bool) -> Vec<ItemKey> {
    let mut keys: Vec<ItemKey> = touched
        .iter()
        .filter(|change| change.entity == Changed::Item)
        .filter_map(|change| change.key.parse::<ItemKey>().ok())
        .collect();
    if everything {
        keys.extend(held);
    }
    keys.sort();
    keys.dedup();
    keys
}

/// The items among `items` the inbox's `list` does not hold (all of them when it was not read:
/// nothing it holds changed).
fn items_outside(items: Vec<gargouille_model::Item>, list: Option<&InboxList>) -> Vec<gargouille_model::Item> {
    let Some(list) = list else { return items };
    let in_inbox: HashSet<&ItemKey> = list.rows.iter().map(|row| &row.item.key).collect();
    items.into_iter().filter(|item| !in_inbox.contains(&item.key)).collect()
}

/// The `open` items a round's changes touched (`touched`), or all of them when changes were
/// missed (`everything`): read again.
fn open_item_reads(open: Vec<ItemKey>, touched: &[Change], everything: bool) -> Vec<ItemKey> {
    open.into_iter()
        .filter(|key| {
            let name = key.to_string();
            everything || touched.iter().any(|change| touches_item(change, &name))
        })
        .collect()
}

/// Applies the engine's changes, a batch at a time; reads the window of a session opened
/// (`woken`) in the same task, so that no change is applied before it, nor missed.
fn follow_changes(engine: Arc<Engine>, mut woken: mpsc::UnboundedReceiver<()>, cx: &mut Context<Bridge>) -> Task<()> {
    let mut changes = engine.changes();
    cx.spawn(async move |bridge, cx| {
        // The first round reads everything: the lists start empty.
        let mut everything = true;
        let mut first_round = true;
        loop {
            let mut touched: Vec<Change> = Vec::new();
            if !everything {
                let next = {
                    let recv = std::pin::pin!(changes.recv());
                    let wake = woken.next();
                    match futures::future::select(recv, wake).await {
                        Either::Left((received, _)) => Either::Left(received),
                        Either::Right((opened, _)) => Either::Right(opened),
                    }
                };
                match next {
                    Either::Left(Ok(commit)) => touched.extend(commit.changes),
                    // Some were missed: read everything again.
                    Either::Left(Err(RecvError::Lagged(_))) => everything = true,
                    Either::Left(Err(RecvError::Closed)) | Either::Right(None) => return,
                    // A session was opened: its window is read below.
                    Either::Right(Some(())) => {}
                }
            }
            while woken.try_recv().is_ok() {}
            // Who waits for what was published before they asked: taken before the batch is
            // drained, so it holds their changes; one who asks later woke the next round.
            let Ok(settling) = bridge.update(cx, |bridge, _| std::mem::take(&mut bridge.settling)) else {
                return;
            };
            // Everything that arrived meanwhile is the same batch.
            everything |= drain(|| changes.try_recv(), &mut touched);
            let Ok((query, open, open_views, searches, (open_sessions, parents), fetched_keys)) =
                bridge.read_with(cx, |bridge, cx| {
                    (
                        bridge.inbox.read(cx).query.clone(),
                        bridge.items.keys().cloned().collect::<Vec<_>>(),
                        bridge.open_views.keys().cloned().collect::<Vec<_>>(),
                        bridge.open_searches(cx),
                        bridge.open_for_round(cx),
                        bridge.live.fetched_keys(),
                    )
                })
            else {
                return;
            };
            let inbox_touched = everything || touched.iter().any(|change| touches_inbox(change.entity));
            let views_touched = everything || touches_views_any(&touched);
            let sessions_touched = everything || touched.iter().any(|change| change.entity == Changed::Session);
            let windows = session_reads(&open_sessions, &touched, everything);
            let searches = if inbox_touched { searches } else { Vec::new() };
            // One read of the store: what the round applies is of one state of it (#675). Read
            // with whether a model briefs the items (`providers.toml` read anew): sorted by the
            // agent once one does.
            let asked = RoundQuery {
                inbox: inbox_touched.then_some(query),
                searches: searches.iter().map(|(_, query)| query.clone()).collect(),
                views: views_touched,
                view_rows: if views_touched { open_views } else { Vec::new() },
                stored_items: fetched_reads(&touched, fetched_keys, everything),
                reference_context: everything || touched.iter().any(|change| touches_references(change.entity)),
                items: open_item_reads(open, &touched, everything),
                sessions: sessions_touched,
                // Which of them are applied depends on the list read with them: see below.
                subagents: parents
                    .iter()
                    .filter(|(_, due)| *due || everything || sessions_touched)
                    .map(|(key, _)| *key)
                    .collect(),
                windows: windows.iter().map(|(key, read)| (*key, read.window())).collect(),
                // The palette reads its own (#689).
                palette: None,
            };
            let round = engine.round(asked.clone()).await;
            let agents = read_agents(&engine, first_round || everything, &touched).await;
            let missed = everything;
            // A round that could not read the store applied nothing of the changes it took: the
            // next one reads everything again.
            everything = round.is_err();
            first_round = false;
            let applied = bridge.update(cx, |bridge, cx| {
                bridge.apply_agents(agents, cx);
                match round {
                    Ok(round) => bridge.apply_round(round, searches, windows, (&parents, &touched, missed), cx),
                    Err(error) => bridge.apply_failed_round(&asked, &error.to_string(), cx),
                }
                bridge.refresh_git(&touched, missed, cx);
                bridge.refresh_reviews(&touched, missed, cx);
                bridge.refresh_repository_choices(&touched, missed, cx);
            });
            if applied.is_err() {
                return;
            }
            for settled in settling {
                let _ = settled.send(());
            }
        }
    })
}

/// Reads the items the views asked for (`wanted`) and no list holds, by their key: once the asks
/// stop for [`QUIET`], the last [`PER_ROUND`] of them, one at a time (the engine dedups and bounds
/// them too); the others may be asked again. Each item the engine answers with joins the items
/// shown live at once: one stored already (a previous run's, one that left its feed, the pull
/// request an issue number named) publishes no change.
fn follow_wants(
    engine: Arc<Engine>,
    live: Rc<LiveItems>,
    mut wanted: mpsc::UnboundedReceiver<ItemKey>,
    cx: &mut Context<Bridge>,
) -> Task<()> {
    cx.spawn(async move |_, cx| {
        while let Some(first) = wanted.next().await {
            let mut batch = vec![first];
            loop {
                let quiet = std::pin::pin!(cx.background_executor().timer(QUIET));
                match futures::future::select(wanted.next(), quiet).await {
                    Either::Left((Some(key), _)) => batch.push(key),
                    Either::Left((None, _)) => return,
                    Either::Right(_) => break,
                }
            }
            batch.dedup();
            let older = batch.len().saturating_sub(PER_ROUND);
            for key in batch.drain(..older) {
                live.forget_asked(&key);
            }
            let mut found = Vec::new();
            for key in batch {
                match engine.fetch_item(key).await {
                    Ok(Some(item)) => found.push(item),
                    Ok(None) => {}
                    Err(error) => tracing::debug!("an item asked for was not read: {error}"),
                }
            }
            if found.is_empty() {
                continue;
            }
            cx.update(|cx| {
                if live.set_fetched(&found, cx) {
                    live.bump();
                    cx.refresh_windows();
                }
            });
        }
    })
}

/// Adds the changes waiting (each taken by `next`) to `touched`; whether some were missed.
fn drain(mut next: impl FnMut() -> Result<gargouille_engine::Commit, TryRecvError>, touched: &mut Vec<Change>) -> bool {
    let mut missed = false;
    loop {
        match next() {
            Ok(commit) => touched.extend(commit.changes),
            Err(TryRecvError::Lagged(_)) => missed = true,
            Err(_) => return missed,
        }
    }
}

impl Bridge {
    /// Applies what a round read, all of it of one state of the store, in this one update: the
    /// lists and the items they show agree (#675). `searches` are those it read, in its order;
    /// `windows` how each window it read was asked; the sub-agents it read are applied as
    /// [`subagent_reads`] says of the list read with them (`changes`: the open parents, the
    /// round's changes, whether some were missed).
    fn apply_round(
        &mut self,
        round: Round,
        searches: Vec<(WeakEntity<LiveQuery>, InboxQuery)>,
        windows: Vec<(SessionKey, SessionRead)>,
        changes: (&[(SessionKey, bool)], &[Change], bool),
        cx: &mut Context<Self>,
    ) {
        let Round {
            revision,
            inbox,
            searches: found,
            views,
            view_rows,
            stored_items,
            reference_context,
            items,
            sessions,
            subagents,
            windows: read,
            // Never asked (see `follow_changes`).
            palette: _,
        } = round;
        // At `debug`: how long the batch held the main thread, and how much it applied.
        let span = tracing::debug_span!(
            "bridge.apply",
            revision = revision.0,
            changes = changes.1.len(),
            inbox_rows = inbox.as_ref().map_or(0, |inbox| inbox.rows.len()),
            view_rows = view_rows
                .iter()
                .map(|(_, rows)| rows.as_ref().map_or(0, Vec::len))
                .sum::<usize>(),
            items = items.len(),
        );
        let _in = span.enter();
        let fetched = match stored_items {
            Ok(stored) => items_outside(stored, inbox.as_ref()),
            Err(error) => {
                tracing::warn!("cannot read the items read by their key: {error}");
                Vec::new()
            }
        };
        self.apply_inbox(revision, inbox, &fetched, reference_context, cx);
        self.apply_views(revision, views, view_rows, cx);
        for ((search, _), list) in searches.into_iter().zip(found) {
            let _ = search.update(cx, |search, cx| apply_search(&self.engine, search, revision, &list, cx));
        }
        for (key, view) in items {
            if let Some(model) = self.items.get(&key).and_then(WeakEntity::upgrade) {
                model.update(cx, |model, cx| model.apply(revision, view, cx));
            }
        }
        let (parents, touched, missed) = changes;
        let top: Option<HashSet<String>> = match &sessions {
            Some(Ok(summaries)) => Some(summaries.iter().map(|summary| summary.key.0.to_string()).collect()),
            _ => None,
        };
        let applied = subagent_reads(parents, touched, top.as_ref(), missed);
        match sessions {
            Some(Ok(summaries)) => self.apply_session_list(summaries, cx),
            Some(Err(error)) => tracing::warn!("cannot read the sessions: {error}"),
            None => {}
        }
        self.apply_windows(windows.into_iter().map(|(_, how)| how).zip(read).collect(), cx);
        self.apply_subagents(
            subagents
                .into_iter()
                .filter(|(parent, _)| applied.contains(parent))
                .collect(),
            cx,
        );
    }

    /// A round could not read the store at all (`error`): what it read for says so, an item, a
    /// view, a session's window; the lists keep what they show until the next round, which reads
    /// everything again. A part that fails alone is applied to its own model ([`apply_round`]).
    ///
    /// [`apply_round`]: Self::apply_round
    fn apply_failed_round(&mut self, asked: &RoundQuery, error: &str, cx: &mut Context<Self>) {
        tracing::warn!("cannot read what changed: {error}");
        let error = SharedString::from(error.to_owned());
        for key in &asked.items {
            if let Some(model) = self.items.get(key).and_then(WeakEntity::upgrade) {
                model.update(cx, |model, cx| model.set_error(Some(error.clone()), cx));
            }
        }
        for id in &asked.view_rows {
            if let Some(model) = self.open_views.get(id).and_then(WeakEntity::upgrade) {
                model.update(cx, |model, cx| model.set_error(error.clone(), cx));
            }
        }
        for (key, _) in &asked.windows {
            if let Some(model) = self.open_sessions.get(key).and_then(WeakEntity::upgrade) {
                model.update(cx, |model, cx| model.read_failed(error.clone(), cx));
            }
        }
    }
}

impl Bridge {
    /// Applies the inbox's rows and the reference context a round read: the list, and in the
    /// same update the items shown live; texts are marked again when what finds references
    /// changed.
    fn apply_inbox(
        &mut self,
        at: Revision,
        rows: Option<InboxList>,
        fetched: &[gargouille_model::Item],
        context: Option<gargouille_engine::ReferenceContext>,
        cx: &mut Context<Self>,
    ) {
        let mut references = false;
        if let Some(list) = rows
            && self.inbox.update(cx, |inbox, _| inbox.read_at.take(at))
        {
            self.inbox
                .update(cx, |inbox, cx| inbox.set_agent_sorted(list.briefs_on, cx));
            let now = Timestamp::now();
            let rows: Vec<Row> = list
                .rows
                .iter()
                .map(|row| Row::from_inbox(&self.engine, row, now))
                .collect();
            // The items in text change in the frame their rows do.
            let agent = self.inbox.read(cx).agent_sorted();
            references |= self.live.set_rows(&rows, agent, cx);
            self.inbox.update(cx, |inbox, cx| {
                inbox.set_sorting(list.sorting, cx);
                inbox.set(rows, cx);
            });
        }
        // Items read by their key, after the rows: an item the inbox holds shows its row.
        references |= self.live.set_fetched(fetched, cx);
        if let Some(context) = context {
            references |= self.live.set_context(context);
        }
        if references {
            self.live.bump();
            // Texts are marked again, and items learned show, wherever they are drawn.
            cx.refresh_windows();
        }
    }
}

impl Bridge {
    /// Applies the views' list and the open views' items a round read, in the update the inbox's
    /// rows change in.
    fn apply_views(
        &mut self,
        at: Revision,
        views: Option<gargouille_engine::Result<Vec<ViewInfo>>>,
        rows: Vec<(ViewId, gargouille_engine::Result<Vec<ViewRow>>)>,
        cx: &mut Context<Self>,
    ) {
        match views {
            Some(Ok(views)) => self.views.update(cx, |list, cx| list.set(views, cx)),
            Some(Err(error)) => tracing::warn!("cannot read the views: {error}"),
            None => {}
        }
        for (id, read) in rows {
            let Some(model) = self.open_views.get(&id).and_then(WeakEntity::upgrade) else {
                continue;
            };
            let engine = Arc::clone(&self.engine);
            model.update(cx, |model, cx| apply_view(&engine, model, at, read, cx));
        }
    }
}

impl Bridge {
    /// The searches still held, with what each keeps.
    fn open_searches(&self, cx: &App) -> Vec<(WeakEntity<LiveQuery>, InboxQuery)> {
        self.searches
            .iter()
            .filter_map(|weak| Some((weak.clone(), weak.upgrade()?.read(cx).query.clone())))
            .collect()
    }
}

/// Sets what `search` keeps to `list`, read `at`, unless what it shows was read more recently.
fn apply_search(engine: &Engine, search: &mut LiveQuery, at: Revision, list: &InboxList, cx: &mut Context<LiveQuery>) {
    if search.read_at.take(at) {
        let now = Timestamp::now();
        search.set(
            list.rows.iter().map(|row| Row::from_inbox(engine, row, now)).collect(),
            cx,
        );
    }
}

/// Sets what `model`'s view keeps, as `read` (read `at`) says, or why it could not be read;
/// nothing when what it shows was read more recently.
fn apply_view(
    engine: &Engine,
    model: &mut ViewModel,
    at: Revision,
    read: gargouille_engine::Result<Vec<ViewRow>>,
    cx: &mut Context<ViewModel>,
) {
    if !model.read_at.take(at) {
        return;
    }
    match read {
        Ok(rows) => {
            let now = Timestamp::now();
            let items = rows.iter().map(|row| ViewItem::new(engine, row, now)).collect();
            model.set(items, cx);
        }
        Err(error) => model.set_error(error.to_string().into(), cx),
    }
}

impl Bridge {
    /// The open sessions, as a round reads them, and the sessions whose sub-agents it may read
    /// (each with whether its first read is due): the top level's own, a sub-agent's parent's.
    fn open_for_round(&self, cx: &App) -> (Vec<OpenSession>, Vec<(SessionKey, bool)>) {
        let mut parents: Vec<(SessionKey, bool)> = Vec::new();
        let open = self
            .open_sessions
            .iter()
            .filter_map(|(key, model)| {
                let model = model.upgrade()?;
                let model = model.read(cx);
                let due = self.unread_windows.contains(key);
                // A sub-agent's list is its parent's: it is read with it.
                let parent = model.summary().and_then(|summary| summary.parent).unwrap_or(*key);
                match parents.iter_mut().find(|(known, _)| *known == parent) {
                    Some((_, known_due)) => *known_due |= due,
                    None => parents.push((parent, due)),
                }
                Some((*key, due, model.loaded(), model.first_seq()))
            })
            .collect();
        (open, parents)
    }

    /// Applies the agents a round read (`agents.toml`, read beside the store).
    fn apply_agents(
        &mut self,
        agents: Option<gargouille_engine::Result<Vec<gargouille_model::agent::ConfiguredAgent>>>,
        cx: &mut Context<Self>,
    ) {
        let states = &self.states;
        match agents {
            Some(Ok(agents)) => self.sessions.update(cx, |list, cx| list.set_agents(agents, states, cx)),
            Some(Err(error)) => tracing::warn!("cannot read the agents: {error}"),
            None => {}
        }
    }

    /// Applies the sessions' list a round read: each open session of the top level its row.
    fn apply_session_list(&mut self, summaries: Vec<gargouille_model::agent::SessionSummary>, cx: &mut Context<Self>) {
        for (key, model) in &self.open_sessions {
            let Some(model) = model.upgrade() else { continue };
            // A sub-agent is not in the list: its parent's sub-agents say what it is.
            if model.read(cx).is_subagent() {
                continue;
            }
            let summary = summaries.iter().find(|summary| summary.key == *key);
            model.update(cx, |model, cx| model.set_summary(summary, cx));
        }
        let states = &self.states;
        self.sessions.update(cx, |list, cx| list.set(summaries, states, cx));
    }

    /// Applies the open sessions' windows a round read, each as it was asked (`SessionRead`).
    fn apply_windows(&mut self, windows: Vec<(SessionRead, SessionWindow)>, cx: &mut Context<Self>) {
        for (read, window) in windows {
            let SessionWindow {
                key,
                window,
                transcript,
                background,
                home,
            } = window;
            let Some(model) = self.open_sessions.get(&key).and_then(WeakEntity::upgrade) else {
                continue;
            };
            let loaded = model.update(cx, |model, cx| {
                model.read(window);
                match home {
                    Ok(home) => model.set_home(home, cx),
                    Err(error) => tracing::warn!("cannot read where {key}'s references are: {error}"),
                }
                match read {
                    SessionRead::Last => model.apply_last(transcript, cx),
                    SessionRead::From(seq) => model.apply_from(seq, transcript, cx),
                    SessionRead::Head => model.apply_head(transcript, cx),
                }
                match background {
                    Some(Ok(entries)) => model.set_background(entries, cx),
                    Some(Err(error)) => tracing::warn!("cannot read {key}'s background work: {error}"),
                    None => {}
                }
                model.loaded()
            });
            // Its git state is read with its first read.
            if loaded && self.unread_windows.remove(&key) {
                model.update(cx, |model, cx| model.refresh_git(true, cx));
            }
        }
    }

    /// Applies the sub-agents a round read: each parent open shows its own, each sub-agent open
    /// what its parent says of it (gone from its parent's: deleted).
    fn apply_subagents(
        &mut self,
        reads: Vec<(
            SessionKey,
            gargouille_engine::Result<Vec<gargouille_model::agent::SubagentProgress>>,
        )>,
        cx: &mut Context<Self>,
    ) {
        for (parent, read) in reads {
            let children = match read {
                Ok(children) => children,
                Err(error) => {
                    tracing::warn!("cannot read the sub-agents of {parent}: {error}");
                    continue;
                }
            };
            for (key, model) in &self.open_sessions {
                let Some(model) = model.upgrade() else { continue };
                let of_parent = model.read(cx).summary().and_then(|summary| summary.parent) == Some(parent);
                if of_parent {
                    let summary = children
                        .iter()
                        .map(|child| &child.summary)
                        .find(|child| child.key == *key);
                    model.update(cx, |model, cx| model.set_summary(summary, cx));
                }
            }
            if let Some(model) = self.open_sessions.get(&parent).and_then(WeakEntity::upgrade) {
                model.update(cx, |model, cx| model.set_subagents(children, cx));
            }
        }
    }

    /// The open sessions whose row changed (a link offered, linked or dismissed) read their links
    /// again; those with a new snapshot their snapshots too; every one all of it when changes were
    /// missed. Not before its first read, which reads all of it.
    fn refresh_git(&mut self, touched: &[Change], missed: bool, cx: &mut Context<Self>) {
        for (key, model) in &self.open_sessions {
            let name = key.0.to_string();
            let of = |entity: Changed| {
                touched
                    .iter()
                    .any(|change| change.entity == entity && change.key == name)
            };
            let snapshots = missed || of(Changed::Snapshot);
            if (snapshots || of(Changed::Session))
                && !self.unread_windows.contains(key)
                && let Some(model) = model.upgrade()
            {
                model.update(cx, |model, cx| model.refresh_git(snapshots, cx));
            }
        }
    }

    /// A request opened (told, once) or closed.
    fn apply_request(&mut self, request: Request, cx: &mut Context<Self>) {
        match request {
            Request::Asked(interrupt) => {
                if let Interrupt::Asks { session, request, .. } = &interrupt
                    && self.asking.insert(*request, *session).is_none()
                {
                    cx.emit(interrupt);
                    cx.notify();
                }
            }
            Request::Closed(request) => {
                if self.asking.remove(&request).is_some() {
                    cx.notify();
                }
            }
            Request::Over(over) => self.forget_asking(|session| session == over, cx),
        }
    }

    /// Forgets the requests of the sessions `of` holds.
    fn forget_asking(&mut self, of: impl Fn(SessionKey) -> bool, cx: &mut Context<Self>) {
        let before = self.asking.len();
        self.asking.retain(|_, session| !of(*session));
        if self.asking.len() != before {
            cx.notify();
        }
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

    /// What `session`'s agent says it is doing now.
    fn set_state(&mut self, session: SessionKey, state: SessionState, cx: &mut Context<Self>) {
        self.states.insert(session, state.clone());
        if let Some(model) = self.open_sessions.get(&session).and_then(WeakEntity::upgrade) {
            model.update(cx, |model, cx| model.set_state(Some(state), cx));
        }
    }
}

/// A request of an agent's opened or closed, in the order the agents told.
enum Request {
    Asked(Interrupt),
    Closed(RequestId),
    /// The session's turn ended: nothing of it waits any more.
    Over(SessionKey),
}

impl Request {
    /// The request `update` of `session` opens or closes, if it is one.
    fn of(session: SessionKey, update: &Update) -> Option<Self> {
        let asked = |request, ask, what: Option<&str>| {
            Self::Asked(Interrupt::Asks {
                session,
                request,
                ask,
                what: what.unwrap_or_default().to_owned().into(),
            })
        };
        Some(match update {
            Update::PermissionRequested(request) => {
                let what = request
                    .title
                    .as_deref()
                    .or_else(|| request.tool_call.as_ref().and_then(|call| call.title.as_deref()))
                    .or_else(|| request.command.as_ref().map(|command| command.command.as_str()));
                asked(request.id, Ask::Permission, what)
            }
            Update::QuestionAsked(question) => asked(question.id, Ask::Question, Some(&question.message)),
            Update::RequestClosed { id, .. } => Self::Closed(*id),
            _ => return None,
        })
    }
}

/// Follows what the agents say they are doing: the sessions' rows and open sessions show it.
/// When some of what they said was missed, what the sessions said to run or wait is read again.
/// What they ask the user in a session is told once per request, and counted until closed.
fn follow_agent_events(engine: &Engine, cx: &mut Context<Bridge>) -> Task<()> {
    let mut events = engine.agent_events();
    cx.spawn(async move |bridge, cx| {
        loop {
            let mut states = Vec::new();
            let mut requests = Vec::new();
            let mut take = |event: gargouille_model::agent::SessionEvent| {
                let Some(session) = event.session else { return };
                if let Update::State(state) = &*event.update {
                    if matches!(state, SessionState::Idle { .. }) {
                        requests.push(Request::Over(session));
                    }
                    states.push((session, state.clone()));
                } else if let Some(request) = Request::of(session, &event.update) {
                    requests.push(request);
                }
            };
            let mut missed = false;
            match events.recv().await {
                Ok(event) => take(event),
                Err(RecvError::Lagged(_)) => missed = true,
                Err(RecvError::Closed) => return,
            }
            // What arrived meanwhile is applied together.
            loop {
                match events.try_recv() {
                    Ok(event) => take(event),
                    Err(TryRecvError::Lagged(_)) => missed = true,
                    Err(_) => break,
                }
            }
            if states.is_empty() && requests.is_empty() && !missed {
                continue;
            }
            let applied = bridge.update(cx, |bridge, cx| {
                for request in requests {
                    bridge.apply_request(request, cx);
                }
                let told: HashSet<SessionKey> = states.iter().map(|(session, _)| *session).collect();
                for (session, state) in states {
                    bridge.set_state(session, state, cx);
                }
                let states = &bridge.states;
                bridge.sessions.update(cx, |list, cx| list.states_changed(states, cx));
                // A turn's end may be among what was missed: the sessions still said to run or
                // wait, and told nothing since, are read again.
                let stale: Vec<(SessionKey, SessionState)> = if missed {
                    bridge
                        .states
                        .iter()
                        .filter(|(session, state)| {
                            !told.contains(session)
                                && matches!(state, SessionState::Running | SessionState::RequiresAction)
                        })
                        .map(|(session, state)| (*session, state.clone()))
                        .collect()
                } else {
                    Vec::new()
                };
                // Their closing may be among what was missed too: every session's requests still
                // counted are read again, whatever it told since.
                let asked: HashMap<SessionKey, Vec<RequestId>> = if missed {
                    bridge
                        .asking
                        .iter()
                        .fold(HashMap::new(), |mut asked, (request, session)| {
                            asked.entry(*session).or_insert_with(Vec::new).push(*request);
                            asked
                        })
                } else {
                    HashMap::new()
                };
                (stale, asked, Arc::clone(&bridge.engine))
            });
            let Ok((stale, asked, engine)) = applied else { return };
            for (session, was) in stale {
                let Ok(read) = bridge.update(cx, |_, cx| resync_state(&engine, session, was, cx)) else {
                    return;
                };
                read.await;
            }
            for (session, requests) in asked {
                let Ok(read) = bridge.update(cx, |_, cx| resync_asking(&engine, session, requests, cx)) else {
                    return;
                };
                read.await;
            }
        }
    })
}

/// Reads again what session `session`, said to be `was`, is doing, after its events were missed:
/// its transcript says whether it waits for the user; otherwise what it does is not known (a turn
/// that still runs says so with its next event). Nothing changes when the session told something
/// meanwhile.
fn resync_state(engine: &Engine, session: SessionKey, was: SessionState, cx: &mut Context<Bridge>) -> Task<()> {
    let read = engine.session_window(session, Window::Last(TRANSCRIPT_PAGE));
    cx.spawn(async move |bridge, cx| {
        let Ok(Some(transcript)) = read.await else { return };
        let waits = transcript.entries.iter().any(|entry| {
            matches!(
                entry.entry,
                gargouille_model::agent::Entry::Permission {
                    answer: None,
                    closed: None,
                    ..
                } | gargouille_model::agent::Entry::Question {
                    answer: None,
                    closed: None,
                    ..
                }
            )
        });
        let state = if waits {
            SessionState::RequiresAction
        } else {
            SessionState::Unknown
        };
        let _ = bridge.update(cx, |bridge, cx| {
            if bridge.states.get(&session) == Some(&was) {
                if !waits {
                    // What it asked was closed meanwhile, unseen.
                    bridge.forget_asking(|asking| asking == session, cx);
                }
                bridge.set_state(session, state, cx);
                let states = &bridge.states;
                bridge.sessions.update(cx, |list, cx| list.states_changed(states, cx));
            }
        });
    })
}

/// Reads again what session `session` asked (`requests`, counted when its events were missed):
/// those its transcript says are answered or closed are no longer counted. One it does not show
/// so (not written yet, or out of the page read) stays, until it closes or its turn ends.
fn resync_asking(engine: &Engine, session: SessionKey, requests: Vec<RequestId>, cx: &mut Context<Bridge>) -> Task<()> {
    use gargouille_model::agent::Entry;

    let read = engine.session_window(session, Window::Last(TRANSCRIPT_PAGE));
    cx.spawn(async move |bridge, cx| {
        let Ok(Some(transcript)) = read.await else { return };
        let over: HashSet<RequestId> = transcript
            .entries
            .iter()
            .filter_map(|entry| match &entry.entry {
                Entry::Permission {
                    request,
                    answer,
                    closed,
                    ..
                } if answer.is_some() || closed.is_some() => Some(request.id),
                Entry::Question {
                    question,
                    answer,
                    closed,
                } if answer.is_some() || closed.is_some() => Some(question.id),
                _ => None,
            })
            .collect();
        let _ = bridge.update(cx, |bridge, cx| {
            for request in requests.into_iter().filter(|request| over.contains(request)) {
                bridge.apply_request(Request::Closed(request), cx);
            }
        });
    })
}

/// Emits each new item that needs the user, for the window to tell them.
fn follow_interrupts(engine: &Engine, cx: &mut Context<Bridge>) -> Task<()> {
    let mut notifications = engine.notifications();
    cx.spawn(async move |bridge, cx| {
        loop {
            let notification = match notifications.recv().await {
                Ok(notification) => notification,
                // Missed ones are still in the inbox; telling them late is worse than not.
                Err(RecvError::Lagged(_)) => continue,
                Err(RecvError::Closed) => return,
            };
            let interrupt = Interrupt::Item {
                key: notification.key,
                title: notification.title.into(),
            };
            if bridge.update(cx, |_, cx| cx.emit(interrupt)).is_err() {
                return;
            }
        }
    })
}

/// Mirrors the engine's status.
fn follow_status(engine: &Engine, cx: &mut Context<Bridge>) -> Task<()> {
    let mut status = engine.status();
    cx.spawn(async move |bridge, cx| {
        loop {
            let current = status.borrow_and_update().clone();
            let applied = bridge.update(cx, |bridge, cx| {
                bridge.status.update(cx, |sync, cx| {
                    sync.status = current;
                    cx.notify();
                });
            });
            if applied.is_err() || status.changed().await.is_err() {
                return;
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An answer read at an earlier revision than what a model shows is dropped: a first read
    /// made on its own that ends after a round never replaces what the round applied (#675).
    #[test]
    fn an_answer_older_than_what_is_shown_is_dropped() {
        let mut shown = ReadAt::default();
        assert!(shown.take(Revision(5)), "a round at 5");
        assert!(!shown.take(Revision(4)), "a first read at 4, ending after it");
        assert_eq!(shown, ReadAt(Revision(5)));
        assert!(
            shown.take(Revision(5)),
            "the same revision: what the store does not hold changed"
        );
        assert!(shown.take(Revision(6)));
    }

    fn transcript(key: i64, from_seq: Option<i64>) -> Change {
        Change {
            entity: Changed::Transcript,
            key: key.to_string(),
            from_seq,
        }
    }

    fn inbox_row(brief: Option<gargouille_engine::ItemBrief>) -> InboxRow {
        use gargouille_model::{Item, Reason};
        InboxRow {
            item: Item {
                key: ItemKey::change("fake", "example.com", "acme/widget", 1),
                connection: "fake".into(),
                item_type: ItemType::PullRequest,
                title: "Change".into(),
                state: ItemState::Open,
                url: "https://example.com/acme/widget/pull/1".into(),
                author: None,
                author_is_bot: false,
                created_at: None,
                updated_at: Timestamp(1),
                labels: Vec::new(),
                ext: None,
                author_avatar: None,
            },
            care: Care::NeedsMe,
            reason: Some(Reason::ReviewRequested),
            why: None,
            reasons: vec![Reason::ReviewRequested],
            unread: false,
            done: false,
            feeds: Vec::new(),
            by_me: false,
            moved: false,
            brief,
            author_picture: None,
        }
    }

    #[test]
    fn a_rows_reason_is_its_rules_word_else_its_feeds_and_its_line_what_the_model_wrote() {
        use gargouille_engine::{BriefRule, BriefText, ItemBrief};

        let brief = |rule, written: Option<&str>| ItemBrief {
            id: 1,
            rule,
            group: None,
            actions: Vec::new(),
            written: written.map(|title| BriefText {
                title: title.into(),
                body: String::new(),
                why: String::new(),
                model: "m".into(),
            }),
            at: Timestamp(1),
        };
        let said = |row: &InboxRow| {
            let (reason, tone) = facts::reason(row).unwrap();
            let line = row
                .brief
                .as_ref()
                .and_then(|brief| brief.written.as_ref())
                .map(|written| written.title.clone());
            (reason.to_string(), tone, line)
        };
        assert_eq!(said(&inbox_row(None)), ("review requested".into(), Tone::Info, None));
        assert_eq!(
            said(&inbox_row(Some(brief(Some(BriefRule::ApprovalReset), None)))),
            ("re-review".into(), Tone::Warning, None)
        );
        assert_eq!(
            said(&inbox_row(Some(brief(
                Some(BriefRule::ChecksFailed),
                Some("Approve again: one tag moved")
            )))),
            (
                "CI failed".into(),
                Tone::Danger,
                Some("Approve again: one tag moved".into())
            )
        );
        for rule in BriefRule::ALL {
            let key = format!("reason.rule.{}", rule.as_str());
            assert_ne!(crate::text(&key).as_ref(), key, "no text for {key}");
        }
        for reason in gargouille_model::Reason::ALL {
            let key = format!("reason.{}", reason.as_str());
            assert_ne!(crate::text(&key).as_ref(), key, "no text for {key}");
        }
    }

    #[test]
    fn an_open_item_is_read_again_for_its_own_changes_not_its_reviews_drafts() {
        let key = "github:github.com/acme/widget!12";
        let change = |entity| Change {
            entity,
            key: key.to_owned(),
            from_seq: None,
        };
        assert!(touches_item(&change(Changed::Details), key));
        assert!(touches_item(&change(Changed::ItemState), key));
        assert!(touches_item(&change(Changed::Avatars), key), "its people's pictures");
        assert!(!touches_item(&change(Changed::Review), key), "a draft or a file viewed");
        assert!(
            touches_item(&change(Changed::Discussion), key),
            "a comment folded or opened"
        );
        assert!(!touches_item(
            &change(Changed::Details),
            "github:github.com/acme/widget!13"
        ));
    }

    #[test]
    fn a_view_made_or_edited_reads_the_views_again_not_the_inbox() {
        assert!(!touches_inbox(Changed::View), "the inbox does not change with a view");
        assert!(touches_inbox(Changed::Avatars), "its rows show their authors' pictures");
        assert!(touches_views(Changed::View));
        assert!(touches_views(Changed::Feed), "the views read what the inbox does");
        assert!(!touches_views(Changed::Session));
    }

    #[test]
    fn a_comment_folded_or_opened_reads_neither_the_inbox_nor_the_views() {
        assert!(
            !touches_inbox(Changed::Discussion),
            "no bearing on attention or sorting"
        );
        assert!(!touches_views(Changed::Discussion), "nor on what a view lists");
    }

    #[test]
    fn what_reviews_say_has_its_words_and_lists_change_with_details() {
        use gargouille_engine::Why;

        for why in [
            Why::ReviewRequested,
            Why::ReviewNoLongerPending,
            Why::WaitingOnReviewers,
            Why::ApprovalReset,
        ] {
            for key in [
                format!("reason.{}", why.as_str()),
                format!("views.reason.{}", why.as_str()),
            ] {
                assert_ne!(crate::text(&key).as_ref(), key, "no text for {key}");
            }
        }
        assert!(touches_inbox(Changed::Details), "the rules read an item's reviews");
        assert!(
            touches_inbox(Changed::Models),
            "sorted by the agent once a model briefs"
        );
        // A missing text is its key: what the loop above looks for.
        assert_eq!(crate::text("reason.nope").as_ref(), "reason.nope");
    }

    #[test]
    fn an_open_session_reads_only_from_the_first_entry_changed() {
        let (one, two, three) = (SessionKey(1), SessionKey(2), SessionKey(3));
        let open = [
            (one, false, true, Some(40)),
            (two, true, false, None),
            (three, false, false, None),
        ];
        let touched = [
            transcript(1, Some(52)),
            transcript(1, Some(47)),
            transcript(1, None),
            transcript(3, Some(1)),
        ];
        let mut reads = session_reads(&open, &touched, false);
        reads.sort_by_key(|(key, _)| *key);
        assert!(
            matches!(reads[0], (key, SessionRead::From(47)) if key == one),
            "{reads:?}"
        );
        assert!(
            matches!(reads[1], (key, SessionRead::Last) if key == two),
            "its first read"
        );
        assert_eq!(reads.len(), 2, "not read yet, and not due: nothing");
        // Before what it holds: from what it holds; missed changes: all it holds.
        let reads = session_reads(&open[..1], &[transcript(1, Some(3))], false);
        assert!(matches!(reads[0].1, SessionRead::From(40)));
        let reads = session_reads(&open[..1], &[], true);
        assert!(matches!(reads[0].1, SessionRead::From(40)));
        assert_eq!(session_reads(&open[..1], &[], false), []);
        // A change of its row alone (config options, usage…): its row only.
        let reads = session_reads(&open[..1], &[transcript(1, None)], false);
        assert_eq!(reads, [(one, SessionRead::Head)]);
    }

    #[test]
    fn sub_agents_are_read_when_their_list_may_have_changed() {
        let (parent, other) = (SessionKey(1), SessionKey(2));
        let parents = [(parent, false), (other, true)];
        let session = |key: &str| Change {
            entity: Changed::Session,
            key: key.into(),
            from_seq: None,
        };
        let top: HashSet<String> = ["1".to_owned(), "2".to_owned()].into();
        // Not read again: only a first read.
        assert_eq!(subagent_reads(&parents, &[], None, false), [other]);
        // A session of the top level changed: its own.
        assert_eq!(
            subagent_reads(&parents, &[session("1")], Some(&top), false),
            [parent, other]
        );
        assert_eq!(
            subagent_reads(&[(parent, false)], &[session("2")], Some(&top), false),
            []
        );
        // A sub-agent changed: every parent's.
        assert_eq!(
            subagent_reads(&[(parent, false)], &[session("9")], Some(&top), false),
            [parent]
        );
        assert_eq!(subagent_reads(&[(parent, false)], &[], Some(&top), true), [parent]);
        // Changes were missed and the list could not be read: every one's all the same.
        assert_eq!(subagent_reads(&parents, &[], None, true), [parent, other]);
    }
}
