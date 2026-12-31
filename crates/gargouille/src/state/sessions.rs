//! Sessions with coding agents, as the views read them: the list of sessions (plain rows) and
//! each open session (one shared entity), kept current by the bridge.
//!
//! An open session holds a window of its transcript: its last entries first, earlier ones as the
//! user scrolls up ([`SessionModel::load_before`]), and, on each change the engine publishes, the
//! entries from the first one that changed on ([`SessionModel::apply_from`]): never the whole
//! transcript again.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use gargouille_engine::Engine;
use gargouille_model::agent::{
    BackgroundWork, Command, ConfigOption, ConfiguredAgent, PlanEntry, SessionAbout, SessionKey, SessionLink,
    SessionState, SessionStatus, SessionSummary, Snapshot, SnapshotPoint, StartSteps, StopReason, SubagentProgress,
    SubagentState, SubagentStop, Transcript, TranscriptEntry, TurnError, Usage, Window, Worktree,
};
use gargouille_model::{Container, ItemKey, Timestamp};
use gpui_kit::{AppContext as _, Context, SharedString, Task};

use super::git::{DiffPair, DiffRead, files};

/// How many entries an open transcript reads at first, and each time the user scrolls to its top.
pub const TRANSCRIPT_PAGE: usize = 50;

/// How many reads an open session remembers ([`SessionModel::windows_read`]).
const READS_KEPT: usize = 64;

/// How many diffs an open session keeps (each up to 32 MiB of patch).
const DIFFS_KEPT: usize = 8;

/// One session in a list, ready to draw: strings converted once, here, not in `render`.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionRow {
    /// The session.
    pub key: SessionKey,
    /// Its title: the user's, the agent's, or what it is about.
    pub title: SharedString,
    /// Its agent's name.
    pub agent: SharedString,
    /// Its agent's id.
    pub agent_id: String,
    /// The last part of its folder.
    pub folder: SharedString,
    /// The item it is about.
    pub about: Option<ItemKey>,
    /// Open, detached or closed.
    pub status: SessionStatus,
    /// What the agent is doing, as it last said; `None` until it says (and for a session not open).
    pub state: Option<SessionState>,
    /// How many pieces of work it runs in the background, as its agent last listed them (ACP
    /// v2); 0 when nothing runs, when the agent does not tell, and for a session not open.
    pub background: usize,
    /// The agent's last turn was not seen.
    pub unread: bool,
    /// Marked done.
    pub done: bool,
    /// When it was created.
    pub created_at: Timestamp,
    /// The items linked to it, by item.
    pub linked: Vec<ItemKey>,
}

impl SessionRow {
    /// Whether its agent works now: its turn runs or waits for the user, or work of it runs in
    /// the background.
    #[must_use]
    pub fn working(&self) -> bool {
        self.status == SessionStatus::Open
            && (matches!(self.state, Some(SessionState::Running | SessionState::RequiresAction)) || self.background > 0)
    }

    fn new(
        engine: &Engine,
        summary: &SessionSummary,
        agents: &HashMap<String, String>,
        state: Option<&SessionState>,
    ) -> Self {
        let about = summary.about.as_ref().map(|SessionAbout::Item(key)| key.clone());
        Self {
            key: summary.key,
            title: title(engine, summary).into(),
            agent: agents
                .get(&summary.agent)
                .cloned()
                .unwrap_or_else(|| summary.agent.clone())
                .into(),
            agent_id: summary.agent.clone(),
            folder: folder_name(&summary.folder).into(),
            about,
            status: summary.status,
            state: (summary.status == SessionStatus::Open)
                .then(|| state.cloned())
                .flatten(),
            background: background_count(summary),
            unread: summary.unread,
            done: summary.done_at.is_some(),
            created_at: summary.created_at,
            linked: summary.linked.clone(),
        }
    }
}

/// How many pieces of work session `summary` runs in the background, as its agent last listed
/// them: 0 for a session not open (no agent runs for it).
#[must_use]
pub fn background_count(summary: &SessionSummary) -> usize {
    if summary.status != SessionStatus::Open {
        return 0;
    }
    summary.background.as_ref().map_or(0, Vec::len)
}

