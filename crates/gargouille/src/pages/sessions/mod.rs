//! Sessions with coding agents: the Agents place's list ([`SessionsView`]), a session's tab
//! ([`SessionPanel`]: its head (agent, folder, state, actions), its conversation, config options,
//! commands, usage and background work; for a session working in git, its changes
//! ([`SessionChanges`]) and pushing its worktree) and its details ([`SessionDetails`]: where it
//! works, its sub-agents), the items linked to
//! it ([`Margin`]: those its turns worked on offered first), where a session not started
//! yet runs (`WhereItRuns`: a scratch folder, a clone, a repository to clone; a new worktree,
//! the clone itself, a pull request's head), and what
//! can be done to one ([`act`]: rename, mark done, close, delete). Every change goes through the
//! engine; the views see it through the bridge.

mod attachments;
mod background;
mod changes;
mod conversation;
mod details;
mod draft;
mod folders;
mod links;
mod panel;
mod plan;
mod push;
mod session_start;
mod start;
mod start_steps;
mod subagents;
mod workplace;

use std::cmp::Reverse;
use std::sync::Arc;

use gargouille_engine::{Engine, Error};
use gargouille_model::agent::{
    BackgroundWork, ConfiguredAgent, SessionKey, SessionState, SessionStatus, SessionSummary, StopReason,
    SubagentProgress, SubagentState, UnsavedWork,
};
use gargouille_model::{ItemKey, ItemState, SourceIdentity, Timestamp};
use gargouille_ui::{
    AgentState, Alert, AlertDialog, AlertVariant, Dialog, Empty, Field, Form, GroupedList, IconName, Input, InputState,
    ItemMark, ListBox, ListGroup, Menu, MenuItem, SessionRow as SessionRowView, SessionSetting, open_alert_dialog,
    open_dialog,
};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Context, Entity, EventEmitter, FocusHandle, Role, SharedString, Subscription, Task, TestSupportExt as _,
    Window, div,
};

pub use self::background::SessionBackground;
pub use self::changes::SessionChanges;
pub use self::details::SessionDetails;
pub use self::draft::{DraftEvent, DraftPanel};
pub use self::folders::SessionFolders;
pub use self::links::{Known, Linked, Listed, Margin, OpenHandler, listed_in};
pub use self::panel::{SessionPanel, SessionView};
pub(crate) use self::session_start::{SessionStart, StartEvent};
pub(crate) use self::start::{Reads, conversation_start, first_message, start_column, start_problem, starting_column};
pub(crate) use self::workplace::{ItemAbout, item_about};
use crate::parts::tell::run;
use crate::state::{Bridge, SessionList, SessionModel, SessionRow, explain};
use crate::text;

/// What can be done to a session, from its tab or its row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionAction {
    /// Give it a title of the user's own.
    Rename,
    /// Mark it done, or not.
    ToggleDone,
    /// End its agent; it stays, closed, and may be resumed.
    Close,
    /// Delete it and its transcript, once confirmed.
    Delete,
}

/// A session chosen in the list, to open in its tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpenSession(pub SessionKey);

/// The user asked for a new session, from the empty list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StartSession;

/// How a session's state shows: what its agent is doing, in a word. Its turn over, work of it
/// still running in the `background` (how many pieces) shows it working, not idle; a turn that
/// failed still says so.
#[must_use]
pub fn agent_state(
    status: SessionStatus,
    state: Option<&SessionState>,
    background: usize,
    unread: bool,
) -> (AgentState, SharedString) {
    let (state, key) = match (status, state) {
        (SessionStatus::Closed, _) => (AgentState::Done, "session.state.closed"),
        (SessionStatus::Detached, _) => (AgentState::Done, "session.state.detached"),
        (SessionStatus::Open, Some(SessionState::RequiresAction)) => (AgentState::NeedsYou, "session.state.needs_you"),
        (SessionStatus::Open, Some(SessionState::Running)) => (AgentState::Working, "session.state.running"),
        (SessionStatus::Open, Some(SessionState::Idle { error: Some(_), .. })) => {
            (AgentState::Failed, "session.state.failed")
        }
        (SessionStatus::Open, Some(SessionState::Idle { stop_reason, .. })) => match stop_reason {
            StopReason::EndTurn => (AgentState::Done, "session.state.idle"),
            StopReason::Cancelled => (AgentState::Done, "session.state.cancelled"),
            StopReason::MaxTokens => (AgentState::Failed, "session.state.max_tokens"),
            StopReason::MaxTurnRequests => (AgentState::Failed, "session.state.max_turn_requests"),
            StopReason::Refusal => (AgentState::Failed, "session.state.refused"),
            StopReason::Error => (AgentState::Failed, "session.state.failed"),
            StopReason::Other => (AgentState::Done, "session.state.stopped"),
        },
        (SessionStatus::Open, Some(SessionState::Unknown) | None) => (AgentState::Done, "session.state.idle"),
    };
    // Its turn over without a failure, work of it still running.
    let (state, key) = if status == SessionStatus::Open && state == AgentState::Done && background > 0 {
        (AgentState::Working, "session.state.background")
    } else {
        (state, key)
    };
    let label = text(key);
    if unread && state != AgentState::Working && state != AgentState::NeedsYou {
        return (
            state,
            rust_i18n::t!("session.state.unread", state = label).into_owned().into(),
        );
    }
    (state, label)
}

