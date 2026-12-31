//! A session's start, before its first message (#843): one for a new session's draft, one for
//! an item's tab. It owns what both decide under their composer (the agent, where it runs and
//! how) and the start itself: its first message starts the session through
//! [`Engine::start_with_message`], which clones first when it runs in a repository not cloned yet,
//! once where it runs is known (an item read, its repository found: a message sent before waits).
//! While it starts its message and its steps show in the chat ([`SessionStart::card`]), nothing
//! changes and nothing more is sent. Failed or stopped, its owner has the message back
//! ([`StartEvent::Returned`]), everything free to change, the card saying what happened until the
//! next start. Its owner dropped (a tab closed) while it starts, the start stops and
//! leaves nothing: no clone, no folder, no session, no agent running. Started, it is its
//! owner's to take ([`SessionStart::take_started`]): not kept, the session goes.

use std::sync::Arc;
use std::time::Duration;

use gargouille_engine::{Engine, StartProgress, Started};
use gargouille_model::agent::{
    ConfiguredAgent, FirstMessage, SessionDraft, StartAction, StartOptions, StartSteps, StepProgress,
};
use gargouille_model::{Container, ItemKey, Timestamp};
use gargouille_ui::tokens::ControlSize;
use gargouille_ui::{
    AgentState, AgentStatus, Button, ButtonVariant, Composer, ComposerState, ConversationStart, DocumentHead, IconName,
    StepsCard,
};
use gpui_kit::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable as _, ScrollHandle, SharedString,
    Subscription, Task, Window,
};

use super::folders::SessionFolders;
use super::start_picker_label;
use super::start_steps::{Standing, steps_card};
use super::workplace::{Chose, ItemAbout, Place, WhereItRuns};
use crate::state::{Bridge, explain};
use crate::text;