/// What a session is called: the user's title, the agent's, what it is about (as `engine`'s
/// sources write it), or its number.
#[must_use]
pub fn title(engine: &Engine, summary: &SessionSummary) -> String {
    if let Some(title) = summary.shown_title().filter(|title| !title.trim().is_empty()) {
        return title.to_owned();
    }
    match &summary.about {
        Some(SessionAbout::Item(key)) => {
            rust_i18n::t!("session.title.about", item = engine.reference(key)).into_owned()
        }
        None => rust_i18n::t!("session.title.untitled", number = summary.key.0).into_owned(),
    }
}

/// The last part of `folder`, as a list shows it.
fn folder_name(folder: &Path) -> String {
    folder.file_name().map_or_else(
        || folder.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
}

/// Among `agents`, `chosen` when it is one of them; otherwise the default one, or the first.
#[must_use]
pub fn agent_for<'a>(agents: &'a [ConfiguredAgent], chosen: Option<&str>) -> Option<&'a ConfiguredAgent> {
    chosen
        .and_then(|id| agents.iter().find(|agent| agent.id == id))
        .or_else(|| agents.iter().find(|agent| agent.is_default))
        .or_else(|| agents.first())
}

/// The sessions with agents (sub-agents' apart), most recently changed first, and the configured
/// agents. Views observe it.
#[derive(Debug)]
pub struct SessionList {
    /// How the items sessions are about are written in their titles.
    engine: Arc<Engine>,
    rows: Vec<SessionRow>,
    summaries: Vec<SessionSummary>,
    agents: Vec<ConfiguredAgent>,
    loaded: bool,
}

impl SessionList {
    /// Nothing read yet, on `engine`.
    #[must_use]
    pub fn new(engine: Arc<Engine>) -> Self {
        Self {
            engine,
            rows: Vec::new(),
            summaries: Vec::new(),
            agents: Vec::new(),
            loaded: false,
        }
    }

    /// Its rows, in order.
    #[must_use]
    pub fn rows(&self) -> &[SessionRow] {
        &self.rows
    }

    /// The session of item `item`: the latest about it (one session per item).
    #[must_use]
    pub fn latest_about(&self, item: &ItemKey) -> Option<SessionKey> {
        self.rows
            .iter()
            .find(|row| row.about.as_ref() == Some(item))
            .map(|row| row.key)
    }

    /// The session that covers item `item` without being about it: the latest linked to it
    /// (started with it among others, or it was linked to it later).
    #[must_use]
    pub fn latest_linking(&self, item: &ItemKey) -> Option<SessionKey> {
        self.linking(item, None).next().map(|row| row.key)
    }

    /// The sessions linked to item `item`, but `besides` (the one its tab shows): those started
    /// with it among others, those it was linked to; in the list's order.
    pub fn linking<'a>(
        &'a self,
        item: &'a ItemKey,
        besides: Option<SessionKey>,
    ) -> impl Iterator<Item = &'a SessionRow> {
        self.rows
            .iter()
            .filter(move |row| Some(row.key) != besides && row.linked.contains(item))
    }

    /// The session `key`, as stored.
    #[must_use]
    pub fn summary(&self, key: SessionKey) -> Option<&SessionSummary> {
        self.summaries.iter().find(|summary| summary.key == key)
    }

    /// The configured agents: Gargouille's own and the user's.
    #[must_use]
    pub fn agents(&self) -> &[ConfiguredAgent] {
        &self.agents
    }

    /// The agent a session starts with: `chosen`, when it is configured; otherwise the default
    /// one. None until the agents are read.
    #[must_use]
    pub fn agent_for(&self, chosen: Option<&str>) -> Option<&ConfiguredAgent> {
        agent_for(&self.agents, chosen)
    }

    /// The folder of the session changed last: where a new one starts by default.
    #[must_use]
    pub fn last_folder(&self) -> Option<&Path> {
        self.summaries.first().map(|summary| summary.folder.as_path())
    }

    /// Whether it was read once (before that, it is loading, not empty).
    #[must_use]
    pub fn loaded(&self) -> bool {
        self.loaded
    }

    fn names(&self) -> HashMap<String, String> {
        self.agents
            .iter()
            .map(|agent| (agent.id.clone(), agent.name.clone()))
            .collect()
    }

    pub(super) fn set_agents(
        &mut self,
        agents: Vec<ConfiguredAgent>,
        states: &HashMap<SessionKey, SessionState>,
        cx: &mut Context<Self>,
    ) {
        if self.agents != agents {
            self.agents = agents;
            self.rebuild(states);
            cx.notify();
        }
    }

    pub(super) fn set(
        &mut self,
        summaries: Vec<SessionSummary>,
        states: &HashMap<SessionKey, SessionState>,
        cx: &mut Context<Self>,
    ) {
        let first = !self.loaded;
        self.loaded = true;
        self.summaries = summaries;
        if self.rebuild(states) || first {
            cx.notify();
        }
    }

    /// The agents' states changed: the rows say so.
    pub(super) fn states_changed(&mut self, states: &HashMap<SessionKey, SessionState>, cx: &mut Context<Self>) {
        if self.rebuild(states) {
            cx.notify();
        }
    }

    /// Rows from the summaries; whether they changed.
    fn rebuild(&mut self, states: &HashMap<SessionKey, SessionState>) -> bool {
        let names = self.names();
        let rows: Vec<SessionRow> = self
            .summaries
            .iter()
            .map(|summary| SessionRow::new(&self.engine, summary, &names, states.get(&summary.key)))
            .collect();
        if rows == self.rows {
            return false;
        }
        self.rows = rows;
        true
    }
}