/// What went wrong, `error`, said under what it is about. Found by its id and named by its words:
/// the design system's alert is neither.
fn problem_alert(id: &'static str, error: SharedString) -> impl IntoElement {
    div()
        .id(id)
        .test_support()
        .role(Role::Alert)
        .aria_label(error.clone())
        .child(Alert::new((id, 0usize), AlertVariant::Destructive, error))
}

/// What a tab showing `session` says of its agent, in a dot and words: it waits for the user (a
/// request of it or of a sub-agent of it is open), or it works (its turn, or work in the
/// background); otherwise nothing.
#[must_use]
pub fn tab_status(session: &SessionModel) -> Option<(AgentState, SharedString)> {
    tab_said(
        session.summary().map(|summary| summary.status),
        session.state().as_ref(),
        conversation::waits(session.entries()),
        session.background().unwrap_or_default(),
        session.subagents().unwrap_or_default(),
    )
}

/// What a tab says of the agent of a session not read, only listed (`row`, `summary`): as
/// [`tab_status`] says, but for its sub-agents, which the list does not tell.
#[must_use]
pub fn listed_tab_status(row: &SessionRow, summary: &SessionSummary) -> Option<(AgentState, SharedString)> {
    tab_said(
        Some(row.status),
        row.state.as_ref(),
        false,
        summary.background.as_deref().unwrap_or_default(),
        &[],
    )
}

/// How much of a session runs in the background: what its agent lists (`background`), and its
/// `subagents` running (open, an agent running for them) that the list does not name.
#[must_use]
pub fn running_in_background(background: &[BackgroundWork], subagents: &[SubagentProgress]) -> usize {
    let unlisted = subagents
        .iter()
        .map(|child| &child.summary)
        .filter(|subagent| {
            subagent.status == SessionStatus::Open
                && subagent
                    .subagent
                    .as_ref()
                    .and_then(|subagent| subagent.state.as_ref())
                    .is_some_and(|state| matches!(state, SubagentState::Running))
                && !background.contains(&BackgroundWork::Subagent(subagent.agent_session.clone()))
        })
        .count();
    background.len() + unlisted
}

/// What a tab says of the agent of a session (`status`, `None` until read; its `state`; whether
/// a request of its `waits` in its transcript; its `background` work as its agent lists it; its
/// `subagents`): it waits for the user (a permission or a question of it, or of a sub-agent of
/// it, is open), or it works (its turn runs, or work of it runs in the background: what its
/// agent lists, and its sub-agents running that the list does not name); otherwise nothing,
/// and nothing for a session not open.
fn tab_said(
    status: Option<SessionStatus>,
    state: Option<&SessionState>,
    waits: bool,
    background: &[BackgroundWork],
    subagents: &[SubagentProgress],
) -> Option<(AgentState, SharedString)> {
    if status != Some(SessionStatus::Open) {
        return None;
    }
    // A sub-agent's state counts only while an agent runs for it.
    let subagent_in = |wanted: fn(&SubagentState) -> bool| {
        subagents.iter().map(|child| &child.summary).filter(move |subagent| {
            subagent.status == SessionStatus::Open
                && subagent
                    .subagent
                    .as_ref()
                    .and_then(|subagent| subagent.state.as_ref())
                    .is_some_and(wanted)
        })
    };
    let asks = waits
        || matches!(state, Some(SessionState::RequiresAction))
        || subagent_in(|state| matches!(state, SubagentState::RequiresAction))
            .next()
            .is_some();
    if asks {
        return Some((AgentState::NeedsYou, text("session.tab.needs_you")));
    }
    let count = running_in_background(background, subagents);
    let turn = matches!(state, Some(SessionState::Running));
    let label = match (turn, count) {
        (true, 0) => text("session.tab.working"),
        (false, 0) => return None,
        (true, count) => rust_i18n::t!("session.tab.working_background", count = count)
            .into_owned()
            .into(),
        (false, count) => rust_i18n::t!("session.tab.background", count = count)
            .into_owned()
            .into(),
    };
    Some((AgentState::Working, label))
}

/// Does `action` to `session` (called `title`, `done` or not): a dialog first for renaming and
/// deleting. What goes wrong is told in a notification.
pub fn act(
    engine: &Arc<Engine>,
    session: SessionKey,
    title: SharedString,
    done: bool,
    action: SessionAction,
    window: &mut Window,
    cx: &mut App,
) {
    match action {
        SessionAction::Rename => rename(Arc::clone(engine), session, title, window, cx),
        SessionAction::ToggleDone => run(engine.mark_session_done(session, !done), window, cx),
        SessionAction::Close => run(engine.close_session(session), window, cx),
        SessionAction::Delete => confirm_delete(Arc::clone(engine), session, title, window, cx),
    }
}

