//! A session's tab: what the agent is doing, the conversation, and the composer. Several views
//! may show the same [`SessionModel`]; this one draws it and calls the engine.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use gargouille_engine::{Engine, Error};
use gargouille_model::agent::{
    Attachment, Command, ConfigCategory, ConfigChoice, ConfigChoices, ConfigKind, ConfigOption, ConfigValue, Entry,
    MessageRole, PermissionAnswer, PromptBlock, PromptContent, PromptSupport, QuestionAnswer, RequestId, SessionAbout,
    SessionState, SessionStatus, StopReason, ToolCallContent,
};
use gargouille_model::{ItemKey, Timestamp};
use gargouille_ui::{
    AgentStatus, Alert, AlertVariant, Button, ButtonVariant, Composer, ComposerEvent, ComposerState, ComposerStatus,
    ConfigMenu, ContextUsage, Conversation, ConversationStart, DocumentHead, DropdownMenu, IconName, Menu, MenuItem,
    MessageScrollerState, PlanCard, Prompt, QuestionEvent, QuestionFormState,
    tokens::{ControlSize, Space, Width},
};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, ClickEvent, Context, Entity, EventEmitter, Image, ImageFormat, Role, SharedString, Subscription, Task,
    TestSupportExt as _, Window, div,
};

use super::attachments::{Attachments, AttachmentsChanged, Pending};
use super::background::SessionBackground;
use super::changes::SessionChanges;
use super::conversation::{self, ConvRow};
use super::details::{context_said, cost_said};
use super::push::open_push;
use super::subagents::SessionSubagents;
use super::{OpenSession, SessionAction, act, agent_state};
use crate::parts::images::{Origin, file_changed};
use crate::parts::item::{ItemPanel, OpenItem};
use crate::state::{Bridge, SessionModel, explain};
use crate::text;

/// The largest tool call body read to show it in the conversation; larger ones are not shown.
const BODY_SHOWN: u64 = 256 * 1024;

/// What a session's tab shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionView {
    /// The conversation and the composer.
    Conversation,
    /// What its worktree changed (a session working in git).
    Changes,
}

/// The tab of one session.
pub struct SessionPanel {
    engine: Arc<Engine>,
    bridge: Entity<Bridge>,
    model: Entity<SessionModel>,
    scroller: Entity<MessageScrollerState>,
    composer: Entity<ComposerState>,
    rows: Rc<Vec<ConvRow>>,
    /// The first entry the rows show: earlier ones prepended move the reader's place.
    first_seq: Option<i64>,
    /// A page was asked for since the reader reached the top: one per arrival there.
    paged_at_top: bool,
    context: Rc<conversation::Context>,
    agent: SharedString,
    forms: HashMap<RequestId, Entity<QuestionFormState>>,
    bodies: HashMap<i64, ToolCallContent>,
    /// Bodies asked for, by entry and its last change.
    bodies_asked: HashSet<(i64, i64)>,
    /// The tool calls whose images were looked at, and when each had last changed.
    images_told: HashMap<i64, Timestamp>,
    /// The entries whose text was looked at for the files it shows: when each had last changed,
    /// and how many it showed.
    files_told: HashMap<i64, (Timestamp, usize)>,
    refused: HashMap<RequestId, SharedString>,
    /// The prompt sent, until its turn ends.
    prompting: Option<Task<()>>,
    /// A message given from outside the composer (a first message, review comments), until what
    /// it gives the agent is read.
    preparing: Option<Task<()>>,
    /// That message, read, until a prompt may go ([`SessionPanel::send_queued`]).
    queued: Option<Outgoing>,
    /// The cancel on its way.
    cancelling: Option<Task<()>>,
    /// The resume on its way.
    resuming: Option<Task<()>>,
    /// The answers on their way, by request.
    answering: HashMap<RequestId, Task<()>>,
    /// Bodies being read, by entry and its last change; each leaves once read.
    reading: HashMap<(i64, i64), Task<()>>,
    error: Option<SharedString>,
    /// Why it cannot be resumed, once tried.
    not_resumable: Option<SharedString>,
    /// The config options being set, by option.
    configuring: HashMap<String, Task<()>>,
    /// The commands the composer offers, as last given to it.
    commands: Vec<Command>,
    /// A sub-agent's cancel on its way.
    cancelling_subagent: Option<Task<()>>,
    /// What it shows.
    view: SessionView,
    /// What its worktree changed.
    changes: Entity<SessionChanges>,
    /// Its sub-agents at work, above its composer.
    subagents: Entity<SessionSubagents>,
    /// What it runs in the background, above its composer.
    background: Entity<SessionBackground>,
    /// Whether its plan's card is open: folded until the user opens it.
    plan_open: bool,
    /// The last push the user asked for, done.
    pushed: Option<gargouille_model::agent::Pushed>,
    /// In an item's tab: its events or its brief changing, the rows leading the conversation change.
    lead_changes: Option<Subscription>,
    /// On its start: the items the user removed the chip of, being unlinked
    /// ([`SessionPanel::leave_out`]), until the session no longer lists them.
    unlinking: HashMap<ItemKey, Task<()>>,
    /// The user sent the first message from its start: it is no longer on it.
    left_start: bool,
    /// What the next message has attached, shown as chips in the composer.
    attachments: Entity<Attachments>,
    /// What its agent takes in a prompt, while it is attached: each chip says how its
    /// attachment goes.
    support: Support,
    /// The images the user's messages sent, read to show them, by entry and block.
    images: HashMap<(i64, usize), std::sync::Arc<Image>>,
    /// Those asked for.
    images_asked: HashSet<(i64, usize)>,
    /// Those being read; each leaves once read.
    reading_images: HashMap<(i64, usize), Task<()>>,
    subscriptions: Vec<Subscription>,
}

/// A message on its way: its text, the blocks given with it (what a first message gives about
/// its items, review comments), what the user attached, and the composer's message it is, when
/// the user wrote it there: refused by the engine before anything went, it is given back.
struct Outgoing {
    text: String,
    blocks: Vec<PromptContent>,
    attachments: Vec<Pending>,
    written: Option<Prompt>,
    /// The session's first message, from its start: refused, the session is on its start again.
    first: bool,
}

impl Outgoing {
    /// `text`, given from outside the composer (a first message written elsewhere, review
    /// comments).
    fn given(text: String) -> Self {
        Self {
            text,
            blocks: Vec::new(),
            attachments: Vec::new(),
            written: None,
            first: false,
        }
    }

    /// What the user wrote in the composer, `prompt`, with what they attached.
    fn written(prompt: &Prompt, attachments: Vec<Pending>) -> Self {
        Self {
            text: prompt.text.clone(),
            blocks: Vec::new(),
            attachments,
            written: Some(prompt.clone()),
            first: false,
        }
    }
}

/// What a session's agent takes in a prompt, as the panel knows it.
enum Support {
    /// Not asked: the session has no agent attached.
    Unknown,
    /// Being asked.
    Reading(#[allow(dead_code, reason = "held: dropping it cancels the read")] Task<()>),
    /// What it takes.
    Known(PromptSupport),
    /// Asking failed: the engine decides when the message is sent.
    Failed,
}

/// Whether the engine refused `error`'s prompt before anything went: what the user wrote and
/// attached is theirs again.
fn refused(error: &Error) -> bool {
    matches!(error, Error::Prompt(_) | Error::Attachment(_) | Error::NotRunning(_))
}

/// Why a prompt cannot go now ([`SessionPanel::blocked`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Blocked {
    /// A sub-agent's session: it takes no prompt.
    Subagent,
    /// Detached or closed: no agent attached.
    Unavailable,
    /// A message given from outside is being made.
    Preparing,
    /// The agent waits for an answer.
    Waiting,
    /// A turn runs.
    Working,
}

impl EventEmitter<OpenSession> for SessionPanel {}
impl EventEmitter<OpenItem> for SessionPanel {}