/// A session's git state, as last read.
#[derive(Default)]
struct Git {
    /// Where it works in git, once read (it never changes).
    worktree: Option<Worktree>,
    worktree_read: bool,
    /// Its snapshots, in order, as last read.
    snapshots: Vec<Snapshot>,
    /// The items linked to it, offered or dismissed, as last read.
    links: Vec<SessionLink>,
    /// Its git state being read; read again once done when asked meanwhile (with its
    /// snapshots, when that one asked for them).
    reading: Option<Task<()>>,
    again: Option<bool>,
    /// The diffs between two points, each read once (those to now read again once a snapshot
    /// is taken, or when the user asks).
    diffs: Vec<(DiffPair, DiffRead)>,
    /// The diffs on their way, by pair.
    diff_tasks: Vec<(DiffPair, Task<()>)>,
    /// The diffs it read, oldest first (the last few).
    diff_reads: Vec<DiffPair>,
}

/// A session open in a tab: shared by every view showing it, kept current by the bridge.
pub struct SessionModel {
    key: SessionKey,
    engine: Arc<Engine>,
    summary: Option<SessionSummary>,
    entries: Vec<TranscriptEntry>,
    /// Whether entries older than the first ones read may exist.
    more_before: bool,
    /// How its first message started it, when one did.
    start: Option<StartSteps>,
    /// The steps of the checklist it is on.
    plan: Vec<PlanEntry>,
    loaded: bool,
    deleted: bool,
    state: Option<SessionState>,
    error: Option<SharedString>,
    reads: Vec<Window>,
    paging: Option<Task<()>>,
    /// Its config options, in the agent's order, as it last told.
    config_options: Vec<ConfigOption>,
    /// The slash commands its agent last offered.
    commands: Vec<Command>,
    /// How full its context is and what it cost, when the agent said.
    usage: Option<Usage>,
    /// Its sub-agents, in the order it announced them; `None` until read.
    subagents: Option<Vec<SubagentProgress>>,
    /// The tool calls and terminals its background list names, as last read.
    background: Vec<TranscriptEntry>,
    /// Where its texts' bare references are read, once read, when there is one place.
    home: Option<Container>,
    /// Where it works in git, its snapshots and links, its diffs.
    git: Git,
}

impl std::fmt::Debug for SessionModel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionModel")
            .field("key", &self.key)
            .field("entries", &self.entries.len())
            .field("more_before", &self.more_before)
            .field("state", &self.state)
            .finish_non_exhaustive()
    }
}

impl SessionModel {
    pub(super) fn new(key: SessionKey, engine: Arc<Engine>, summary: Option<SessionSummary>) -> Self {
        Self {
            key,
            engine,
            summary,
            entries: Vec::new(),
            more_before: false,
            start: None,
            plan: Vec::new(),
            loaded: false,
            deleted: false,
            state: None,
            error: None,
            reads: Vec::new(),
            paging: None,
            config_options: Vec::new(),
            commands: Vec::new(),
            usage: None,
            subagents: None,
            background: Vec::new(),
            home: None,
            git: Git::default(),
        }
    }