/// Asks before deleting `session`, once its worktree is checked: what would be lost of it said
/// first (changes not committed, untracked files, commits never pushed), or the usual question.
fn confirm_delete(engine: Arc<Engine>, session: SessionKey, title: SharedString, window: &mut Window, cx: &mut App) {
    if checking_delete(session, cx) {
        return;
    }
    let checking = engine.unsaved_work(session);
    let task = window.spawn(cx, async move |cx| {
        let checked = checking.await;
        // Deleted meanwhile (elsewhere, or by an earlier question): nothing to ask.
        let there = engine.session(session).await.map_or(true, |stored| stored.is_some());
        let _ = cx.update(|window, cx| {
            if cx.has_global::<DeleteCheck>() {
                cx.global_mut::<DeleteCheck>().0.take();
            }
            window.refresh();
            if !there {
                return;
            }
            let (description, confirm) = delete_question(&checked);
            open_alert_dialog(window, cx, move |_, _| {
                let engine = Arc::clone(&engine);
                AlertDialog::new(
                    rust_i18n::t!("session.delete.title", session = title).into_owned(),
                    description.clone(),
                    confirm.clone(),
                    text("dialog.cancel"),
                )
                .destructive()
                .on_confirm(move |window, cx| run(engine.delete_session(session), window, cx))
            });
        });
    });
    // One check at a time: one asked for another session replaces it (dropped, it is cancelled).
    cx.set_global(DeleteCheck(Some((session, task))));
    window.refresh();
}

/// The worktree being checked before a session is deleted, one at a time.
#[derive(Default)]
struct DeleteCheck(Option<(SessionKey, Task<()>)>);

impl gpui_kit::Global for DeleteCheck {}

/// Whether `session`'s worktree is being checked before it is deleted: its delete action waits.
#[must_use]
pub fn checking_delete(session: SessionKey, cx: &App) -> bool {
    cx.try_global::<DeleteCheck>()
        .and_then(|check| check.0.as_ref())
        .is_some_and(|(checked, _)| *checked == session)
}

/// What the question deleting a session says, as its worktree was `checked`, and its verb.
fn delete_question(checked: &Result<Option<UnsavedWork>, Error>) -> (SharedString, SharedString) {
    let work = match checked {
        Ok(None) => return (text("session.delete.description"), text("session.delete.confirm")),
        Ok(Some(work)) => work,
        Err(error) => {
            return (
                rust_i18n::t!("session.delete.unchecked", why = explain(error).to_string())
                    .into_owned()
                    .into(),
                text("session.delete.anyway"),
            );
        }
    };
    let count = |count: usize, one: &str, other: &str| {
        (count > 0).then(|| {
            if count == 1 {
                text(one).to_string()
            } else {
                rust_i18n::t!(other, count = count).into_owned()
            }
        })
    };
    let mut parts: Vec<String> = [
        count(
            work.changed,
            "session.delete.changed.one",
            "session.delete.changed.other",
        ),
        count(
            work.untracked,
            "session.delete.untracked.one",
            "session.delete.untracked.other",
        ),
        count(
            work.unpushed,
            "session.delete.unpushed.one",
            "session.delete.unpushed.other",
        ),
    ]
    .into_iter()
    .flatten()
    .collect();
    let lost = match parts.pop() {
        Some(last) if !parts.is_empty() => {
            rust_i18n::t!("session.delete.and", rest = parts.join(", "), last = last).into_owned()
        }
        Some(last) => last,
        None => String::new(),
    };
    let mut said = match &work.branch {
        Some(branch) => rust_i18n::t!("session.delete.unsaved", lost = lost, branch = branch).into_owned(),
        None => rust_i18n::t!("session.delete.unsaved_no_branch", lost = lost).into_owned(),
    };
    if work.unpushed > 0 {
        said.push(' ');
        said.push_str(&text("session.delete.push_first"));
    }
    (said.into(), text("session.delete.anyway"))
}

/// Asks for a new title for `session`.
fn rename(engine: Arc<Engine>, session: SessionKey, title: SharedString, window: &mut Window, cx: &mut App) {
    let input = cx.new(|cx| InputState::new(window, cx).default_value(title));
    open_dialog(window, cx, move |_, _| {
        let (engine, field, input) = (Arc::clone(&engine), input.clone(), input.clone());
        Dialog::new(text("session.rename.title"))
            .body(move |_, _| {
                Form::new("rename-form", text("session.rename.title"))
                    .field(
                        Field::new("rename-field", text("session.rename.label")).control(Input::new(
                            "rename-input",
                            &field,
                            text("session.rename.label"),
                        )),
                    )
                    .into_any_element()
            })
            .action(text("dialog.cancel"), false, |_, _, _| {})
            .action(text("session.rename.save"), true, move |_, window, cx| {
                let title = input.read(cx).value().trim().to_owned();
                run(engine.rename_session(session, Some(title)), window, cx);
            })
    });
}

/// A session just started from an item's tab: what its tab shows before the session is read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartedSession {
    /// The session.
    pub key: SessionKey,
    /// Its agent's name.
    pub agent: SharedString,
    /// The item it is about.
    pub about: Option<ItemKey>,
}

