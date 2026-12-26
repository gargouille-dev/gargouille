//! A session's start, before its first message (#843): one for a new session's draft, one for
//! an item's tab. It owns what both decide under their composer (the agent, where it runs and
//! how) and the start itself: its first message starts the session through
//! [`Engine::start_with_message`], cloning first when it runs in a repository not cloned yet,
//! once where it runs is known (an item read, its repository found: a message sent before waits).
//! While it starts nothing changes and nothing more is sent; refused, why is said and its owner
//! keeps the message. Its owner dropped (a tab closed) while it starts, the start stops and
//! leaves nothing: no clone, no folder, no session, no agent running. Started, it is its
//! owner's to take ([`SessionStart::take_started`]): not kept, the session goes.

use std::sync::Arc;

use gargouille_engine::{Engine, Started};
use gargouille_model::agent::{ConfiguredAgent, FirstMessage, SessionDraft, StartOptions};
use gargouille_model::{Container, ItemKey};
use gargouille_ui::{ComposerStatus, ConversationStart, DocumentHead, IconName};
use gpui_kit::{App, AppContext as _, Context, Entity, EventEmitter, SharedString, Subscription, Task, Window};

use super::folders::SessionFolders;
use super::start_picker_label;
use super::workplace::{self, Chose, ItemAbout, Place, WhereItRuns, WorkIn};
use crate::state::{Bridge, explain};
use crate::text;

/// What a start tells its owner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartEvent {
    /// The session started: [`SessionStart::take_started`] gives it.
    Started,
    /// The agent it starts with changed: its composer names it.
    Agent,
    /// The user asked for Settings › Agents, from its agent setting.
    AgentsSettings,
}

/// A session its first message started, for its owner to show.
#[derive(Debug)]
pub struct SessionStarted {
    /// The session, and its first turn going on: deleted unless kept ([`Started::keep`]).
    pub started: Started,
    /// Its agent's name.
    pub agent: SharedString,
}

/// A first message waiting for where it runs to be known.
struct Waiting {
    message: FirstMessage,
    options: StartOptions,
}

/// The start of a session not started yet: its agent, where it runs, its first message's start.
pub struct SessionStart {
    bridge: Entity<Bridge>,
    engine: Arc<Engine>,
    folders: SessionFolders,
    /// The agent the user chose; the default one until they do.
    agent: Option<String>,
    where_it_runs: Entity<WhereItRuns>,
    /// The start its first message asked for, until it answers: dropped, it stops.
    starting: Option<Task<()>>,
    /// The repository being cloned for it, while it is.
    cloning: Option<String>,
    /// A first message waiting for where it runs.
    waiting: Option<Waiting>,
    /// Why the session did not start, or why a message was refused.
    error: Option<SharedString>,
    /// The session started, until its owner takes it.
    started: Option<SessionStarted>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<StartEvent> for SessionStart {}

impl std::fmt::Debug for SessionStart {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionStart")
            .field("agent", &self.agent)
            .field("starting", &self.starting.is_some())
            .field("waiting", &self.waiting.is_some())
            .finish_non_exhaustive()
    }
}

impl SessionStart {
    /// A start about `about`: a scratch folder until its item's repository, if any, is found.
    pub fn new(
        bridge: &Entity<Bridge>,
        folders: SessionFolders,
        about: ItemAbout,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let engine = Arc::clone(bridge.read(cx).engine());
        let where_it_runs = cx.new(|cx| WhereItRuns::new(bridge, folders.clone(), about, window, cx));
        let subscriptions = vec![
            // A message waiting for where it runs goes once it is known.
            cx.observe_in(&where_it_runs, window, |start, where_it_runs, window, cx| {
                if where_it_runs.read(cx).ready()
                    && let Some(Waiting { message, options }) = start.waiting.take()
                {
                    start.go(message, options, window, cx);
                }
                cx.notify();
            }),
            // Why the last one could not start is no longer what holds.
            cx.subscribe(&where_it_runs, |start, _, Chose, cx| {
                start.error = None;
                cx.notify();
            }),
        ];
        Self {
            bridge: bridge.clone(),
            engine,
            folders,
            agent: None,
            where_it_runs,
            starting: None,
            cloning: None,
            waiting: None,
            error: None,
            started: None,
            _subscriptions: subscriptions,
        }
    }

    /// What is now known of its item (read since).
    pub fn about(&mut self, about: ItemAbout, cx: &mut Context<Self>) {
        self.where_it_runs
            .update(cx, |where_it_runs, cx| where_it_runs.about(about, cx));
    }