    /// The session.
    #[must_use]
    pub fn key(&self) -> SessionKey {
        self.key
    }

    /// The session as stored; `None` until read.
    #[must_use]
    pub fn summary(&self) -> Option<&SessionSummary> {
        self.summary.as_ref()
    }

    /// The entries read, in order: the last ones, and earlier ones as the user scrolled up.
    #[must_use]
    pub fn entries(&self) -> &[TranscriptEntry] {
        &self.entries
    }

    /// How its first message started it, step by step; `None` when none did, or before it is read.
    #[must_use]
    pub fn start(&self) -> Option<&StartSteps> {
        self.start.as_ref()
    }

    /// Whether entries before the first ones read may exist.
    #[must_use]
    pub fn more_before(&self) -> bool {
        self.more_before
    }

    /// Whether its transcript was read once.
    #[must_use]
    pub fn loaded(&self) -> bool {
        self.loaded
    }

    /// Whether earlier entries are being read.
    #[must_use]
    pub fn paging(&self) -> bool {
        self.paging.is_some()
    }

    /// Whether [`load_before`](Self::load_before) would read entries now: there may be some
    /// before the first ones it holds, and it is not reading them already.
    #[must_use]
    pub fn can_load_before(&self) -> bool {
        self.more_before && self.paging.is_none() && self.loaded && !self.entries.is_empty()
    }

    /// Whether the session was deleted (or is not stored).
    #[must_use]
    pub fn deleted(&self) -> bool {
        self.deleted
    }

    /// What its agent is doing, as it last said; `None` until it says, and while it is not open.
    /// A sub-agent's is what its parent last said about it, when it said.
    #[must_use]
    pub fn state(&self) -> Option<SessionState> {
        let summary = self.summary.as_ref();
        if summary.is_some_and(|summary| summary.status != SessionStatus::Open) {
            return None;
        }
        summary
            .and_then(|summary| summary.subagent.as_ref())
            .and_then(|subagent| subagent.state.as_ref())
            .map(subagent_state)
            .or_else(|| self.state.clone())
    }

    /// Whether it is a sub-agent's session: it takes no prompt, and is not closed or resumed
    /// on its own.
    #[must_use]
    pub fn is_subagent(&self) -> bool {
        self.summary.as_ref().is_some_and(|summary| summary.parent.is_some())
    }

    /// The steps of the checklist it is on ([`Transcript::plan`]); empty without one.
    #[must_use]
    pub fn plan(&self) -> &[PlanEntry] {
        &self.plan
    }

    /// Its config options, in the agent's order, as the agent last told.
    #[must_use]
    pub fn config_options(&self) -> &[ConfigOption] {
        &self.config_options
    }

    /// The slash commands its agent last offered (a sub-agent's are for display only).
    #[must_use]
    pub fn commands(&self) -> &[Command] {
        &self.commands
    }

    /// How full its context is and what it cost so far, when the agent said.
    #[must_use]
    pub fn usage(&self) -> Option<&Usage> {
        self.usage.as_ref()
    }

    /// Its sub-agents, in the order it announced them; `None` until read.
    #[must_use]
    pub fn subagents(&self) -> Option<&[SubagentProgress]> {
        self.subagents.as_deref()
    }

    /// What it runs in the background, as its agent last listed it (ACP v2): `None` when the
    /// agent does not report it, which never says that nothing runs.
    #[must_use]
    pub fn background(&self) -> Option<&[BackgroundWork]> {
        self.summary.as_ref()?.background.as_deref()
    }

    /// The entries of the tool calls and terminals its background list names, as last read.
    #[must_use]
    pub fn background_entries(&self) -> &[TranscriptEntry] {
        &self.background
    }

    /// Where its texts' bare references (`#12`) are read: the only repository it was started
    /// with; `None` when there is none or several, and until read.
    #[must_use]
    pub fn home(&self) -> Option<&Container> {
        self.home.as_ref()
    }

    /// Where it works in git; `None` when it works in no worktree, or before it is read.
    #[must_use]
    pub fn worktree(&self) -> Option<&Worktree> {
        self.git.worktree.as_ref()
    }