/// How agent `agent` is offered: its name, said not installed when its program is not found.
pub(crate) fn agent_label(agent: &ConfiguredAgent) -> SharedString {
    if agent.installed {
        agent.name.clone().into()
    } else {
        rust_i18n::t!("session.new.not_installed", agent = agent.name)
            .into_owned()
            .into()
    }
}

/// What the agent picker where a conversation starts says, among `agents` with `chosen` chosen:
/// the agents are being read (none yet), none is installed, or the agent the session starts
/// with.
pub(crate) fn start_picker_label(agents: &[ConfiguredAgent], chosen: Option<&str>) -> SharedString {
    match crate::state::agent_for(agents, chosen) {
        None => text("start.agent.loading"),
        Some(_) if !agents.iter().any(|agent| agent.installed) => text("start.agent.none"),
        Some(agent) => agent_label(agent),
    }
}

/// The agent a new session starts with, as the first of its settings under its composer
/// ([`SessionSetting`]), its button `id`: the agents of `list`, the one `chosen` (the default
/// until the user chooses) checked, each given to `choose`, then the way to Settings › Agents
/// (`settings`); named "Agent", it says when the agents are being read, and when none is installed.
pub(crate) fn agent_setting(
    id: &'static str,
    list: Entity<SessionList>,
    chosen: Option<String>,
    choose: impl Fn(String, &mut Window, &mut App) + 'static,
    settings: impl Fn(&mut Window, &mut App) + 'static,
    cx: &App,
) -> SessionSetting {
    let label = start_picker_label(list.read(cx).agents(), chosen.as_deref());
    let menu = agent_menu(list, chosen, choose, settings);
    SessionSetting::new(id, text("start.agent.name"), IconName::Bot, label).menu(move |window, cx| menu(window, cx))
}

/// The menu of an agent picker: the agents of `list`, `chosen` (or the default one) checked,
/// each given to `choose`, then the way to Settings › Agents (`settings`). Read as it opens, not
/// on every frame.
fn agent_menu(
    list: Entity<SessionList>,
    chosen: Option<String>,
    choose: impl Fn(String, &mut Window, &mut App) + 'static,
    settings: impl Fn(&mut Window, &mut App) + 'static,
) -> impl Fn(&mut Window, &mut App) -> Menu + 'static {
    let (choose, settings) = (std::rc::Rc::new(choose), std::rc::Rc::new(settings));
    move |_, cx| {
        let list = list.read(cx);
        let checked = list.agent_for(chosen.as_deref()).map(|agent| agent.id.clone());
        let menu = list.agents().iter().fold(Menu::new(), |menu, agent| {
            let (choose, id) = (std::rc::Rc::clone(&choose), agent.id.clone());
            menu.item(
                MenuItem::new(agent_label(agent))
                    .checked(Some(&agent.id) == checked.as_ref())
                    .on_click(move |_, window, cx| choose(id.clone(), window, cx)),
            )
        });
        let menu = if list.agents().is_empty() {
            menu
        } else {
            menu.separator()
        };
        let settings = std::rc::Rc::clone(&settings);
        menu.item(
            MenuItem::new(text("start.agent.settings"))
                .icon(IconName::Settings2)
                .on_click(move |_, window, cx| settings(window, cx)),
        )
    }
}

/// The Agents place's list: the sessions in progress, then those done; choosing one opens it in
/// a tab ([`OpenSession`]).
pub struct SessionsView {
    engine: Arc<Engine>,
    list: Entity<SessionList>,
    /// The sources' marks, by kind, for the rows of sessions about an item.
    sources: Vec<SourceIdentity>,
    selected: Option<SessionKey>,
    /// The rows of each group, as indices into the list's rows; computed when it changes.
    groups: [Vec<usize>; 2],
    focus: FocusHandle,
    _list: Subscription,
}

impl std::fmt::Debug for SessionsView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionsView")
            .field("selected", &self.selected)
            .field("groups", &self.groups)
            .finish_non_exhaustive()
    }
}

impl EventEmitter<OpenSession> for SessionsView {}
impl EventEmitter<StartSession> for SessionsView {}

impl SessionsView {
    /// The sessions of `bridge`; rows about an item show the mark of its source among `sources`.
    pub fn new(bridge: &Entity<Bridge>, sources: Vec<SourceIdentity>, cx: &mut Context<Self>) -> Self {
        let (engine, list) = {
            let bridge = bridge.read(cx);
            (Arc::clone(bridge.engine()), bridge.sessions().clone())
        };
        let observe = cx.observe(&list, |view, _, cx| {
            view.regroup(cx);
            cx.notify();
        });
        let mut view = Self {
            engine,
            list,
            sources,
            selected: None,
            groups: [Vec::new(), Vec::new()],
            focus: cx.focus_handle(),
            _list: observe,
        };
        view.regroup(cx);
        view
    }

    /// The list it shows.
    #[must_use]
    pub fn list(&self) -> &Entity<SessionList> {
        &self.list
    }