    /// The agent the user chose, if they did.
    #[must_use]
    pub fn agent(&self) -> Option<&str> {
        self.agent.as_deref()
    }

    /// A first message is starting, or waiting to.
    #[must_use]
    pub fn busy(&self) -> bool {
        self.starting.is_some() || self.waiting.is_some()
    }

    /// Where the bare references of a session started with `items` as this says would be read
    /// ([`Engine::home_of`]).
    #[must_use]
    pub fn home<'a>(&self, items: impl IntoIterator<Item = &'a ItemKey>, cx: &App) -> Option<Container> {
        self.engine.home_of(items, self.where_it_runs.read(cx).place().in_git())
    }

    /// Nothing chosen nor asked: a scratch folder, no start.
    #[must_use]
    pub fn untouched(&self, cx: &App) -> bool {
        !self.busy() && *self.where_it_runs.read(cx).place() == Place::Scratch
    }

    /// Why the session did not start, or why a message was refused.
    #[must_use]
    pub fn error(&self) -> Option<&SharedString> {
        self.error.as_ref()
    }

    /// Says why its owner refused a message (an attachment that can't go).
    pub fn refuse(&mut self, why: SharedString, cx: &mut Context<Self>) {
        self.error = Some(why);
        cx.notify();
    }

    /// The session its first message started, for its owner to show; once.
    pub fn take_started(&mut self) -> Option<SessionStarted> {
        self.started.take()
    }

    /// What its composer says: the repository looked for, the one cloned, the session starting.
    #[must_use]
    pub fn status(&self, cx: &App) -> ComposerStatus {
        let looking_for = self
            .waiting
            .as_ref()
            .and_then(|_| self.where_it_runs.read(cx).looking_for());
        super::start::start_status(looking_for, self.cloning.as_deref(), self.busy())
    }

    /// The agent it starts with: `id`, chosen in its setting; not while it starts.
    fn choose_agent(&mut self, id: String, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        self.agent = Some(id);
        self.error = None;
        cx.emit(StartEvent::Agent);
        cx.notify();
    }

    /// Starts the session with `message`, as `options` say beyond its agent and where it runs:
    /// once where it runs is known (it waits until then, said so). One first message: another
    /// while one starts or waits is refused, said why; so is one with no agent to start it.
    pub fn start(&mut self, message: FirstMessage, options: StartOptions, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy() {
            self.error = Some(text("start.busy"));
            cx.notify();
            return;
        }
        self.error = None;
        // From now on what it starts with holds: the agent, where it runs and how.
        self.where_it_runs
            .update(cx, |where_it_runs, cx| where_it_runs.hold(true, cx));
        if self.where_it_runs.read(cx).ready() {
            self.go(message, options, window, cx);
        } else {
            self.waiting = Some(Waiting { message, options });
        }
        cx.notify();
    }

    /// Starts it now, where it runs: cloned first when needed. Answered, the session is its
    /// owner's to take; refused, why is said.
    fn go(&mut self, message: FirstMessage, options: StartOptions, window: &mut Window, cx: &mut Context<Self>) {
        let agent = {
            let list = self.bridge.read(cx).sessions().read(cx);
            agent_to_start(list.agents(), self.agent.as_deref()).cloned()
        };
        let agent = match agent {
            Ok(agent) => agent,
            Err(said) => {
                self.error = Some(said);
                self.where_it_runs
                    .update(cx, |where_it_runs, cx| where_it_runs.hold(false, cx));
                cx.notify();
                return;
            }
        };
        self.error = None;
        let work = self.where_it_runs.read(cx).work_in(self.folders.root(cx));
        self.cloning = match &work {
            WorkIn::AfterCloning { repository, .. } => Some(repository.clone()),
            WorkIn::Now(_) => None,
        };
        let engine = Arc::clone(&self.engine);
        let (id, name) = (agent.id, SharedString::from(agent.name));
        self.starting = Some(cx.spawn_in(window, async move |start, cx| {
            // Dropped with this task (its owner closed): the clone stops, its folder goes; the
            // start stops at its next step, the session made meanwhile deleted with its agent.
            let outcome = match workplace::workplace_of(&engine, work).await {
                Ok(workplace) => {
                    let _ = start.update(cx, |start, cx| {
                        start.cloning = None;
                        cx.notify();
                    });
                    engine
                        .start_with_message(
                            SessionDraft {
                                agent: id,
                                workplace,
                                options,
                            },
                            message,
                        )
                        .await
                        .map_err(|error| explain(&error))
                }
                Err(why) => Err(why),
            };
            let _ = start.update(cx, |start, cx| {
                start.starting = None;
                start.cloning = None;
                start
                    .where_it_runs
                    .update(cx, |where_it_runs, cx| where_it_runs.hold(false, cx));
                match outcome {
                    Ok(started) => {
                        // Whatever was refused while it started no longer holds.
                        start.error = None;
                        start.started = Some(SessionStarted { started, agent: name });
                        cx.emit(StartEvent::Started);
                    }
                    Err(why) => start.error = Some(why),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Stops the start going on or waiting (Stop, Escape in its composer): as its owner going,
    /// it leaves nothing (the clone stops, the session made meanwhile is deleted with its
    /// agent). Its owner keeps the message; the settings are free again.
    pub fn stop(&mut self, cx: &mut Context<Self>) {
        if !self.busy() {
            return;
        }
        self.starting = None;
        self.waiting = None;
        self.cloning = None;
        self.where_it_runs
            .update(cx, |where_it_runs, cx| where_it_runs.hold(false, cx));
        cx.notify();
    }

    /// Says in `head` the agent it starts with, where it runs and how: as a session's head will.
    #[must_use]
    pub fn head(&self, head: DocumentHead, cx: &App) -> DocumentHead {
        let agent = start_picker_label(self.bridge.read(cx).sessions().read(cx).agents(), self.agent.as_deref());
        self.where_it_runs.read(cx).head(head.part(IconName::Bot, agent))
    }

    /// Adds `this`'s settings to `start`, under its composer: the agent (setting `ids.0`), where
    /// it runs (`ids.1`) and how (`ids.2`).
    pub fn settings(
        this: &Entity<Self>,
        start: ConversationStart,
        ids: (&'static str, &'static str, &'static str),
        cx: &App,
    ) -> ConversationStart {
        let state = this.read(cx);
        let list = state.bridge.read(cx).sessions().clone();
        let (choosing, to_settings) = (this.downgrade(), this.downgrade());
        let agent = super::agent_setting(
            ids.0,
            list,
            state.agent.clone(),
            move |id, _, cx| {
                let _ = choosing.update(cx, |start, cx| start.choose_agent(id, cx));
            },
            move |_, cx| {
                let _ = to_settings.update(cx, |_, cx| cx.emit(StartEvent::AgentsSettings));
            },
            cx,
        );
        // While it starts they hold: off, saying why (the composer says what it waits for).
        let off = state.busy().then(|| text("start.held"));
        let agent = match &off {
            Some(reason) => agent.disabled(reason.clone()),
            None => agent,
        };
        let start = start.settings_label(text("session.draft.settings")).setting(agent);
        WhereItRuns::settings(&state.where_it_runs, start, (ids.1, ids.2), off.as_ref(), cx)
    }
}

/// The agent a session starts with, among `agents`: `chosen`, else the default one; why not when
/// the agents are not read yet, none is configured, or it is not installed.
pub(crate) fn agent_to_start<'a>(
    agents: &'a [ConfiguredAgent],
    chosen: Option<&str>,
) -> Result<&'a ConfiguredAgent, SharedString> {
    // Gargouille's own agents are always configured: none is that they are not read yet.
    if agents.is_empty() {
        return Err(text("start.agent.loading"));
    }
    match crate::state::agent_for(agents, chosen) {
        Some(agent) if agent.installed => Ok(agent),
        Some(agent) => Err(rust_i18n::t!("session.error.not_installed", command = agent.command)
            .into_owned()
            .into()),
        None => Err(text("session.new.no_agent")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent(id: &str, installed: bool, is_default: bool) -> ConfiguredAgent {
        ConfiguredAgent {
            id: id.into(),
            name: id.into(),
            command: format!("{id}-acp"),
            installed,
            is_default,
            built_in: false,
            provider: None,
            outdated_sessions: 0,
        }
    }

    #[test]
    fn a_draft_starts_with_the_agent_chosen_else_the_default_or_says_why_not() {
        let agents = [agent("one", true, false), agent("two", true, true)];
        assert_eq!(agent_to_start(&agents, None).map(|agent| agent.id.as_str()), Ok("two"));
        let missing = [agent("one", true, false), agent("two", false, true)];
        assert_eq!(
            agent_to_start(&missing, None).map(|agent| agent.id.as_str()),
            Err(SharedString::from("two-acp is not installed."))
        );
        assert_eq!(
            agent_to_start(&[], None).map(|agent| agent.id.as_str()),
            Err(text("start.agent.loading")),
            "not read yet: not \"choose an agent\""
        );
        assert_eq!(
            agent_to_start(&agents, Some("one")).map(|agent| agent.id.as_str()),
            Ok("one")
        );
    }
}