    /// Its snapshots, in order, as last read: one per turn (or batch of background work) that
    /// changed its worktree.
    #[must_use]
    pub fn snapshots(&self) -> &[Snapshot] {
        &self.git.snapshots
    }

    /// The pull and merge requests linked to it, offered for linking, or dismissed, as last
    /// read.
    #[must_use]
    pub fn links(&self) -> &[SessionLink] {
        &self.git.links
    }

    /// The diffs it read, oldest first (the last few): each pair once, but those to now, read
    /// again once a snapshot is taken or when the user asks.
    #[must_use]
    pub fn diffs_read(&self) -> &[DiffPair] {
        &self.git.diff_reads
    }

    /// The diff from `from` to `to`, as read; asked for now when it was not (it comes as a
    /// change of the model: [`DiffRead::Reading`] meanwhile).
    pub fn diff(&mut self, from: SnapshotPoint, to: SnapshotPoint, cx: &mut Context<Self>) -> DiffRead {
        let pair = (from, to);
        if let Some((_, read)) = self.git.diffs.iter().find(|(known, _)| *known == pair) {
            return read.clone();
        }
        if self.git.diff_reads.len() == READS_KEPT {
            self.git.diff_reads.remove(0);
        }
        self.git.diff_reads.push(pair);
        // A few kept: one dropped is read again when asked for.
        if self.git.diffs.len() == DIFFS_KEPT {
            let (dropped, _) = self.git.diffs.remove(0);
            self.git.diff_tasks.retain(|(pair, _)| *pair != dropped);
        }
        self.git.diffs.push((pair, DiffRead::Reading));
        let read = self.engine.snapshot_diff(self.key, from, to);
        let task = cx.spawn(async move |model, cx| {
            let read = match read.await {
                // Split by file away from the main thread: a patch may be large.
                Ok(patch) => DiffRead::Read(cx.background_spawn(async move { files(&patch) }).await.into()),
                Err(error) => DiffRead::failed(&error),
            };
            let _ = model.update(cx, |model, cx| {
                model.git.diff_tasks.retain(|(known, _)| *known != pair);
                // Still wanted: not dropped meanwhile by a new snapshot.
                if let Some((_, held)) = model.git.diffs.iter_mut().find(|(known, _)| *known == pair)
                    && *held == DiffRead::Reading
                {
                    *held = read;
                    cx.notify();
                }
            });
        });
        self.git.diff_tasks.push((pair, task));
        DiffRead::Reading
    }

    /// The diffs to now, and those that could not be read, are read again when next asked for;
    /// the snapshots and links now.
    pub fn refresh_now(&mut self, cx: &mut Context<Self>) {
        self.forget_now();
        self.git.diffs.retain(|(_, read)| !matches!(read, DiffRead::Failed(_)));
        self.refresh_git(true, cx);
        cx.notify();
    }

    /// Forgets the diffs to now (and those on their way).
    fn forget_now(&mut self) {
        let to_now = |pair: &DiffPair| pair.0 == SnapshotPoint::Now || pair.1 == SnapshotPoint::Now;
        self.git.diffs.retain(|(pair, _)| !to_now(pair));
        self.git.diff_tasks.retain(|(pair, _)| !to_now(pair));
    }

    /// Reads where it works in git (once), the items linked to it, and with `snapshots` its
    /// snapshots (the engine says when one is taken: [`Changed::Snapshot`]). One read at a time:
    /// one asked meanwhile follows it.
    ///
    /// [`Changed::Snapshot`]: gargouille_engine::Changed::Snapshot
    pub fn refresh_git(&mut self, snapshots: bool, cx: &mut Context<Self>) {
        if self.git.reading.is_some() {
            self.git.again = Some(self.git.again.unwrap_or(false) || snapshots);
            return;
        }
        let (engine, key) = (Arc::clone(&self.engine), self.key);
        let (read, known) = (self.git.worktree_read, self.git.worktree.clone());
        self.git.reading = Some(cx.spawn(async move |model, cx| {
            let worktree = if read { Ok(known) } else { engine.worktree(key).await };
            let links = engine.session_links(key).await;
            let read = match &worktree {
                Ok(Some(_)) if snapshots => Some(engine.snapshots(key).await),
                _ => None,
            };
            let _ = model.update(cx, |model, cx| {
                model.git.reading = None;
                model.apply_git(worktree, links, read, cx);
                if let Some(snapshots) = model.git.again.take() {
                    model.refresh_git(snapshots, cx);
                }
            });
        }));
    }