    /// Whether the keyboard is in the list: its panel's actions show.
    #[must_use]
    pub fn has_focus(&self, window: &Window, cx: &App) -> bool {
        self.focus.contains_focused(window, cx)
    }

    /// How many sessions are in progress (not done).
    #[must_use]
    pub fn count(&self) -> usize {
        self.groups[0].len()
    }

    /// How many sessions wait for the user.
    #[must_use]
    pub fn needs_me(&self, cx: &App) -> usize {
        self.list
            .read(cx)
            .rows()
            .iter()
            .filter(|row| matches!(row.state, Some(SessionState::RequiresAction)) && !row.done)
            .count()
    }

    /// Chooses `key`: it is selected, and opened in its tab.
    pub fn select(&mut self, key: SessionKey, cx: &mut Context<Self>) {
        self.set_selected(Some(key), cx);
        cx.emit(OpenSession(key));
    }

    /// Selects `key` without opening it: the list follows the active tab.
    pub fn set_selected(&mut self, key: Option<SessionKey>, cx: &mut Context<Self>) {
        if self.selected != key {
            self.selected = key;
            cx.notify();
        }
    }

    fn regroup(&mut self, cx: &mut Context<Self>) {
        self.groups = order_rows(self.list.read(cx).rows());
    }

    fn selected_place(&self, cx: &App) -> Option<(usize, usize)> {
        let selected = self.selected?;
        let rows = self.list.read(cx).rows();
        self.groups.iter().enumerate().find_map(|(group, members)| {
            members
                .iter()
                .position(|&at| rows.get(at).is_some_and(|row| row.key == selected))
                .map(|place| (group, place))
        })
    }

    fn render_row(&self, row: &SessionRow, keyboard: bool, cx: &mut Context<Self>) -> SessionRowView {
        let key = row.key;
        let (state, label) = agent_state(row.status, row.state.as_ref(), row.background, row.unread);
        let selected = self.selected == Some(key);
        let source = row
            .about
            .as_ref()
            .and_then(|about| self.sources.iter().find(|source| source.id == about.kind()).copied());
        let mut view = SessionRowView::new(format!("session-row-{}", key.0), row.title.clone(), state, label)
            .last(format!("{} · {}", row.agent, row.folder))
            .selected(selected)
            .highlighted(selected && keyboard)
            .on_click(cx.listener(move |view, _, _, cx| view.select(key, cx)));
        if let (Some(about), Some(source)) = (&row.about, source) {
            view = view.about(ItemMark::new(about.item_type(), ItemState::Unknown, source));
        }
        let (engine, title, done) = (Arc::clone(&self.engine), row.title.clone(), row.done);
        let open = row.status == SessionStatus::Open;
        let weak = cx.entity().downgrade();
        view.context_menu(move |_, _| {
            let item = |label: &str, icon: IconName, action: SessionAction| {
                let (engine, title) = (Arc::clone(&engine), title.clone());
                MenuItem::new(text(label))
                    .icon(icon)
                    .on_click(move |_, window, cx| act(&engine, key, title.clone(), done, action, window, cx))
            };
            let view = weak.clone();
            let menu = Menu::new()
                .item(
                    MenuItem::new(text("session.open"))
                        .icon(IconName::Bot)
                        .on_click(move |_, _, cx| {
                            let _ = view.update(cx, |view, cx| view.select(key, cx));
                        }),
                )
                .separator()
                .item(item("session.rename", IconName::FilePen, SessionAction::Rename))
                .item(item(
                    if done { "session.not_done" } else { "session.done" },
                    IconName::Check,
                    SessionAction::ToggleDone,
                ));
            // Only an open session's agent can be ended, as in its tab.
            let menu = if open {
                menu.item(item("session.close", IconName::CircleX, SessionAction::Close))
            } else {
                menu
            };
            menu.separator()
                .item(item("session.delete", IconName::Trash, SessionAction::Delete).destructive())
        })
    }
}

/// Whether its last turn failed (an error, or stopped short): what [`agent_state`] says failed.
fn turn_failed(state: Option<&SessionState>) -> bool {
    matches!(
        state,
        Some(
            SessionState::Idle { error: Some(_), .. }
                | SessionState::Idle {
                    stop_reason: StopReason::MaxTokens
                        | StopReason::MaxTurnRequests
                        | StopReason::Refusal
                        | StopReason::Error,
                    ..
                }
        )
    )
}

/// How urgent a session's state is in the Agents list: Needs you, then Running (its turn, or
/// work in the `background` after a turn that did not fail), then Idle/other.
fn state_priority(status: SessionStatus, state: Option<&SessionState>, background: usize) -> u8 {
    match (status, state) {
        (SessionStatus::Open, Some(SessionState::RequiresAction)) => 0,
        (SessionStatus::Open, Some(SessionState::Running)) => 1,
        (SessionStatus::Open, state) if background > 0 && !turn_failed(state) => 1,
        _ => 2,
    }
}