impl std::fmt::Debug for SessionPanel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionPanel")
            .field("rows", &self.rows.len())
            .field("error", &self.error)
            .finish_non_exhaustive()
    }
}

impl SessionPanel {
    /// A tab on `model`, whose agent is called `agent`, about `item` when it is about one
    /// (both known before the session is read, when it was just started; read from it otherwise).
    pub fn new(
        bridge: &Entity<Bridge>,
        model: Entity<SessionModel>,
        agent: SharedString,
        item: Option<ItemKey>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let engine = Arc::clone(bridge.read(cx).engine());
        let item = item.or_else(|| about(&model, cx));
        let placeholder: SharedString = if agent.is_empty() {
            // Not read yet: named once it is, but the field keeps this.
            text("session.composer.placeholder_unknown").to_string().into()
        } else if let Some(key) = &item {
            rust_i18n::t!(
                "session.composer.placeholder_about",
                agent = agent,
                item = engine.reference(key)
            )
        } else {
            rust_i18n::t!("session.composer.placeholder", agent = agent)
        }
        .into_owned()
        .into();
        let composer = cx.new(|cx| {
            let mut state = ComposerState::new(placeholder, window, cx);
            state.set_home(model.read(cx).home().cloned());
            state
        });
        let scroller = cx.new(|cx| MessageScrollerState::new(0, cx));
        let changes = {
            let model = model.clone();
            cx.new(|cx| SessionChanges::new(model, cx))
        };
        let subagents = {
            let (engine, model) = (Arc::clone(&engine), model.clone());
            cx.new(|cx| SessionSubagents::new(engine, model, cx))
        };
        let background = {
            let (engine, model) = (Arc::clone(&engine), model.clone());
            cx.new(|cx| SessionBackground::new(engine, model, cx))
        };
        let attachments = cx.new(|_| Attachments::default());
        let subscriptions = vec![
            cx.observe_in(&model, window, |panel, _, window, cx| panel.model_changed(window, cx)),
            cx.subscribe_in(&composer, window, Self::composer_event),
            cx.subscribe(&subagents, |_, _, open: &OpenSession, cx| cx.emit(OpenSession(open.0))),
            cx.subscribe(&attachments, |_, _, AttachmentsChanged, cx| cx.notify()),
        ];
        let context = Rc::new(conversation::Context {
            agent: agent.clone(),
            about: item,
            home: model.read(cx).home().cloned(),
            files: conversation::shown_from(model.read(cx).summary()),
            panel: cx.entity().downgrade(),
            bodies: HashMap::new(),
            refused: HashMap::new(),
            brief: None,
            images: HashMap::new(),
        });
        let mut panel = Self {
            engine,
            bridge: bridge.clone(),
            model,
            scroller,
            composer,
            rows: Rc::new(Vec::new()),
            first_seq: None,
            paged_at_top: false,
            context,
            agent,
            forms: HashMap::new(),
            bodies: HashMap::new(),
            bodies_asked: HashSet::new(),
            images_told: HashMap::new(),
            files_told: HashMap::new(),
            refused: HashMap::new(),
            prompting: None,
            preparing: None,
            queued: None,
            cancelling: None,
            resuming: None,
            answering: HashMap::new(),
            reading: HashMap::new(),
            error: None,
            not_resumable: None,
            configuring: HashMap::new(),
            commands: Vec::new(),
            cancelling_subagent: None,
            view: SessionView::Conversation,
            changes,
            subagents,
            background,
            plan_open: false,
            pushed: None,
            lead_changes: None,
            unlinking: HashMap::new(),
            left_start: false,
            attachments,
            support: Support::Unknown,
            images: HashMap::new(),
            images_asked: HashSet::new(),
            reading_images: HashMap::new(),
            subscriptions,
        };
        panel.model_changed(window, cx);
        panel
    }