    /// What a read of its git state brought.
    fn apply_git(
        &mut self,
        worktree: gargouille_engine::Result<Option<Worktree>>,
        links: gargouille_engine::Result<Vec<SessionLink>>,
        snapshots: Option<gargouille_engine::Result<Vec<Snapshot>>>,
        cx: &mut Context<Self>,
    ) {
        let mut changed = false;
        match worktree {
            Ok(worktree) if !self.git.worktree_read => {
                self.git.worktree = worktree;
                self.git.worktree_read = true;
                changed = true;
            }
            Ok(_) => {}
            // Read again next time.
            Err(error) => tracing::warn!("cannot read where {} works: {error}", self.key),
        }
        match links {
            Ok(links) if links != self.git.links => {
                self.git.links = links;
                changed = true;
            }
            Ok(_) => {}
            Err(error) => tracing::warn!("cannot read {}'s links: {error}", self.key),
        }
        match snapshots {
            Some(Ok(snapshots)) if snapshots != self.git.snapshots => {
                self.git.snapshots = snapshots;
                // Now is another state of the worktree.
                self.forget_now();
                changed = true;
            }
            Some(Err(error)) => tracing::warn!("cannot read {}'s snapshots: {error}", self.key),
            _ => {}
        }
        if changed {
            cx.notify();
        }
    }

    /// Why its transcript could not be read.
    #[must_use]
    pub fn error(&self) -> Option<&SharedString> {
        self.error.as_ref()
    }

    /// The windows of its transcript it read, oldest first (the last few): its first read, the
    /// pages before it, the entries from a change on. Never the whole transcript.
    #[must_use]
    pub fn windows_read(&self) -> &[Window] {
        &self.reads
    }

    /// Reads the entries before the first ones it holds, when there may be some and it is not
    /// reading them already; whether it reads them now.
    pub fn load_before(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.can_load_before() {
            return false;
        }
        let Some(first) = self.entries.first().map(|entry| entry.seq) else {
            return false;
        };
        let window = Window::Before {
            seq: first,
            count: TRANSCRIPT_PAGE,
        };
        self.read(window);
        let read = self.engine.session_window(self.key, window);
        self.paging = Some(cx.spawn(async move |model, cx| {
            let read = read.await;
            let _ = model.update(cx, |model, cx| {
                model.paging = None;
                match read {
                    Ok(Some(transcript)) => model.prepend(transcript.entries),
                    Ok(None) => model.deleted = true,
                    Err(error) => model.error = Some(error.to_string().into()),
                }
                cx.notify();
            });
        }));
        cx.notify();
        true
    }

    /// Notes a read, for [`SessionModel::windows_read`].
    pub(super) fn read(&mut self, window: Window) {
        if self.reads.len() == READS_KEPT {
            self.reads.remove(0);
        }
        self.reads.push(window);
    }

    /// The first ones held, for a read after missed changes.
    pub(super) fn first_seq(&self) -> Option<i64> {
        self.entries.first().map(|entry| entry.seq)
    }

    /// The first read: its last entries.
    pub(super) fn apply_last(&mut self, read: gargouille_engine::Result<Option<Transcript>>, cx: &mut Context<Self>) {
        match read {
            Ok(Some(mut transcript)) => {
                self.more_before = transcript.entries.len() >= TRANSCRIPT_PAGE;
                self.entries = std::mem::take(&mut transcript.entries);
                self.head(transcript);
                self.loaded = true;
                self.error = None;
            }
            Ok(None) => {
                self.loaded = true;
                self.deleted = true;
            }
            Err(error) => self.error = Some(error.to_string().into()),
        }
        cx.notify();
    }

    /// A read of its window failed: why, until one does not (a first read is tried again next
    /// round).
    pub(super) fn read_failed(&mut self, error: SharedString, cx: &mut Context<Self>) {
        self.error = Some(error);
        cx.notify();
    }