/// The sort key of a row in the Agents list: state priority first, then newest created first.
fn session_order(row: &SessionRow) -> (u8, Reverse<Timestamp>, Reverse<i64>) {
    (
        state_priority(row.status, row.state.as_ref(), row.background),
        Reverse(row.created_at),
        Reverse(row.key.0),
    )
}

/// Partitions `rows` into in-progress and done groups, each ordered by [`session_order`].
fn order_rows(rows: &[SessionRow]) -> [Vec<usize>; 2] {
    let (mut done, mut open): (Vec<usize>, Vec<usize>) = (0..rows.len()).partition(|&at| rows[at].done);
    open.sort_by_key(|&at| session_order(&rows[at]));
    done.sort_by_key(|&at| session_order(&rows[at]));
    [open, done]
}

impl Render for SessionsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let list = self.list.read(cx);
        if list.rows().is_empty() {
            let (title, description) = if list.loaded() {
                (text("agents.empty.title"), text("agents.empty.description"))
            } else {
                (text("agents.loading"), SharedString::default())
            };
            let id = if list.loaded() {
                "agents-empty"
            } else {
                "agents-loading"
            };
            return div().id("sessions").size_full().child(
                Empty::new(id, IconName::Bot, title).description(description).action(
                    gargouille_ui::Button::new("agents-empty-new", text("session.new.title"))
                        .variant(gargouille_ui::ButtonVariant::Primary)
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(StartSession))),
                ),
            );
        }
        let keyboard = ListBox::shows_focus(&self.focus, window);
        let rows = list.rows().to_vec();
        let groups = self.groups.clone();
        let titles = ["agents.group.open", "agents.group.done"];
        let mut grouped = GroupedList::new("session-rows", text("agents.list"));
        let view = cx.entity();
        for (at, members) in groups.iter().enumerate() {
            // Built as they show: only the rows in view.
            let members: Vec<_> = members.iter().filter_map(|&row| rows.get(row)).cloned().collect();
            let view = view.clone();
            grouped = grouped.group(
                ListGroup::new(format!("session-group-{at}"), text(titles[at]))
                    .count(members.len())
                    .open(at == 0)
                    .rows(members.len(), move |row, _, cx| {
                        view.update(cx, |view, cx| view.render_row(&members[row], keyboard, cx))
                    }),
            );
        }
        let selected = self.selected_place(cx);
        let places = groups.clone();
        let keys = rows.iter().map(|row| row.key).collect::<Vec<_>>();
        div().id("sessions").size_full().child(grouped.keys(
            &self.focus,
            selected,
            cx.listener(move |view, &(group, place): &(usize, usize), _, cx| {
                if let Some(key) = places
                    .get(group)
                    .and_then(|members| members.get(place))
                    .and_then(|&row| keys.get(row))
                {
                    view.select(*key, cx);
                }
            }),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent(id: &str, installed: bool, is_default: bool) -> ConfiguredAgent {
        ConfiguredAgent {
            id: id.into(),
            name: id.to_uppercase(),
            command: id.into(),
            installed,
            is_default,
            built_in: false,
            provider: None,
            outdated_sessions: 0,
        }
    }

    #[test]
    fn the_chosen_agent_else_the_default_else_the_first() {
        let agents = [agent("a", true, false), agent("b", true, true), agent("c", true, false)];
        let id = |chosen| crate::state::agent_for(&agents, chosen).map(|agent| agent.id.as_str());
        assert_eq!(id(Some("c")), Some("c"));
        assert_eq!(id(Some("gone")), Some("b"), "a removed one: the default");
        assert_eq!(id(None), Some("b"));
        let no_default = [agent("a", true, false), agent("c", true, false)];
        assert_eq!(
            crate::state::agent_for(&no_default, None).map(|agent| agent.id.as_str()),
            Some("a")
        );
        assert!(crate::state::agent_for(&[], None).is_none());
    }

    /// Sub-agent `id` of a session, open or not, in `state`.
    pub(super) fn subagent(id: &str, status: SessionStatus, state: SubagentState) -> SubagentProgress {
        let summary = gargouille_model::agent::SessionSummary {
            key: SessionKey(2),
            agent: "fake".into(),
            agent_session: gargouille_model::agent::SessionId(id.into()),
            folder: "/tmp".into(),
            additional_directories: Vec::new(),
            about: None,
            title: None,
            agent_title: None,
            created_at: gargouille_model::Timestamp(0),
            updated_at: gargouille_model::Timestamp(0),
            last_message_at: None,
            done_at: None,
            unread: false,
            system_prompt_sent: None,
            status,
            parent: Some(SessionKey(1)),
            subagent: Some(gargouille_model::agent::Subagent {
                title: None,
                description: None,
                capabilities: gargouille_model::agent::SubagentCapabilities::default(),
                state: Some(state),
            }),
            background: None,
            linked: Vec::new(),
        };
        SubagentProgress {
            summary,
            plan: Vec::new(),
            since_prompt: true,
        }
    }

    #[test]
    fn a_tab_says_its_agent_works_or_waits_for_you() {
        use SessionStatus::{Closed, Open};
        let said = |status, state: Option<SessionState>, waits, background: &[BackgroundWork], subagents: &[_]| {
            tab_said(status, state.as_ref(), waits, background, subagents)
                .map(|(state, label)| (state, label.to_string()))
        };
        let working = |label: &str| Some((AgentState::Working, label.to_owned()));
        let needs_you = Some((AgentState::NeedsYou, "Waiting for you".to_owned()));
        let idle = SessionState::Idle {
            stop_reason: StopReason::EndTurn,
            error: None,
        };
        let watcher = [BackgroundWork::ToolCall("watch".into())];

        assert_eq!(said(Some(Open), Some(idle.clone()), false, &[], &[]), None, "idle");
        assert_eq!(
            said(Some(Open), Some(SessionState::Running), false, &[], &[]),
            working("Working")
        );
        assert_eq!(
            said(Some(Open), Some(SessionState::RequiresAction), false, &[], &[]),
            needs_you
        );
        // A request open without the agent saying so: it waits all the same, as its composer.
        assert_eq!(said(Some(Open), Some(SessionState::Running), true, &[], &[]), needs_you);
        assert_eq!(said(Some(Open), Some(idle.clone()), true, &[], &[]), needs_you);
        // Background work with the turn running, and on its own.
        assert_eq!(
            said(Some(Open), Some(SessionState::Running), false, &watcher, &[]),
            working("Working · 1 in the background")
        );
        assert_eq!(
            said(Some(Open), Some(idle.clone()), false, &watcher, &[]),
            working("1 in the background")
        );
        // Not open, or not read: nothing, whatever was last said.
        for status in [Some(Closed), None] {
            assert_eq!(said(status, Some(SessionState::Running), true, &watcher, &[]), None);
        }
    }

    #[test]
    fn a_tabs_status_counts_its_sub_agents_once_and_their_requests() {
        use SessionStatus::{Detached, Open};
        let said = |subagents: &[_], background: &[BackgroundWork]| {
            let idle = SessionState::Idle {
                stop_reason: StopReason::EndTurn,
                error: None,
            };
            tab_said(Some(Open), Some(&idle), false, background, subagents)
                .map(|(state, label)| (state, label.to_string()))
        };
        let running = |id| subagent(id, Open, SubagentState::Running);
        let listed = [BackgroundWork::Subagent(gargouille_model::agent::SessionId("a".into()))];

        assert_eq!(
            said(&[running("a"), running("b")], &listed),
            Some((AgentState::Working, "2 in the background".to_owned())),
            "the listed one once, the other added"
        );
        assert_eq!(
            said(&[running("a"), subagent("b", Open, SubagentState::RequiresAction)], &[]),
            Some((AgentState::NeedsYou, "Waiting for you".to_owned())),
            "a sub-agent asking"
        );
        assert_eq!(
            said(
                &[
                    subagent("a", Detached, SubagentState::Running),
                    subagent("b", Detached, SubagentState::RequiresAction)
                ],
                &[]
            ),
            None,
            "a sub-agent not open says nothing"
        );
        assert_eq!(
            said(&[subagent("a", Open, SubagentState::Idle { stop_reason: None })], &[]),
            None,
            "an idle sub-agent"
        );
    }

    #[test]
    fn the_start_picker_says_what_it_knows() {
        assert_eq!(start_picker_label(&[], None), "Reading the agents…", "not read yet");
        let none = [agent("a", false, true), agent("b", false, false)];
        assert_eq!(start_picker_label(&none, None), "No agent installed");
        let some = [agent("a", false, true), agent("b", true, false)];
        assert_eq!(
            start_picker_label(&some, None),
            "A (not installed)",
            "the default, not installed"
        );
        assert_eq!(start_picker_label(&some, Some("b")), "B");
    }

    fn row(key: i64, status: SessionStatus, state: Option<SessionState>, created_at: i64, done: bool) -> SessionRow {
        SessionRow {
            key: SessionKey(key),
            title: format!("Session {key}").into(),
            agent: "Fake".into(),
            agent_id: "fake".into(),
            folder: "repo".into(),
            about: None,
            status,
            state,
            background: 0,
            unread: false,
            done,
            created_at: Timestamp(created_at),
            linked: Vec::new(),
        }
    }

    #[test]
    fn a_session_whose_turn_ended_but_runs_work_in_the_background_is_not_idle() {
        use SessionStatus::{Closed, Detached, Open};
        let said = |status, state: Option<SessionState>, background| {
            let (state, label) = agent_state(status, state.as_ref(), background, true);
            (state, label.to_string())
        };
        let idle = SessionState::Idle {
            stop_reason: StopReason::EndTurn,
            error: None,
        };
        let background = (AgentState::Working, "In the background".to_owned());
        assert_eq!(
            said(Open, Some(idle.clone()), 2),
            background,
            "unread says nothing while it works"
        );
        assert_eq!(said(Open, Some(SessionState::Unknown), 1), background);
        assert_eq!(said(Open, None, 1), background);
        assert_eq!(
            said(Open, Some(idle.clone()), 0),
            (AgentState::Done, "Idle, new".to_owned())
        );
        assert_eq!(
            said(Open, Some(SessionState::Running), 1),
            (AgentState::Working, "Running".to_owned()),
            "its turn first"
        );
        assert_eq!(
            said(Open, Some(SessionState::RequiresAction), 1),
            (AgentState::NeedsYou, "Needs you".to_owned()),
        );
        // A turn that failed still says so, whatever runs on.
        let failed = SessionState::Idle {
            stop_reason: StopReason::Error,
            error: Some(gargouille_model::agent::TurnError {
                code: -1,
                message: "boom".into(),
            }),
        };
        assert_eq!(
            said(Open, Some(failed), 1),
            (AgentState::Failed, "Failed, new".to_owned())
        );
        let refused = SessionState::Idle {
            stop_reason: StopReason::Refusal,
            error: None,
        };
        assert_eq!(said(Open, Some(refused), 1).0, AgentState::Failed);
        let cancelled = SessionState::Idle {
            stop_reason: StopReason::Cancelled,
            error: None,
        };
        assert_eq!(said(Open, Some(cancelled), 1), background, "cancelled, work runs on");
        for status in [Detached, Closed] {
            assert_eq!(said(status, None, 1).0, AgentState::Done, "no agent runs for it");
        }
    }

    #[test]
    fn what_runs_in_the_background_counts_its_sub_agents_running_once() {
        use SessionStatus::{Detached, Open};
        let listed = [
            BackgroundWork::Terminal("t".into()),
            BackgroundWork::Subagent(gargouille_model::agent::SessionId("a".into())),
        ];
        let subagents = [
            subagent("a", Open, SubagentState::Running),
            subagent("b", Open, SubagentState::Running),
            subagent("c", Open, SubagentState::Idle { stop_reason: None }),
            subagent("d", Detached, SubagentState::Running),
        ];
        assert_eq!(
            running_in_background(&listed, &subagents),
            3,
            "the list, and b not listed"
        );
        assert_eq!(running_in_background(&[], &subagents[1..2]), 1, "a sub-agent alone");
        assert_eq!(running_in_background(&[], &[]), 0);
    }

    #[test]
    fn a_row_works_while_its_turn_runs_or_waits_or_work_runs_in_the_background() {
        use SessionStatus::{Detached, Open};
        let idle = SessionState::Idle {
            stop_reason: StopReason::EndTurn,
            error: None,
        };
        assert!(row(1, Open, Some(SessionState::Running), 0, false).working());
        assert!(row(1, Open, Some(SessionState::RequiresAction), 0, false).working());
        assert!(!row(1, Open, Some(idle.clone()), 0, false).working());
        assert!(
            SessionRow {
                background: 1,
                ..row(1, Open, Some(idle), 0, false)
            }
            .working()
        );
        assert!(
            !SessionRow {
                background: 1,
                ..row(1, Detached, None, 0, false)
            }
            .working(),
            "no agent runs for it"
        );
    }

    #[test]
    fn agents_list_orders_by_state_priority_then_creation_time() {
        use SessionStatus::{Closed, Detached, Open};
        let idle = SessionState::Idle {
            stop_reason: StopReason::EndTurn,
            error: None,
        };
        let failed = SessionState::Idle {
            stop_reason: StopReason::Error,
            error: Some(gargouille_model::agent::TurnError {
                code: -1,
                message: "boom".into(),
            }),
        };
        // Input order intentionally scrambled (as if updated_at bumped older sessions ahead).
        let rows = [
            row(1, Open, Some(idle.clone()), 100, false),
            row(2, Open, Some(SessionState::Running), 200, false),
            row(3, Open, Some(SessionState::Running), 300, false),
            row(4, Open, Some(SessionState::RequiresAction), 150, false),
            row(5, Open, Some(SessionState::RequiresAction), 250, false),
            row(6, Detached, None, 400, false),
            row(7, Closed, None, 350, false),
            row(8, Open, Some(failed.clone()), 250, false),
            // Its turn over, work of it still runs: with the running ones.
            SessionRow {
                background: 2,
                ..row(12, Open, Some(idle.clone()), 50, false)
            },
            // Its turn failed: with the others, whatever runs on.
            SessionRow {
                background: 1,
                ..row(14, Open, Some(failed.clone()), 600, false)
            },
            // Not open: its last list counts for nothing.
            SessionRow {
                background: 2,
                ..row(13, Detached, None, 500, false)
            },
            // Done sessions.
            row(9, Closed, None, 100, true),
            row(10, Closed, None, 300, true),
            row(11, Closed, None, 300, true),
        ];

        let [open, done] = order_rows(&rows);
        let keys = |group: Vec<usize>| group.into_iter().map(|at| rows[at].key.0).collect::<Vec<_>>();

        assert_eq!(
            keys(open),
            vec![
                // Needs you (newest created first)
                5, 4, // Running (newest created first)
                3, 2, 12, // Idle/other (newest created first)
                14, 13, 6, 7, 8, 1,
            ]
        );
        assert_eq!(
            keys(done),
            vec![
                // Same created_at breaks ties by key descending, then older
                11, 10, 9,
            ]
        );
    }
}