/// What a start tells its owner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartEvent {
    /// The session started: [`SessionStart::take_started`] gives it.
    Started,
    /// It failed or was stopped: its owner takes the first message back.
    Returned,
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
    /// A first message waiting for where it runs.
    waiting: Option<Waiting>,
    /// The steps of the start going on, or of the last one that ended without a session.
    steps: Option<(StartSteps, Standing)>,
    /// The first message, while its session starts: what the chat shows of it.
    message: Option<(SharedString, Vec<ItemKey>)>,
    /// What the engine says of its steps, while it starts.
    following: Option<(StartProgress, Task<()>)>,
    /// Draws its card each second, while it starts.
    ticking: Option<Task<()>>,
    /// Stop's focus, given back to the composer as it goes.
    stop: FocusHandle,
    /// The chat's place while it starts: at its end as it begins.
    scroll: ScrollHandle,
    /// Why a message was refused, or could not go, no step of its start to blame.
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
                if start.waiting.is_some() {
                    if where_it_runs.read(cx).ready() {
                        if let Some(Waiting { message, options }) = start.waiting.take() {
                            start.go(message, options, window, cx);
                        }
                    } else {
                        // More is known of what it will do: its item read.
                        start.looks(cx);
                    }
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
            waiting: None,
            steps: None,
            message: None,
            following: None,
            ticking: None,
            stop: cx.focus_handle(),
            scroll: ScrollHandle::new(),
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

    /// Why a message was refused, or could not go: a start that failed at a step says it on its card.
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

    /// Its steps on their card `id`: while it starts, with Stop; once it failed or was stopped,
    /// until the next start.
    #[must_use]
    pub fn card(this: &Entity<Self>, id: &'static str, cx: &App) -> Option<StepsCard> {
        let start = this.read(cx);
        let (steps, standing) = start.steps.as_ref()?;
        let list = start.bridge.read(cx).sessions().read(cx);
        let agent = list.agent_for(start.agent.as_deref()).map(|agent| agent.name.as_str());
        let card = steps_card(id, steps, standing, agent, Timestamp::now());
        if !start.busy() {
            return Some(card);
        }
        let stopping = this.clone();
        Some(
            card.action(
                Button::new("start-stop", text("start.stop"))
                    .accessible_name(text("session.draft.stop"))
                    .variant(ButtonVariant::Ghost)
                    .size(ControlSize::Sm)
                    .track_focus(&start.stop)
                    .on_click(move |_, _, cx| stopping.update(cx, Self::stop)),
            ),
        )
    }

    /// The first message while its session starts: its text, the items its agent reads.
    #[must_use]
    pub fn message(&self) -> Option<(&SharedString, &[ItemKey])> {
        self.message.as_ref().map(|(text, items)| (text, items.as_slice()))
    }

    /// The chat's place while it starts.
    #[must_use]
    pub fn scroll(&self) -> &ScrollHandle {
        &self.scroll
    }

    /// `composer`, nothing to be sent from it while the session starts; it is written in all the
    /// same.
    #[must_use]
    pub fn composer(&self, composer: Composer) -> Composer {
        if self.busy() {
            composer.send_blocked(text("start.send_off"))
        } else {
            composer
        }
    }

    /// Gives the focus to `composer` when Stop has it, as Stop goes: the keyboard keeps a place.
    pub fn leave_stop(this: &Entity<Self>, composer: &Entity<ComposerState>, window: &mut Window, cx: &mut App) {
        if this.read(cx).stop.is_focused(window) {
            let focus = composer.read(cx).input().read(cx).focus_handle(cx);
            window.focus(&focus, cx);
        }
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
        self.message = Some((message.text.clone().into(), message.items.clone()));
        self.scroll.scroll_to_bottom();
        // From now on what it starts with holds: the agent, where it runs and how.
        self.where_it_runs
            .update(cx, |where_it_runs, cx| where_it_runs.hold(true, cx));
        // The last start's card goes.
        self.steps = None;
        if self.where_it_runs.read(cx).ready() {
            self.go(message, options, window, cx);
        } else {
            self.waiting = Some(Waiting { message, options });
            self.looks(cx);
        }
        self.seconds(cx);
        cx.notify();
    }

    /// Its repository is looked for: that step, going on since it began, then those likely to
    /// come.
    fn looks(&mut self, cx: &App) {
        let Some(waiting) = &self.waiting else { return };
        let where_it_runs = self.where_it_runs.read(cx);
        let since = self.steps.as_ref().and_then(|(steps, _)| steps.iter().next().cloned());
        let mut look = StartSteps::new([StartAction::Look {
            repository: where_it_runs.looking_for().map(str::to_owned),
        }]);
        look.begin(match since.map(|step| step.progress) {
            Some(StepProgress::Running { since }) => since,
            _ => Timestamp::now(),
        });
        let draft = SessionDraft {
            agent: self.agent.clone().unwrap_or_default(),
            workplace: where_it_runs
                .foreseen()
                .unwrap_or_else(|| where_it_runs.work_in(self.folders.root(cx))),
            options: waiting.options.clone(),
            before: look,
        };
        let steps = self.engine.start_steps(&draft, &waiting.message);
        self.steps = Some((steps, Standing::Starting));
    }

    /// Starts it now, where it runs. Answered, the session is its owner's to take; failed, the
    /// message is its owner's again.
    fn go(&mut self, message: FirstMessage, options: StartOptions, window: &mut Window, cx: &mut Context<Self>) {
        // Looked for before: done now, what was foreseen after it said by the engine from now on.
        let mut before = StartSteps::default();
        if let Some((mut steps, _)) = self.steps.take() {
            steps.done(Timestamp::now());
            before = steps.begun();
        }
        let agent = {
            let list = self.bridge.read(cx).sessions().read(cx);
            agent_to_start(list.agents(), self.agent.as_deref()).cloned()
        };
        let workplace = self.where_it_runs.read(cx).work_in(self.folders.root(cx));
        let mut draft = SessionDraft {
            agent: String::new(),
            workplace,
            options,
            before,
        };
        let agent = match agent {
            Ok(agent) => agent,
            Err(said) => {
                let mut steps = self.engine.start_steps(&draft, &message);
                steps.fail_at(&StartAction::Agent, Timestamp::now());
                self.ended(Some((steps, Standing::Failed(said))), cx);
                return;
            }
        };
        draft.agent = agent.id;
        let name = SharedString::from(agent.name);
        let starting = self.engine.start_with_message(draft, message);
        let progress = starting.steps();
        self.steps = Some((progress.now(), Standing::Starting));
        self.follow(progress.clone(), cx);
        self.starting = Some(cx.spawn_in(window, async move |start, cx| {
            // Dropped with this task (its owner closed, Stop): the start stops, what it made goes.
            let outcome = starting.await;
            let _ = start.update(cx, |start, cx| match outcome {
                Ok(started) => {
                    // Whatever was refused while it started no longer holds.
                    start.error = None;
                    start.ended(None, cx);
                    start.started = Some(SessionStarted { started, agent: name });
                    cx.emit(StartEvent::Started);
                }
                Err(error) => {
                    let steps = progress.now();
                    if steps.failed().is_some() {
                        start.ended(Some((steps, Standing::Failed(explain(&error)))), cx);
                    } else {
                        // Nothing began: what is refused is the message.
                        start.error = Some(explain(&error));
                        start.ended(None, cx);
                        cx.emit(StartEvent::Returned);
                    }
                }
            });
        }));
        cx.notify();
    }

    /// Shows the steps of `progress` as they go.
    fn follow(&mut self, progress: StartProgress, cx: &mut Context<Self>) {
        let mut going = progress.clone();
        let steps = cx.spawn(async move |start, cx| {
            while going.changed().await {
                let shown = start.update(cx, |start, cx| {
                    start.steps = Some((going.now(), Standing::Starting));
                    cx.notify();
                });
                if shown.is_err() {
                    break;
                }
            }
        });
        self.following = Some((progress, steps));
    }

    /// Draws its card again each second while it starts: its times go on.
    fn seconds(&mut self, cx: &mut Context<Self>) {
        self.ticking = self.busy().then(|| {
            cx.spawn(async move |start, cx| {
                loop {
                    cx.background_executor().timer(Duration::from_secs(1)).await;
                    if start.update(cx, |_, cx| cx.notify()).is_err() {
                        break;
                    }
                }
            })
        });
    }

    /// Its start ended, `without` a session: how, for its card, its owner told to take the
    /// message back. Everything is free to change again.
    fn ended(&mut self, without: Option<(StartSteps, Standing)>, cx: &mut Context<Self>) {
        self.starting = None;
        self.waiting = None;
        self.following = None;
        self.ticking = None;
        self.message = None;
        self.where_it_runs
            .update(cx, |where_it_runs, cx| where_it_runs.hold(false, cx));
        self.steps = without;
        if self.steps.is_some() {
            cx.emit(StartEvent::Returned);
        }
        cx.notify();
    }

    /// Stops the start going on or waiting (its card's Stop): as its owner going, it leaves
    /// nothing (a clone stops, the session made meanwhile is deleted with its agent).
    pub fn stop(&mut self, cx: &mut Context<Self>) {
        if !self.busy() {
            return;
        }
        // As the engine says now, not as last drawn.
        let mut steps = match (&self.following, &self.steps) {
            (Some((progress, _)), _) => progress.now(),
            (None, Some((steps, _))) => steps.clone(),
            (None, None) => StartSteps::default(),
        };
        steps.stop(Timestamp::now());
        self.ended(Some((steps, Standing::Stopped)), cx);
    }

    /// Says in `head` the agent it starts with, where it runs and how: as a session's head will.
    #[must_use]
    pub fn head(&self, head: DocumentHead, cx: &App) -> DocumentHead {
        let agent = start_picker_label(self.bridge.read(cx).sessions().read(cx).agents(), self.agent.as_deref());
        self.standing(self.where_it_runs.read(cx).head(head.part(IconName::Bot, agent)))
    }

    /// Says in `head` how its start stands, once there was one.
    #[must_use]
    pub fn standing(&self, head: DocumentHead) -> DocumentHead {
        let (state, said) = match &self.steps {
            Some((_, Standing::Starting)) => (AgentState::Working, "start.head.starting"),
            Some((_, Standing::Failed(_))) => (AgentState::Failed, "start.head.failed"),
            Some((_, Standing::Stopped)) => (AgentState::Idle, "start.head.stopped"),
            Some((_, Standing::Started)) | None => return head,
        };
        head.status(AgentStatus::new("start-state", state, text(said)))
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
        let start = start.settings_label(text("session.draft.settings")).setting(agent);
        WhereItRuns::settings(&state.where_it_runs, start, (ids.1, ids.2), cx)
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