    /// The entries from `from` on, read after a change: they replace those it holds from there
    /// (an entry removed is gone).
    pub(super) fn apply_from(
        &mut self,
        from: i64,
        read: gargouille_engine::Result<Option<Transcript>>,
        cx: &mut Context<Self>,
    ) {
        match read {
            Ok(Some(mut transcript)) => {
                let keep = self.entries.partition_point(|entry| entry.seq < from);
                self.entries.truncate(keep);
                self.entries.append(&mut transcript.entries);
                self.head(transcript);
                self.error = None;
            }
            Ok(None) => self.deleted = true,
            Err(error) => self.error = Some(error.to_string().into()),
        }
        cx.notify();
    }

    /// What the session's row says, read after a change of it alone (its config options,
    /// commands, usage, background list): its entries stay.
    pub(super) fn apply_head(&mut self, read: gargouille_engine::Result<Option<Transcript>>, cx: &mut Context<Self>) {
        match read {
            Ok(Some(transcript)) => {
                self.head(transcript);
                self.error = None;
            }
            Ok(None) => self.deleted = true,
            Err(error) => self.error = Some(error.to_string().into()),
        }
        cx.notify();
    }

    /// The session's row from a read of its transcript.
    fn head(&mut self, transcript: Transcript) {
        self.summary = Some(transcript.summary);
        self.start = transcript.start;
        self.plan = transcript.plan;
        self.config_options = transcript.config_options;
        self.commands = transcript.commands;
        self.usage = transcript.usage;
    }

    /// Its sub-agents, as read.
    pub(super) fn set_subagents(&mut self, subagents: Vec<SubagentProgress>, cx: &mut Context<Self>) {
        if self.subagents.as_ref() != Some(&subagents) {
            self.subagents = Some(subagents);
            cx.notify();
        }
    }

    /// Where its texts' bare references are read, as read.
    pub(super) fn set_home(&mut self, home: Option<Container>, cx: &mut Context<Self>) {
        if self.home != home {
            self.home = home;
            cx.notify();
        }
    }

    /// The entries its background list names, as read.
    pub(super) fn set_background(&mut self, entries: Vec<TranscriptEntry>, cx: &mut Context<Self>) {
        if self.background != entries {
            self.background = entries;
            cx.notify();
        }
    }

    fn prepend(&mut self, mut earlier: Vec<TranscriptEntry>) {
        self.more_before = earlier.len() >= TRANSCRIPT_PAGE;
        // Only what is before the first held: a change applied meanwhile kept its own.
        let first = self.entries.first().map_or(i64::MAX, |entry| entry.seq);
        earlier.retain(|entry| entry.seq < first);
        earlier.append(&mut self.entries);
        self.entries = earlier;
    }

    /// The stored session, as the list read it.
    pub(super) fn set_summary(&mut self, summary: Option<&SessionSummary>, cx: &mut Context<Self>) {
        match summary {
            Some(summary) if self.summary.as_ref() != Some(summary) => {
                self.summary = Some(summary.clone());
                cx.notify();
            }
            // Gone from the list once read: deleted.
            None if self.loaded && !self.deleted => {
                self.deleted = true;
                cx.notify();
            }
            _ => {}
        }
    }

    pub(super) fn set_state(&mut self, state: Option<SessionState>, cx: &mut Context<Self>) {
        if self.state != state {
            self.state = state;
            cx.notify();
        }
    }
}

/// What a sub-agent's parent says it is doing, as a session's state.
#[must_use]
pub fn subagent_state(state: &SubagentState) -> SessionState {
    match state {
        SubagentState::Running => SessionState::Running,
        SubagentState::RequiresAction => SessionState::RequiresAction,
        SubagentState::Idle { stop_reason } => match stop_reason {
            Some(SubagentStop::Reason(reason)) => SessionState::Idle {
                stop_reason: *reason,
                error: None,
            },
            Some(SubagentStop::Error { code, message }) => SessionState::Idle {
                stop_reason: StopReason::Error,
                error: Some(TurnError {
                    code: code.unwrap_or_default(),
                    message: message.clone().unwrap_or_default(),
                }),
            },
            Some(SubagentStop::Other { .. }) => SessionState::Idle {
                stop_reason: StopReason::Other,
                error: None,
            },
            None => SessionState::Idle {
                stop_reason: StopReason::EndTurn,
                error: None,
            },
        },
        SubagentState::Unknown | SubagentState::Other { .. } => SessionState::Unknown,
    }
}