    /// What its composer asks.
    fn composer_event(
        &mut self,
        composer: &Entity<ComposerState>,
        event: &ComposerEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            // A message given from outside goes first, and a turn or a question is waited for:
            // refused, what is written stays in the field, what is attached among the chips.
            ComposerEvent::Send(_)
                if self.preparing.is_some()
                    || self.queued.is_some()
                    || matches!(self.blocked(cx), Some(Blocked::Working | Blocked::Waiting)) => {}
            ComposerEvent::Send(prompt) => self.send_written(composer, prompt, window, cx),
            ComposerEvent::Stop => self.cancel(cx),
            ComposerEvent::Attach(attached) => {
                let attached = attached.clone();
                self.attachments
                    .update(cx, |attachments, cx| attachments.attach(attached, cx));
            }
        }
    }

    /// The session shown.
    #[must_use]
    pub fn model(&self) -> &Entity<SessionModel> {
        &self.model
    }

    /// Whether a message given from outside the composer waits to go
    /// ([`SessionPanel::send_when_ready`]).
    #[must_use]
    pub fn has_queued(&self) -> bool {
        self.preparing.is_some() || self.queued.is_some()
    }

    /// Its composer.
    #[must_use]
    pub fn composer(&self) -> &Entity<ComposerState> {
        &self.composer
    }

    /// What its agent takes in a prompt, once known (while an agent is attached).
    #[must_use]
    pub fn prompt_support(&self) -> Option<PromptSupport> {
        match self.support {
            Support::Known(support) => Some(support),
            Support::Unknown | Support::Reading(_) | Support::Failed => None,
        }
    }

    /// How many images its messages sent were read, to show them.
    #[must_use]
    pub fn images_shown(&self) -> usize {
        self.images.len()
    }

    /// Its background work, above its composer.
    #[must_use]
    pub fn background(&self) -> &Entity<SessionBackground> {
        &self.background
    }

    /// What it shows.
    #[must_use]
    pub fn view(&self) -> SessionView {
        self.view
    }

    /// Shows `view`: the changes only for a session working in git.
    pub fn show(&mut self, view: SessionView, cx: &mut Context<Self>) {
        let view = if self.model.read(cx).worktree().is_some() {
            view
        } else {
            SessionView::Conversation
        };
        if view == self.view {
            return;
        }
        self.view = view;
        self.changes.update(cx, |changes, cx| match view {
            SessionView::Changes => changes.show(cx),
            SessionView::Conversation => changes.hide(),
        });
        cx.notify();
    }

    /// Opens the form pushing the session's worktree (and opening a pull request).
    pub fn push(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let panel = cx.entity().downgrade();
        open_push(
            &self.engine,
            &self.model,
            Rc::new(move |pushed, _, cx| {
                let _ = panel.update(cx, |panel, cx| {
                    panel.pushed = Some(pushed);
                    cx.notify();
                });
            }),
            window,
            cx,
        );
    }

    /// How many tool call bodies were read, to show them.
    #[must_use]
    pub fn bodies_read(&self) -> usize {
        self.bodies.len()
    }

    /// Whether a turn runs: the agent said so, or a prompt was sent and its turn has not ended
    /// (the agent may not have said it runs yet). Not while it waits for the user.
    fn running(&self, cx: &gpui_kit::App) -> bool {
        let model = self.model.read(cx);
        let state = model.state();
        if model.is_subagent() {
            // A sub-agent's turns are its parent's: it runs when its parent says so.
            return matches!(state, Some(SessionState::Running)) && !conversation::waits(model.entries());
        }
        if matches!(state, Some(SessionState::RequiresAction)) || conversation::waits(model.entries()) {
            return false;
        }
        self.prompting.is_some() || matches!(state, Some(SessionState::Running))
    }

    /// The reader is at the top: the page before is read, once until they leave it (a page that
    /// arrives keeps them where they were, so it does not read the next one). Called on every
    /// render: the model is only read unless there is a page to read.
    fn page_at_top(&mut self, cx: &mut Context<Self>) {
        if self.scroller.read(cx).logical_scroll_top().item_ix != 0 {
            self.paged_at_top = false;
        } else if !self.paged_at_top && self.model.read(cx).can_load_before() {
            self.paged_at_top = self.model.update(cx, SessionModel::load_before);
        }
    }

    /// The model changed: the rows are built again, and the scroller told which changed.
    fn model_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(summary) = self.model.read(cx).summary() {
            let linked = &summary.linked;
            self.unlinking.retain(|item, _| linked.contains(item));
        }
        if self.agent.is_empty() || self.model.read(cx).is_subagent() {
            self.name_agent(cx);
        }
        // The agent's commands, offered after a `/` (a sub-agent's are never offered: it takes
        // no prompt).
        let commands = {
            let model = self.model.read(cx);
            if model.is_subagent() {
                Vec::new()
            } else {
                model.commands().to_vec()
            }
        };
        if commands != self.commands {
            self.commands.clone_from(&commands);
            self.composer
                .update(cx, |composer, cx| composer.set_commands(commands, cx));
        }
        // Opened before the session was read: what it is about, and where its bare references are
        // read, and where its files show from, are known now.
        let item = self.context.about.clone().or_else(|| about(&self.model, cx));
        let home = self.model.read(cx).home().cloned();
        let files = conversation::shown_from(self.model.read(cx).summary());
        if self.context.about != item || self.context.home != home || self.context.files != files {
            self.composer.update(cx, |composer, _| composer.set_home(home.clone()));
            self.context = Rc::new(conversation::Context {
                about: item,
                home,
                files,
                ..self.context_now()
            });
            self.scroller.update(cx, |scroller, cx| scroller.remeasure(cx));
        }
        // A refusal shows only while its request waits.
        let waiting = conversation::waiting(self.model.read(cx).entries());
        let before = self.refused.len();
        self.refused.retain(|request, _| waiting.contains(request));
        if self.refused.len() != before {
            self.refresh_context(cx);
        }
        let (entries, key) = {
            let model = self.model.read(cx);
            (model.entries().to_vec(), model.key())
        };
        // A form per question: created here, with the window, never while drawing.
        for entry in &entries {
            if let gargouille_model::agent::Entry::Question { question, .. } = &entry.entry
                && !self.forms.contains_key(&question.id)
            {
                let form = cx.new(|cx| QuestionFormState::new(question.clone(), window, cx));
                let id = question.id;
                self.subscriptions
                    .push(cx.subscribe(&form, move |panel, _, QuestionEvent::Answer(answer), cx| {
                        panel.answer_question(id, answer.clone(), cx);
                    }));
                self.forms.insert(id, form);
            }
        }
        self.read_changed_files(&entries, cx);
        // Tool calls' bodies, read once shown (again when the call changed).
        for entry in &entries {
            let small = entry.body_bytes.is_some_and(|bytes| bytes <= BODY_SHOWN);
            if matches!(entry.entry, gargouille_model::agent::Entry::ToolCall(_))
                && small
                && self.bodies_asked.insert((entry.seq, entry.updated_at.0))
            {
                let asked = (entry.seq, entry.updated_at.0);
                let read = self.engine.tool_call_content(key, entry.seq);
                let task = cx.spawn(async move |panel, cx| {
                    let read = read.await;
                    let _ = panel.update(cx, |panel, cx| {
                        panel.reading.remove(&asked);
                        match read {
                            Ok(Some(body)) => {
                                panel.bodies.insert(asked.0, body);
                                panel.refresh_context(cx);
                                panel.rebuild_rows(cx);
                            }
                            Ok(None) => {}
                            // Asked again with the next change.
                            Err(_) => {
                                panel.bodies_asked.remove(&asked);
                            }
                        }
                    });
                });
                self.reading.insert(asked, task);
            }
        }
        self.read_images(&entries, cx);
        self.read_support(cx);
        self.rebuild_rows(cx);
        self.send_queued(window, cx);
    }

    /// The image files the agent's tool calls and messages in `entries` just named, read again
    /// when next shown.
    fn read_changed_files(&mut self, entries: &[gargouille_model::agent::TranscriptEntry], cx: &mut Context<Self>) {
        // An image an agent just read or edited shows as it is now, not as an earlier call's.
        for entry in entries {
            let Entry::ToolCall(call) = &entry.entry else { continue };
            let images = conversation::images_of(call);
            // Only a call that says some is told: one still running may end in the same instant.
            if !images.is_empty() && self.images_told.insert(entry.seq, entry.updated_at) != Some(entry.updated_at) {
                for path in images {
                    for origin in [
                        Origin::File(path.to_owned()),
                        Origin::Shown {
                            path: path.to_owned(),
                            folders: Arc::clone(&self.context.files),
                        },
                    ] {
                        file_changed(&origin, cx);
                    }
                }
            }
        }
        // So does one a message shows, once: the message may still be growing after it.
        for entry in entries {
            let changed = Some(&entry.updated_at) != self.files_told.get(&entry.seq).map(|(at, _)| at);
            if !changed {
                continue;
            }
            let files = conversation::files_shown(&entry.entry, &self.context.files);
            let told = self
                .files_told
                .insert(entry.seq, (entry.updated_at, files.len()))
                .map_or(0, |(_, told)| told);
            for origin in files.iter().skip(told) {
                file_changed(origin, cx);
            }
        }
    }

    /// The images the user's messages in `entries` sent, read once to show them. Those of
    /// entries no longer held (the model keeps a window of the transcript) are let go, and read
    /// again when shown again.
    fn read_images(&mut self, entries: &[gargouille_model::agent::TranscriptEntry], cx: &mut Context<Self>) {
        let key = self.model.read(cx).key();
        let held: HashSet<i64> = entries.iter().map(|entry| entry.seq).collect();
        self.images.retain(|(seq, _), _| held.contains(seq));
        self.images_asked.retain(|(seq, _)| held.contains(seq));
        for entry in entries {
            let Entry::Message {
                role: MessageRole::User,
                content,
                ..
            } = &entry.entry
            else {
                continue;
            };
            for (index, block) in content.iter().enumerate() {
                let asked = (entry.seq, index);
                if !matches!(block, PromptBlock::Image { .. }) || !self.images_asked.insert(asked) {
                    continue;
                }
                let read = self.engine.prompt_content(key, entry.seq, index);
                let task = cx.spawn(async move |panel, cx| {
                    let read = read.await;
                    let _ = panel.update(cx, |panel, cx| {
                        panel.reading_images.remove(&asked);
                        match read {
                            Ok(Some(PromptContent::Image { data, mime_type, .. })) => {
                                // A type the app cannot draw shows as a file.
                                if let Some(format) = ImageFormat::from_mime_type(&mime_type) {
                                    let image = Image::from_bytes(format, data.as_bytes().to_vec());
                                    panel.images.insert(asked, std::sync::Arc::new(image));
                                    panel.refresh_context(cx);
                                    cx.notify();
                                }
                            }
                            Ok(_) => {}
                            // Asked again with the next change.
                            Err(_) => {
                                panel.images_asked.remove(&asked);
                            }
                        }
                    });
                });
                self.reading_images.insert(asked, task);
            }
        }
    }

    /// What the agent takes in a prompt, asked once each time an agent is attached to the
    /// session; forgotten when none is.
    fn read_support(&mut self, cx: &mut Context<Self>) {
        let attached = {
            let model = self.model.read(cx);
            !model.is_subagent()
                && model
                    .summary()
                    .is_some_and(|summary| summary.status == SessionStatus::Open)
        };
        if !attached {
            self.support = Support::Unknown;
            return;
        }
        if !matches!(self.support, Support::Unknown) {
            return;
        }
        let asked = self.engine.prompt_support(self.model.read(cx).key());
        self.support = Support::Reading(cx.spawn(async move |panel, cx| {
            let support = asked.await;
            let _ = panel.update(cx, |panel, cx| {
                panel.support = match support {
                    Ok(support) => Support::Known(support),
                    Err(error) => {
                        tracing::debug!("what the agent takes is not known: {error}");
                        Support::Failed
                    }
                };
                cx.notify();
            });
        }));
    }

    /// Names the agent once the session and the agents are read: a sub-agent by what its
    /// parent calls it, so that what it asks is its own.
    fn name_agent(&mut self, cx: &mut Context<Self>) {
        let Some(summary) = self.model.read(cx).summary() else {
            return;
        };
        let name: SharedString = if summary.parent.is_some() {
            crate::state::session_title(&self.engine, summary).into()
        } else {
            let id = summary.agent.clone();
            let list = self.bridge.read(cx).sessions().read(cx);
            list.agents()
                .iter()
                .find(|agent| agent.id == id)
                .map_or(id, |agent| agent.name.clone())
                .into()
        };
        if name != self.agent {
            self.agent = name;
            self.refresh_context(cx);
        }
    }

    /// What the rows draw with, as it is now.
    fn context_now(&self) -> conversation::Context {
        conversation::Context {
            agent: self.agent.clone(),
            about: self.context.about.clone(),
            home: self.context.home.clone(),
            files: Arc::clone(&self.context.files),
            panel: self.context.panel.clone(),
            bodies: self.bodies.clone(),
            refused: self.refused.clone(),
            brief: self.context.brief.clone(),
            images: self.images.clone(),
        }
    }

    /// In the tab of the item it is about: what leads `item`'s timeline (its events, then its
    /// brief) leads the conversation, rows before the turns that scroll with them.
    pub fn lead_with_item(&mut self, item: Entity<ItemPanel>, cx: &mut Context<Self>) {
        self.lead_changes = Some(cx.observe(&item, |panel, item, cx| {
            let led = conversation::untold(
                ItemPanel::lead_drawn(&item, cx),
                panel.model.read(cx).entries(),
                panel.context.about.as_ref(),
            );
            if led != conversation::led_by(&panel.rows) {
                panel.rebuild_rows(cx);
            }
        }));
        self.context = Rc::new(conversation::Context {
            brief: Some(item),
            ..self.context_now()
        });
        self.rebuild_rows(cx);
    }

    /// A body read or an answer refused: the rows draw it, at their new height.
    fn refresh_context(&mut self, cx: &mut Context<Self>) {
        self.context = Rc::new(self.context_now());
        self.scroller.update(cx, |scroller, cx| scroller.remeasure(cx));
    }

    fn rebuild_rows(&mut self, cx: &mut Context<Self>) {
        let running = self.running(cx);
        let model = self.model.read(cx);
        // What the user did on another item than the conversation's names it.
        let (engine, about) = (&self.engine, self.context.about.as_ref());
        let named = |key: &ItemKey| (Some(key) != about).then(|| engine.reference(key).into());
        let rows = conversation::rows(
            model.entries(),
            model.more_before(),
            model.paging(),
            running,
            &self.forms,
            &named,
        );
        let led = self
            .context
            .brief
            .as_ref()
            .map_or_default(|item| ItemPanel::lead_drawn(item, cx));
        let led = conversation::untold(led, model.entries(), about);
        let rows = conversation::lead(rows, led);
        let first_seq = model.entries().first().map(|entry| entry.seq);
        let prepended = matches!((self.first_seq, first_seq), (Some(was), Some(now)) if now < was);
        self.first_seq = first_seq;
        let top = self.scroller.read(cx).logical_scroll_top();
        if let Some((range, count)) = conversation::splice(&self.rows, &rows) {
            self.scroller
                .update(cx, |scroller, cx| scroller.splice(range, count, cx));
        }
        // Earlier entries came before: the reader stays on the row they were reading (the first
        // one held, when they were on the marker above it), not on the first of the new ones.
        if prepended && let Some(place) = conversation::kept_place(&self.rows, &rows, top) {
            self.scroller
                .update(cx, |scroller, cx| scroller.scroll_to_offset(place, cx));
        }
        // Bodies and refusals change rows that compare equal: draw again.
        self.rows = Rc::new(rows);
        cx.notify();
    }

    /// The items the agent reads with the first message the user writes, while the session is
    /// on its start: started with several items chosen together (linked to it from the start,
    /// about none of them), nothing in its transcript yet. The links are what it reads: a chip
    /// removed unlinks its item. `None` for any other session, and
    /// once a message went.
    #[must_use]
    pub fn reads(&self, cx: &App) -> Option<Vec<ItemKey>> {
        let model = self.model.read(cx);
        let summary = model.summary()?;
        let on_start = !self.left_start
            && summary.about.is_none()
            && summary.parent.is_none()
            && !summary.linked.is_empty()
            && model.loaded()
            && model.entries().is_empty()
            && !model.more_before()
            && self.prompting.is_none()
            && !self.has_queued();
        on_start.then(|| {
            summary
                .linked
                .iter()
                .filter(|item| !self.unlinking.contains_key(item))
                .cloned()
                .collect()
        })
    }

    /// Leaves `item` out of what the agent reads: it is unlinked from the session, through the
    /// engine (dismissed: not offered again), so that the margin, the item's "Also in" and a
    /// restart say the same. Its chip goes at once; why it could not be unlinked is said, and
    /// it comes back.
    fn leave_out(&mut self, item: ItemKey, cx: &mut Context<Self>) {
        if self.unlinking.contains_key(&item) {
            return;
        }
        let dismissed = self.engine.dismiss_link(self.model.read(cx).key(), item.clone());
        let task = cx.spawn({
            let item = item.clone();
            async move |panel, cx| {
                let outcome = dismissed.await;
                // Unlinked, its chip stays away until the session no longer lists it
                // ([`SessionPanel::model_changed`]); not unlinked, it comes back.
                let _ = panel.update(cx, |panel, cx| {
                    if let Err(error) = outcome {
                        panel.unlinking.remove(&item);
                        panel.error = Some(explain(&error));
                    }
                    cx.notify();
                });
            }
        });
        self.unlinking.insert(item, task);
        cx.notify();
    }

    /// Sends what the user wrote in the composer, `prompt`, with what they attached: on a
    /// pre-drafts session's start, with the items its agent reads ([`SessionPanel::reads`], and
    /// those the message mentions) via [`Engine::item_context`], so the message stays what the
    /// user wrote with the item chips. The composer is told it was taken (`accept`). While an
    /// attachment cannot go, Send is blocked ([`SessionPanel::with_attachments`]); should one
    /// reach here, the message is refused, said why, and left in the field.
    fn send_written(
        &mut self,
        composer: &Entity<ComposerState>,
        prompt: &Prompt,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(refusal) = self
            .attachments
            .read(cx)
            .refusal(self.prompt_support(), prompt.text.len())
        {
            self.error = Some(refusal);
            cx.notify();
            return;
        }
        composer.update(cx, |composer, cx| composer.accept(prompt, window, cx));
        let attachments = self.attachments.update(cx, |attachments, cx| attachments.take(cx));
        let mut message = Outgoing::written(prompt, attachments);
        let Some(mut items) = self.reads(cx) else {
            self.dispatch(message, window, cx);
            return;
        };
        for item in &prompt.items {
            if !items.contains(item) {
                items.push(item.clone());
            }
        }
        self.left_start = true;
        message.first = true;
        if items.is_empty() {
            self.dispatch(message, window, cx);
            return;
        }
        let context = self.engine.item_context(self.model.read(cx).key(), items);
        self.prepare(message, without_failing(context), window, cx);
    }

    /// Where the session starts, before its first message: the composer in the middle of the
    /// column, the items its agent reads attached to it (`items`, each removable).
    fn render_start(&self, items: &[ItemKey], composer: Composer, cx: &mut Context<Self>) -> ConversationStart {
        let bridge = self.bridge.read(cx);
        super::conversation_start(
            "session-start",
            super::start::items_label(bridge, items),
            composer,
            super::Reads {
                items,
                chips: "session-start-chip",
            },
            bridge,
            |key| cx.listener(move |panel, _: &ClickEvent, _, cx| panel.leave_out(key.clone(), cx)),
            cx,
        )
    }

    /// Sends the prompt `prompt` makes (a message given from outside the composer: review
    /// comments, a first message), as the composer would: once made, and once a prompt may go (a
    /// detached or closed session reattached first, a turn or a question waited for). Until then
    /// the composer waits, and what is written in it stays there. When it cannot be made, nothing
    /// goes and the panel says why. A message already waiting is kept, and this one dropped, said
    /// so.
    pub fn send_when_ready(
        &mut self,
        prompt: impl std::future::Future<Output = Result<Vec<PromptContent>, Error>> + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.prepare(Outgoing::given(String::new()), prompt, window, cx);
    }

    /// Sends `message` once `blocks`, given with it, are made and a prompt may go
    /// ([`SessionPanel::send_queued`]). When they cannot be made, nothing goes, the panel says
    /// why, and what the user wrote and attached is theirs again. A message already waiting is
    /// kept, and this one dropped, said so (the composer never sends while one waits).
    fn prepare(
        &mut self,
        message: Outgoing,
        blocks: impl std::future::Future<Output = Result<Vec<PromptContent>, Error>> + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.preparing.is_some() || self.queued.is_some() {
            self.error = Some(text("session.already_waiting"));
            cx.notify();
            return;
        }
        self.preparing = Some(cx.spawn_in(window, async move |panel, cx| {
            let blocks = blocks.await;
            let _ = panel.update_in(cx, |panel, window, cx| {
                panel.preparing = None;
                match blocks {
                    Ok(blocks) => {
                        panel.queued = Some(Outgoing { blocks, ..message });
                        panel.send_queued(window, cx);
                    }
                    Err(error) => {
                        panel.error = Some(explain(&error));
                        panel.give_back(message, window, cx);
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Sends the message waiting, when a prompt may go as the composer says
    /// ([`SessionPanel::blocked`]): a detached or closed session is reattached first, one waiting
    /// for an answer or in a turn waits for it to end.
    fn send_queued(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.queued.is_none() {
            return;
        }
        match self.blocked(cx) {
            None => {
                if let Some(message) = self.queued.take() {
                    self.dispatch(message, window, cx);
                }
            }
            Some(Blocked::Unavailable) if self.resuming.is_none() && self.not_resumable.is_none() => self.resume(cx),
            Some(Blocked::Subagent) => {
                self.queued = None;
                self.error = Some(text("session.subagent.no_prompt"));
                cx.notify();
            }
            Some(_) => {}
        }
    }

    /// Why a prompt cannot go now, as the composer shows it; `None` when it may.
    fn blocked(&self, cx: &mut Context<Self>) -> Option<Blocked> {
        let model = self.model.read(cx);
        if model.summary().is_some_and(|summary| summary.parent.is_some()) {
            return Some(Blocked::Subagent);
        }
        let status = model.summary().map(|summary| summary.status);
        if matches!(status, Some(SessionStatus::Detached | SessionStatus::Closed)) {
            return Some(Blocked::Unavailable);
        }
        if self.preparing.is_some() {
            return Some(Blocked::Preparing);
        }
        if self.rows.iter().any(ConvRow::waits) || matches!(model.state(), Some(SessionState::RequiresAction)) {
            return Some(Blocked::Waiting);
        }
        if self.running(cx) {
            return Some(Blocked::Working);
        }
        None
    }

    /// Sends `message` to the agent through the engine ([`Engine::send_with`]): the text, the
    /// blocks given with it, then each attachment as the block the agent takes. A prompt the
    /// engine refuses before anything went gives back what the user wrote and attached.
    fn dispatch(&mut self, message: Outgoing, window: &mut Window, cx: &mut Context<Self>) {
        let key = self.model.read(cx).key();
        let Outgoing {
            text,
            blocks,
            attachments,
            written,
            first,
        } = message;
        let sent: Vec<Attachment> = attachments.iter().map(|pending| pending.attachment().clone()).collect();
        let turn = self.engine.send_with(key, text.clone(), blocks, sent);
        let kept = Outgoing {
            text,
            blocks: Vec::new(),
            attachments,
            written,
            first,
        };
        self.follow(turn, kept, window, cx);
    }

    /// Follows `turn`, the session's first, sent from its draft before this tab showed it: as a
    /// turn this tab sent, with nothing of it to give back (its draft kept what it refused).
    pub fn follow_turn(
        &mut self,
        turn: gargouille_engine::Handle<StopReason>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.follow(turn, Outgoing::given(String::new()), window, cx);
    }

    /// Follows `turn`, which `message` started, until it ends: meanwhile the composer says the
    /// agent works.
    fn follow(
        &mut self,
        turn: gargouille_engine::Handle<StopReason>,
        message: Outgoing,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.error = None;
        self.prompting = Some(cx.spawn_in(window, async move |panel, cx| {
            let ended = turn.await;
            let _ = panel.update_in(cx, |panel, window, cx| panel.turn_ended(ended, message, window, cx));
        }));
        self.scroller.update(cx, |scroller, cx| scroller.scroll_to_end(cx));
        self.rebuild_rows(cx);
    }

    /// The turn of `message` ended: why it failed is said, and a prompt refused before anything
    /// went gives back what the user wrote and attached.
    fn turn_ended(
        &mut self,
        ended: Result<StopReason, Error>,
        message: Outgoing,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.prompting = None;
        if let Err(error) = ended {
            if refused(&error) {
                self.give_back(message, window, cx);
            }
            self.error = Some(explain(&error));
        }
        self.rebuild_rows(cx);
        self.send_queued(window, cx);
    }

    /// `message`, which did not go, given back: what the user wrote back in the field as they
    /// wrote it, mentions and all (before what they wrote since), what they attached back among
    /// the chips (before what they attached since), and a first message's session back on its
    /// start.
    fn give_back(&mut self, message: Outgoing, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(prompt) = &message.written {
            self.composer
                .update(cx, |composer, cx| composer.restore(prompt, window, cx));
        }
        if message.first {
            self.left_start = false;
        }
        self.attachments
            .update(cx, |attachments, cx| attachments.put_back(message.attachments, cx));
    }

    /// Asks the agent to end its turn.
    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        let key = self.model.read(cx).key();
        let cancelled = self.engine.cancel_turn(key);
        self.cancelling = Some(cx.spawn(async move |panel, cx| {
            let outcome = cancelled.await;
            let _ = panel.update(cx, |panel, cx| {
                panel.cancelling = None;
                if let Err(error) = outcome {
                    panel.error = Some(explain(&error));
                }
                cx.notify();
            });
        }));
    }

    /// Reattaches the session to its agent.
    pub fn resume(&mut self, cx: &mut Context<Self>) {
        let key = self.model.read(cx).key();
        let resumed = self.engine.resume_session(key);
        self.error = None;
        self.resuming = Some(cx.spawn(async move |panel, cx| {
            let outcome = resumed.await;
            let _ = panel.update(cx, |panel, cx| {
                panel.resuming = None;
                match outcome {
                    Ok(()) => panel.not_resumable = None,
                    Err(Error::NotResumable { why, .. }) => {
                        panel.not_resumable = Some(
                            rust_i18n::t!("session.not_resumable", why = why.to_string())
                                .into_owned()
                                .into(),
                        );
                    }
                    Err(error) => panel.error = Some(explain(&error)),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Answers permission request `request`.
    pub fn answer_permission(&mut self, request: RequestId, answer: PermissionAnswer, cx: &mut Context<Self>) {
        let answered = self.engine.answer_permission(request, answer);
        self.answering(request, answered, cx);
    }

    /// Answers question `request` (checked by its form first).
    pub fn answer_question(&mut self, request: RequestId, answer: QuestionAnswer, cx: &mut Context<Self>) {
        let answered = self.engine.answer_question(request, answer);
        self.answering(request, answered, cx);
    }

    /// Waits for an answer to reach the agent; what refused it shows under the request.
    fn answering(&mut self, request: RequestId, answered: gargouille_engine::Handle<()>, cx: &mut Context<Self>) {
        self.refused.remove(&request);
        let task = cx.spawn(async move |panel, cx| {
            let outcome = answered.await;
            let _ = panel.update(cx, |panel, cx| {
                panel.answering.remove(&request);
                let waits = conversation::waiting(panel.model.read(cx).entries()).contains(&request);
                // Refused while it still waits: said under it.
                if let Err(error) = outcome
                    && waits
                {
                    let said: SharedString = match &error {
                        Error::InvalidAnswer(problems) => problems
                            .iter()
                            .map(ToString::to_string)
                            .collect::<Vec<_>>()
                            .join("\n")
                            .into(),
                        Error::UnknownRequest(_) => text("session.request.gone"),
                        error => explain(error),
                    };
                    panel.refused.insert(request, said);
                }
                panel.refresh_context(cx);
                panel.rebuild_rows(cx);
            });
        });
        self.answering.insert(request, task);
    }

    /// Sets config option `id` (called `name`) to `value`; what refused it is said.
    pub fn set_config_option(&mut self, id: String, name: String, value: ConfigValue, cx: &mut Context<Self>) {
        let key = self.model.read(cx).key();
        let set = self.engine.set_config_option(key, id.clone(), value);
        self.error = None;
        let option = id.clone();
        let task = cx.spawn(async move |panel, cx| {
            let outcome = set.await;
            let _ = panel.update(cx, |panel, cx| {
                panel.configuring.remove(&option);
                // The options as the agent answered come through the bridge, with the change.
                if let Err(error) = outcome {
                    panel.error = Some(
                        rust_i18n::t!("session.config.refused", option = name, why = explain(&error))
                            .into_owned()
                            .into(),
                    );
                }
                cx.notify();
            });
        });
        self.configuring.insert(id, task);
        cx.notify();
    }

    /// Cancels this sub-agent's work, when its parent says it may be.
    pub fn cancel_subagent(&mut self, cx: &mut Context<Self>) {
        let key = self.model.read(cx).key();
        let cancelled = self.engine.cancel_subagent(key);
        self.error = None;
        self.cancelling_subagent = Some(cx.spawn(async move |panel, cx| {
            let outcome = cancelled.await;
            let _ = panel.update(cx, |panel, cx| {
                panel.cancelling_subagent = None;
                if let Err(error) = outcome {
                    panel.error = Some(explain(&error));
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// The agent and its model, on one picker of the model's values: none when the agent offers
    /// no model to choose.
    fn model_picker(&self, cx: &mut Context<Self>) -> Option<DropdownMenu> {
        let option = self
            .model
            .read(cx)
            .config_options()
            .iter()
            .find(|option| is_model(option))?
            .clone();
        let ConfigKind::Select { current, options } = option.kind else {
            return None;
        };
        let value = choices(&options)
            .into_iter()
            .find(|choice| choice.value == current)
            .map_or_else(|| option.name.clone(), |choice| choice.name.clone());
        let said = rust_i18n::t!("session.config.agent_model", agent = self.agent, model = value).into_owned();
        let (id, name) = (option.id.clone(), option.name.clone());
        let panel = cx.entity().downgrade();
        Some(DropdownMenu::new(
            Button::new(gpui_kit::ElementId::Name(format!("session-config-{id}").into()), said)
                .variant(ButtonVariant::Ghost)
                .size(ControlSize::Sm),
            move |_, _| {
                let item = |choice: &ConfigChoice| {
                    let (panel, id, name) = (panel.clone(), id.clone(), name.clone());
                    let value = ConfigValue::Id(choice.value.clone());
                    MenuItem::new(choice.name.clone())
                        .checked(choice.value == current)
                        .on_click(move |_, _, cx| {
                            let _ = panel.update(cx, |panel, cx| {
                                panel.set_config_option(id.clone(), name.clone(), value.clone(), cx);
                            });
                        })
                };
                match &options {
                    ConfigChoices::Flat(values) => {
                        values.iter().fold(Menu::new(), |menu, choice| menu.item(item(choice)))
                    }
                    ConfigChoices::Grouped(groups) => groups.iter().fold(Menu::new(), |menu, group| {
                        group
                            .options
                            .iter()
                            .fold(menu.header(group.name.clone()), |menu, choice| menu.item(item(choice)))
                    }),
                }
            },
        ))
    }

    /// Every config option but the model, in one menu: the choices as titled sections, the
    /// switches after them. None when the agent offers no other.
    fn settings_menu(&self, cx: &mut Context<Self>) -> Option<ConfigMenu> {
        let options: Vec<ConfigOption> = ordered(self.model.read(cx).config_options())
            .into_iter()
            .filter(|option| !is_model(option))
            .collect();
        if options.is_empty() {
            return None;
        }
        let names: HashMap<String, String> = options
            .iter()
            .map(|option| (option.id.clone(), option.name.clone()))
            .collect();
        let panel = cx.entity().downgrade();
        Some(ConfigMenu::new(
            "session-settings",
            text("session.config.settings"),
            options,
            move |id, value, _, cx| {
                let name = names.get(id).cloned().unwrap_or_else(|| id.to_owned());
                let _ = panel.update(cx, |panel, cx| {
                    panel.set_config_option(id.to_owned(), name, value.clone(), cx);
                });
            },
        ))
    }

    /// How full the context is, when the agent said.
    fn usage(&self, cx: &Context<Self>) -> Option<ContextUsage> {
        let usage = self.model.read(cx).usage()?;
        let label = if let Some(cost) = &usage.cost {
            rust_i18n::t!(
                "session.usage.label_cost",
                context = context_said(usage),
                cost = cost_said(cost.amount, &cost.currency)
            )
        } else {
            rust_i18n::t!("session.usage.label", context = context_said(usage))
        };
        let view = ContextUsage::new("session-usage", usage.used, usage.size, label.into_owned());
        Some(match &usage.cost {
            Some(cost) => view.cost(cost_said(cost.amount, &cost.currency)),
            None => view,
        })
    }

    fn composer_status(&self, cx: &mut Context<Self>) -> ComposerStatus {
        let model = self.model.read(cx);
        let parent = model.summary().and_then(|summary| summary.parent);
        let status = model.summary().map(|summary| summary.status);
        match self.blocked(cx) {
            Some(Blocked::Subagent) => ComposerStatus::Unavailable {
                reason: text("session.subagent.no_prompt"),
                action: parent.map(|parent| {
                    Button::new("session-parent", text("session.subagent.parent"))
                        .size(ControlSize::Sm)
                        .on_click(cx.listener(move |_, _, _, cx| cx.emit(OpenSession(parent))))
                        .into_any_element()
                }),
            },
            Some(Blocked::Unavailable) => {
                let reason = self.not_resumable.clone().unwrap_or_else(|| {
                    text(if status == Some(SessionStatus::Closed) {
                        "session.closed"
                    } else {
                        "session.detached"
                    })
                });
                let action = self.not_resumable.is_none().then(|| {
                    Button::new("session-resume", text("session.resume"))
                        .variant(ButtonVariant::Primary)
                        .size(ControlSize::Sm)
                        .loading(self.resuming.is_some())
                        .on_click(cx.listener(|panel, _, _, cx| panel.resume(cx)))
                        .into_any_element()
                });
                ComposerStatus::Unavailable { reason, action }
            }
            Some(Blocked::Preparing) => ComposerStatus::progress(text("session.preparing")),
            Some(Blocked::Waiting) => {
                ComposerStatus::Waiting(rust_i18n::t!("session.waiting", agent = self.agent).into_owned().into())
            }
            Some(Blocked::Working) => ComposerStatus::Working,
            None if self.queued.is_some() => ComposerStatus::progress(text("session.queued")),
            None => ComposerStatus::Ready,
        }
    }

    /// Where its agent stands, in a word: for the head of the page it shows in.
    fn agent_status(&self, cx: &gpui_kit::App) -> AgentStatus {
        let model = self.model.read(cx);
        let status = model.summary().map_or(SessionStatus::Open, |summary| summary.status);
        // A prompt sent runs before its agent says so.
        let state = if self.running(cx) {
            Some(SessionState::Running)
        } else {
            model.state()
        };
        let background = super::running_in_background(
            model.background().unwrap_or_default(),
            model.subagents().unwrap_or_default(),
        );
        let (state, label) = agent_state(status, state.as_ref(), background, false);
        AgentStatus::new("session-state", state, label)
    }

    /// The head of the page it shows in, given `head` (with where its item lives, when it is
    /// about one): its agent and its folder (in git: the repository and the branch), where its
    /// agent stands, then its actions.
    pub fn head(&self, head: DocumentHead, cx: &mut Context<Self>) -> DocumentHead {
        let mut head = head.part(IconName::Bot, self.agent.clone());
        if let Some(summary) = self.model.read(cx).summary() {
            head = match self.model.read(cx).worktree() {
                Some(worktree) => head.part(IconName::FolderGit2, worktree.repository.clone()).part(
                    IconName::GitBranch,
                    worktree
                        .branch
                        .clone()
                        .map_or_else(|| text("session.details.in_clone"), SharedString::from),
                ),
                None => head.part(
                    IconName::Folder,
                    summary.folder.file_name().map_or_else(
                        || summary.folder.display().to_string(),
                        |name| name.to_string_lossy().into_owned(),
                    ),
                ),
            };
        }
        head.status(self.agent_status(cx)).trailing(self.render_actions(cx))
    }

    /// Its actions, at the end of its head: in git, what it shows and its push; then rename,
    /// done, close, delete.
    fn render_actions(&self, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        let in_git = {
            let model = self.model.read(cx);
            !model.is_subagent() && model.worktree().is_some()
        };
        let git = in_git.then(|| self.git_controls(cx));
        let model = self.model.read(cx);
        let summary = model.summary();
        let done = summary.is_some_and(|summary| summary.done_at.is_some());
        let child = summary.and_then(|summary| summary.parent.is_some().then_some(summary));
        // A sub-agent is closed and deleted with its parent, and cancelled only when allowed.
        let open = child.is_none() && summary.is_some_and(|summary| summary.status == SessionStatus::Open);
        let cancellable = child.is_some_and(|child| {
            child
                .subagent
                .as_ref()
                .is_some_and(|subagent| subagent.capabilities.cancel)
                && matches!(
                    model.state(),
                    Some(SessionState::Running | SessionState::RequiresAction)
                )
        });
        let title: SharedString = summary
            .map_or_else(String::new, |summary| {
                crate::state::session_title(&self.engine, summary)
            })
            .into();
        let (engine, key) = (Arc::clone(&self.engine), model.key());
        let act = |id: &'static str, icon: IconName, label: SharedString, action: SessionAction| {
            let (engine, title) = (Arc::clone(&engine), title.clone());
            Button::icon(id, icon, label)
                .variant(ButtonVariant::Ghost)
                .size(ControlSize::Sm)
                .on_click(move |_, window, cx| act(&engine, key, title.clone(), done, action, window, cx))
        };
        // A group of its own, for assistive technology: the head is the page's banner.
        let mut toolbar = div()
            .id("session-toolbar")
            .test_support()
            .role(Role::Toolbar)
            .aria_label(text("session.toolbar"))
            .flex()
            .items_center()
            .gap(Space::Xs)
            .when_some(git, |toolbar, ([conversation, changes], push)| {
                toolbar.child(conversation).child(changes).child(push)
            })
            .child(act(
                "session-rename",
                IconName::FilePen,
                text("session.rename"),
                SessionAction::Rename,
            ))
            .child(act(
                "session-done",
                if done { IconName::Undo2 } else { IconName::Check },
                text(if done { "session.not_done" } else { "session.done" }),
                SessionAction::ToggleDone,
            ));
        if open {
            toolbar = toolbar.child(act(
                "session-close",
                IconName::CircleX,
                text("session.close"),
                SessionAction::Close,
            ));
        }
        if cancellable {
            toolbar = toolbar.child(
                Button::icon(
                    "session-cancel-subagent",
                    IconName::CircleX,
                    text("session.subagent.cancel_this"),
                )
                .variant(ButtonVariant::Ghost)
                .size(ControlSize::Sm)
                .loading(self.cancelling_subagent.is_some())
                .on_click(cx.listener(|panel, _, _, cx| panel.cancel_subagent(cx))),
            );
        }
        if child.is_some() {
            return toolbar.into_any_element();
        }
        let checking = super::checking_delete(key, cx);
        toolbar
            .child(
                act(
                    "session-delete",
                    IconName::Trash,
                    text("session.delete"),
                    SessionAction::Delete,
                )
                .loading(checking)
                .disabled(checking),
            )
            .into_any_element()
    }

    /// What the last push did: the branch pushed to, the pull request opened (which opens in
    /// its tab).
    fn render_pushed(&self, cx: &mut Context<Self>) -> Option<gpui_kit::AnyElement> {
        let pushed = self.pushed.as_ref()?;
        let said: SharedString = if let Some(change) = &pushed.change {
            rust_i18n::t!(
                "session.pushed.opened",
                branch = pushed.branch,
                change = self.engine.reference(change)
            )
        } else {
            rust_i18n::t!("session.pushed", branch = pushed.branch)
        }
        .into_owned()
        .into();
        let open = pushed.change.clone().map(|change| {
            let label = rust_i18n::t!("session.pushed.open", change = self.engine.reference(&change)).into_owned();
            Button::new("session-pushed-open", label)
                .variant(ButtonVariant::Outline)
                .size(ControlSize::Sm)
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(OpenItem(change.clone()))))
        });
        Some(
            // Found by its id and named by its words: the design system's alert is neither.
            div()
                .id("session-pushed")
                .test_support()
                .role(Role::Status)
                .aria_label(said.clone())
                .flex()
                .flex_col()
                .gap(Space::Xs)
                .child(Alert::new("session-pushed-alert", AlertVariant::Success, said))
                .children(open.map(|open| div().flex().child(open)))
                .into_any_element(),
        )
    }

    /// A session working in git: what its tab shows (its conversation or its changes), and its
    /// push.
    fn git_controls(&self, cx: &mut Context<Self>) -> ([Button; 2], Button) {
        let view = self.view;
        let toggle = |id: &'static str, icon: IconName, label: &str, shows: SessionView| {
            Button::new(id, text(label))
                .leading_icon(icon)
                .variant(ButtonVariant::Ghost)
                .size(ControlSize::Sm)
                .selected(view == shows)
                .on_click(cx.listener(move |panel, _, _, cx| panel.show(shows, cx)))
        };
        let views = [
            toggle(
                "session-view-conversation",
                IconName::MessageCircle,
                "session.view.conversation",
                SessionView::Conversation,
            ),
            toggle(
                "session-view-changes",
                IconName::FileDiff,
                "session.view.changes",
                SessionView::Changes,
            ),
        ];
        let push = Button::icon("session-push", IconName::ArrowUp, text("session.push.title"))
            .variant(ButtonVariant::Ghost)
            .size(ControlSize::Sm)
            .on_click(cx.listener(|panel, _, window, cx| panel.push(window, cx)));
        (views, push)
    }

    /// `composer` taking attachments ([`super::attachments::attach_to`]), for this session's
    /// agent.
    fn with_attachments(&self, composer: Composer, cx: &mut Context<Self>) -> Composer {
        let written = self.composer.read(cx).input().read(cx).value().len();
        super::attachments::attach_to(
            composer,
            &self.attachments,
            self.prompt_support(),
            written,
            "session-attach",
            cx,
        )
    }

    /// The checklist its agent is on.
    fn render_plan(&self, cx: &mut Context<Self>) -> PlanCard {
        super::plan::card(self.model.read(cx).plan())
            .open(self.plan_open)
            .on_toggle(cx.listener(|panel, open: &bool, _, cx| {
                panel.plan_open = *open;
                cx.notify();
            }))
    }

    /// What went wrong, said above the composer: reading the session, what the user did, the file
    /// chooser, the turn's end.
    fn problems(&self, cx: &Context<Self>) -> Vec<SharedString> {
        let model_error = self.model.read(cx).error().cloned();
        let chooser_error = self.attachments.read(cx).error().cloned();
        [model_error, self.error.clone(), chooser_error, self.turn_problem(cx)]
            .into_iter()
            .flatten()
            .collect()
    }

    /// The turn's end, when it failed or stopped short: why.
    fn turn_problem(&self, cx: &Context<Self>) -> Option<SharedString> {
        match self.model.read(cx).state()? {
            SessionState::Idle { error: Some(error), .. } => Some(error.message.clone().into()),
            _ => None,
        }
    }
}

/// The blocks `context` gives, none when it fails (said in the log): a first message goes
/// without its items rather than not at all.
async fn without_failing<E: std::fmt::Display + 'static>(
    context: impl std::future::Future<Output = Result<Vec<PromptContent>, E>>,
) -> Result<Vec<PromptContent>, Error> {
    Ok(context.await.unwrap_or_else(|error| {
        tracing::warn!("the first message goes without its items: {error}");
        Vec::new()
    }))
}

/// The item `model`'s session is about.
fn about(model: &Entity<SessionModel>, cx: &Context<SessionPanel>) -> Option<ItemKey> {
    match model.read(cx).summary()?.about.as_ref()? {
        SessionAbout::Item(key) => Some(key.clone()),
    }
}

impl Render for SessionPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Scrolled to the top: the entries before are read. The scroller tells its observers only
        // when it starts or stops following the end, but every scroll draws the panel holding it
        // again, so the place is read here.
        self.page_at_top(cx);
        let (rows, context) = (Rc::clone(&self.rows), Rc::clone(&self.context));
        let conversation = Conversation::new(
            "session-conversation",
            &self.scroller,
            text("session.jump"),
            move |index, window, cx| match rows.get(index) {
                Some(row) => conversation::render(row, &context, window, cx),
                None => div().into_any_element(),
            },
        );
        let problems = self.problems(cx);
        let status = self.composer_status(cx);
        let mut composer = Composer::new(
            "session-composer",
            &self.composer,
            rust_i18n::t!("session.composer.label", agent = self.agent).into_owned(),
            text("session.composer.send"),
            text("session.composer.stop"),
        )
        .hint(text("session.composer.hint"))
        .status(status);
        // A sub-agent takes no prompt: nothing to attach.
        if !self.model.read(cx).is_subagent() {
            composer = self.with_attachments(composer, cx);
        }
        if let Some(picker) = self.model_picker(cx) {
            composer = composer.agent(picker);
        }
        if let Some(menu) = self.settings_menu(cx) {
            composer = composer.setting(menu);
        }
        if let Some(usage) = self.usage(cx) {
            composer = composer.usage(usage);
        }
        let changes = (self.view == SessionView::Changes).then(|| self.changes.clone());
        // On its start, the composer is in the middle of the column, what the agent reads on it.
        let (start, composer) = match self.reads(cx) {
            Some(items) if self.view == SessionView::Conversation => (
                Some(super::start::start_column(
                    "session-start-column",
                    Vec::new(),
                    self.render_start(&items, composer, cx),
                )),
                None,
            ),
            _ => (None, Some(composer)),
        };
        let pushed = self.render_pushed(cx);
        div()
            .id("session-panel")
            .test_support()
            .role(Role::Region)
            .aria_label(text("session.panel"))
            .size_full()
            .flex()
            .flex_col()
            .child(div().flex_1().min_h_0().map(|center| match (start, changes) {
                (Some(start), _) => center.child(start),
                (None, Some(changes)) => center.child(changes),
                (None, None) => center.child(conversation),
            }))
            .child(
                div()
                    .w_full()
                    .max_w(Width::Reading)
                    .mx_auto()
                    .px(Space::Xl)
                    .pb(Space::Md)
                    .flex()
                    .flex_col()
                    .gap(Space::Xs)
                    // Found by its id and named by its words: the design system's alert is neither.
                    .children(problems.into_iter().enumerate().map(|(index, problem)| {
                        div()
                            .id(("session-problem", index))
                            .test_support()
                            .role(Role::Alert)
                            .aria_label(problem.clone())
                            .child(Alert::new(
                                ("session-problem-alert", index),
                                AlertVariant::Destructive,
                                problem,
                            ))
                    }))
                    .children(pushed)
                    .when_some(
                        composer.filter(|_| self.view == SessionView::Conversation),
                        |bottom, composer| {
                            // Without steps, no card: no gap above the composer either.
                            let plan = (!self.model.read(cx).plan().is_empty()).then(|| self.render_plan(cx));
                            bottom
                                .children(plan)
                                .child(self.subagents.clone())
                                .child(self.background.clone())
                                .child(composer)
                        },
                    ),
            )
    }
}

/// `options` in the agent's order, but those about the model (its settings, its speed) right
/// after it, as ACP asks.
fn ordered(options: &[ConfigOption]) -> Vec<ConfigOption> {
    let by_model = |option: &ConfigOption| {
        matches!(
            option.category,
            Some(ConfigCategory::ModelConfig | ConfigCategory::Speed)
        )
    };
    let Some(model) = options
        .iter()
        .position(|option| option.category == Some(ConfigCategory::Model))
    else {
        return options.to_vec();
    };
    let mut ordered: Vec<ConfigOption> = Vec::with_capacity(options.len());
    for (at, option) in options.iter().enumerate() {
        if by_model(option) {
            continue;
        }
        ordered.push(option.clone());
        if at == model {
            ordered.extend(options.iter().filter(|option| by_model(option)).cloned());
        }
    }
    ordered
}

/// Whether `option` chooses the model: it has a picker of its own.
fn is_model(option: &ConfigOption) -> bool {
    option.category == Some(ConfigCategory::Model) && matches!(option.kind, ConfigKind::Select { .. })
}

/// Every value of an option, groups flattened.
fn choices(options: &ConfigChoices) -> Vec<&ConfigChoice> {
    match options {
        ConfigChoices::Flat(choices) => choices.iter().collect(),
        ConfigChoices::Grouped(groups) => groups.iter().flat_map(|group| &group.options).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn option(id: &str, category: Option<ConfigCategory>) -> ConfigOption {
        ConfigOption {
            id: id.into(),
            name: id.into(),
            description: None,
            category,
            kind: ConfigKind::Boolean { current: false },
        }
    }

    #[test]
    fn options_about_the_model_go_next_to_it() {
        let options = [
            option("mode", Some(ConfigCategory::Mode)),
            option("effort", Some(ConfigCategory::ThoughtLevel)),
            option("model", Some(ConfigCategory::Model)),
            option("fast", Some(ConfigCategory::Speed)),
            option("own", None),
            option("context", Some(ConfigCategory::ModelConfig)),
        ];
        let ids: Vec<String> = ordered(&options).into_iter().map(|option| option.id).collect();
        assert_eq!(ids, ["mode", "effort", "model", "fast", "context", "own"]);
        // Without a model, the agent's order.
        let ids: Vec<String> = ordered(&options[3..]).into_iter().map(|option| option.id).collect();
        assert_eq!(ids, ["fast", "own", "context"]);
    }
}
