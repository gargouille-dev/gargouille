//! A new session's tab before its first message: a draft (#693). It costs nothing: no agent
//! runs, no folder is made, nothing is stored; closing it leaves nothing. Its first message starts
//! the session ([`SessionStart`], as an item's tab does: the agent and where it runs chosen under
//! its composer), linked to the items it was opened with; then its tab shows the session
//! ([`DraftEvent::Started`]). While it starts, the message is in the chat with the start's steps
//! under it; nothing more is sent, and what is written meanwhile follows into the session's
//! composer. When the session cannot start, or the user stops it, the message is back in the
//! composer as it was written (its mentions items still), before what was written meanwhile, the
//! steps saying what happened. Closed while its session starts, the start stops and leaves
//! nothing.

use gargouille_model::ItemKey;
use gargouille_model::agent::{FirstMessage, StartOptions};
use gargouille_ui::tokens::Space;
use gargouille_ui::{Composer, ComposerEvent, ComposerState, ConversationStart, DocumentHead, Prompt, StepsCard};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, ClickEvent, Context, Entity, EventEmitter, Role, SharedString, Subscription, TestSupportExt as _, Window, div,
};

use super::attachments::{Attachments, AttachmentsChanged, Pending};
use super::folders::SessionFolders;
use super::session_start::{SessionStart, SessionStarted, StartEvent};
use super::workplace::ItemAbout;
use super::{Reads, conversation_start, first_message, starting_column};
use crate::state::Bridge;
use crate::text;

/// What a draft tells its tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DraftEvent {
    /// Its first message started the session: [`DraftPanel::take_started`] gives it.
    Started,
    /// The user asked for Settings › Agents, from its agent setting.
    AgentsSettings,
}

/// A new session's tab before its first message.
pub struct DraftPanel {
    bridge: Entity<Bridge>,
    composer: Entity<ComposerState>,
    /// What the user attached to the first message: kept until the session started.
    attachments: Entity<Attachments>,
    /// The items its agent reads with the first message, linked to the session; each removable.
    items: Vec<ItemKey>,
    /// Its start: the agent, where it runs, the first message's start.
    start: Entity<SessionStart>,
    /// The first message, out of the composer with what was attached to it, while its session
    /// starts.
    sending: Option<(Prompt, Vec<Pending>)>,
    /// The session started, until its tab takes it.
    started: Option<SessionStarted>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<DraftEvent> for DraftPanel {}

impl std::fmt::Debug for DraftPanel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DraftPanel")
            .field("items", &self.items)
            .field("sending", &self.sending.is_some())
            .finish_non_exhaustive()
    }
}

impl DraftPanel {
    /// A draft whose agent reads `items` with its first message, its scratch folder made under
    /// the root `settings.toml` names when it is sent.
    pub fn new(
        bridge: &Entity<Bridge>,
        folders: SessionFolders,
        items: Vec<ItemKey>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let composer = cx.new(|cx| ComposerState::new(placeholder(None, bridge, cx), window, cx));
        let list = bridge.read(cx).sessions().clone();
        let attachments = cx.new(|_| Attachments::default());
        let start = cx.new(|cx| SessionStart::new(bridge, folders, ItemAbout::Nothing, window, cx));
        let subscriptions = vec![
            // Where it runs says which repository the bare references written are in.
            cx.observe(&start, |draft, _, cx| draft.start_changed(cx)),
            cx.subscribe_in(&start, window, |draft, _, event: &StartEvent, window, cx| match event {
                StartEvent::Started => draft.started(window, cx),
                StartEvent::Returned => draft.returned(window, cx),
                StartEvent::Agent => draft.refresh_placeholder(window, cx),
                StartEvent::AgentsSettings => cx.emit(DraftEvent::AgentsSettings),
            }),
            cx.subscribe_in(
                &composer,
                window,
                |draft, _, event: &ComposerEvent, window, cx| match event {
                    ComposerEvent::Send(prompt) => draft.send(prompt, window, cx),
                    ComposerEvent::Attach(attached) => {
                        let attached = attached.clone();
                        draft
                            .attachments
                            .update(cx, |attachments, cx| attachments.attach(attached, cx));
                    }
                    // Its composer never shows Stop: its start's card does.
                    ComposerEvent::Stop => {}
                },
            ),
            cx.subscribe(&attachments, |_, _, AttachmentsChanged, cx| cx.notify()),
            // The agents, once read, are named in it.
            cx.observe_in(&list, window, |draft, _, window, cx| {
                draft.refresh_placeholder(window, cx);
            }),
        ];
        let home = start.read(cx).home(&items, cx);
        composer.update(cx, |composer, _| composer.set_home(home));
        Self {
            bridge: bridge.clone(),
            composer,
            attachments,
            items,
            start,
            sending: None,
            started: None,
            _subscriptions: subscriptions,
        }
    }

    /// What went wrong, said under it: the start, else the file chooser.
    fn problem(&self, cx: &App) -> Option<SharedString> {
        self.start
            .read(cx)
            .error()
            .cloned()
            .or_else(|| self.attachments.read(cx).error().cloned())
    }

    /// Its composer.
    #[must_use]
    pub fn composer(&self) -> &Entity<ComposerState> {
        &self.composer
    }

    /// Nothing done in it yet: no item to read, nothing written, nothing chosen, no start asked.
    #[must_use]
    pub fn untouched(&self, cx: &App) -> bool {
        self.items.is_empty()
            && self.start.read(cx).untouched(cx)
            && self.composer.read(cx).is_empty(cx)
            && self.attachments.read(cx).pending().is_empty()
    }

    /// What the user attached since its first message went: its session's composer's, once it
    /// started.
    pub fn take_attachments(&mut self, cx: &mut Context<Self>) -> Vec<Pending> {
        self.attachments.update(cx, Attachments::take)
    }

    /// The session its first message started, for its tab to show; once.
    pub fn take_started(&mut self) -> Option<SessionStarted> {
        self.started.take()
    }

    /// Names in the placeholder the agent it starts with, as known now.
    fn refresh_placeholder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let placeholder = placeholder(self.start.read(cx).agent(), &self.bridge, cx);
        let input = self.composer.read(cx).input().clone();
        input.update(cx, |input, cx| input.set_placeholder(placeholder, window, cx));
        cx.notify();
    }

    /// Leaves `item` out of what its agent reads: nothing exists yet, nothing else changes.
    fn leave_out(&mut self, item: &ItemKey, cx: &mut Context<Self>) {
        self.items.retain(|kept| kept != item);
        self.start_changed(cx);
    }

    /// What it starts with changed (where it runs, its items): the composer reads bare
    /// references in its only repository.
    fn start_changed(&mut self, cx: &mut Context<Self>) {
        let home = self.start.read(cx).home(&self.items, cx);
        self.composer.update(cx, |composer, _| composer.set_home(home));
        cx.notify();
    }

    /// The first message: the session starts with it. It leaves the composer for the chat, with
    /// what was attached to it; refused, it stays as it was written.
    fn send(&mut self, prompt: &Prompt, window: &mut Window, cx: &mut Context<Self>) {
        // The composer sends nothing while the session starts: this is a refusal all the same.
        if self.start.read(cx).busy() {
            return;
        }
        // What keeps an attachment from going is known before any agent starts (Send is
        // blocked then: should a message reach here, it is refused, said why).
        if let Some(refusal) = self.attachments.read(cx).refusal(None, prompt.text.len()) {
            self.start.update(cx, |start, cx| start.refuse(refusal, cx));
            return;
        }
        let mut items = self.items.clone();
        for item in &prompt.items {
            if !items.contains(item) {
                items.push(item.clone());
            }
        }
        self.composer
            .update(cx, |composer, cx| composer.accept(prompt, window, cx));
        let attached = self.attachments.update(cx, Attachments::take);
        let message = FirstMessage {
            text: prompt.text.clone(),
            attachments: attached.iter().map(|pending| pending.attachment().clone()).collect(),
            items,
            review: None,
        };
        let options = StartOptions {
            links: self.items.clone(),
            ..StartOptions::default()
        };
        self.sending = Some((prompt.clone(), attached));
        self.start
            .update(cx, |start, cx| start.start(message, options, window, cx));
    }

    /// Its session started: its tab is told.
    fn started(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(started) = self.start.update(cx, |start, _| start.take_started()) else {
            return;
        };
        self.sending = None;
        SessionStart::leave_stop(&self.start, &self.composer, window, cx);
        self.started = Some(started);
        cx.emit(DraftEvent::Started);
    }

    /// Its session did not start: the message is back in the composer with what was attached to
    /// it, before what was written and attached meanwhile.
    fn returned(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((prompt, attached)) = self.sending.take() {
            self.composer
                .update(cx, |composer, cx| composer.restore(&prompt, window, cx));
            self.attachments
                .update(cx, |attachments, cx| attachments.put_back(attached, cx));
        }
        SessionStart::leave_stop(&self.start, &self.composer, window, cx);
        cx.notify();
    }

    /// Where its conversation starts: `composer`, what its agent reads, its settings; over it, the
    /// `card` of its last start, when that one failed or was stopped.
    fn render_start(
        &self,
        composer: Composer,
        card: Option<StepsCard>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let bridge = self.bridge.read(cx);
        let start = conversation_start(
            "draft-start",
            super::start::items_label(bridge, &self.items),
            composer,
            Reads {
                items: &self.items,
                chips: "draft-chip",
            },
            bridge,
            |key| cx.listener(move |draft, _: &ClickEvent, _, cx| draft.leave_out(&key, cx)),
            cx,
        );
        let start = start.when_some(card, ConversationStart::above);
        let start = SessionStart::settings(&self.start, start, ("draft-agent", "draft-place", "draft-worktree"), cx);
        super::start::start_column("draft-start-column", Vec::new(), start)
    }

    /// Its tab's head, as a session's says its agent and where it works.
    pub fn head(&self, head: DocumentHead, cx: &App) -> DocumentHead {
        self.start.read(cx).head(head, cx)
    }
}

/// The composer's placeholder: asking agent `chosen` (or the default one), once the agents are
/// read.
fn placeholder(chosen: Option<&str>, bridge: &Entity<Bridge>, cx: &App) -> SharedString {
    let list = bridge.read(cx).sessions().read(cx);
    match list.agent_for(chosen) {
        Some(agent) => rust_i18n::t!("session.composer.placeholder", agent = agent.name)
            .into_owned()
            .into(),
        None => text("session.composer.placeholder_unknown"),
    }
}

impl Render for DraftPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let agent = self
            .bridge
            .read(cx)
            .sessions()
            .read(cx)
            .agent_for(self.start.read(cx).agent())
            .map(|agent| SharedString::from(agent.name.clone()));
        let composer_label: SharedString = match &agent {
            Some(agent) => rust_i18n::t!("session.composer.label", agent = agent)
                .into_owned()
                .into(),
            None => text("start.composer"),
        };
        let composer = Composer::new(
            "draft-composer",
            &self.composer,
            composer_label,
            text("session.composer.send"),
            text("session.composer.stop"),
        )
        .hint(text("session.composer.hint"));
        let written = self.composer.read(cx).input().read(cx).value().len();
        // What the user attached comes first, before the items the agent reads.
        let composer = super::attachments::attach_to(composer, &self.attachments, None, written, "draft-attach", cx);
        let composer = self.start.read(cx).composer(composer);
        let bridge = self.bridge.read(cx);
        let card = SessionStart::card(&self.start, "draft-steps", cx);
        let state = self.start.read(cx);
        let column = if state.busy() {
            let message = state.message().map(|(said, items)| {
                let home = state.home(items, cx);
                let message = first_message(said, items, "draft-given", home, bridge, cx);
                let attached = self.sending.iter().flat_map(|(_, attached)| attached);
                let chips: Vec<_> = attached.map(|pending| pending.chip(None, None)).collect();
                if chips.is_empty() {
                    message
                } else {
                    message.body(div().flex().flex_wrap().gap(Space::Xs).pt(Space::Xs).children(chips))
                }
            });
            starting_column("draft-chat", Vec::new(), message, card, state.scroll(), composer).into_any_element()
        } else {
            self.render_start(composer, card, cx).into_any_element()
        };
        div()
            .id("draft-panel")
            .test_support()
            .role(Role::Region)
            .aria_label(text("session.draft.panel"))
            .size_full()
            .flex()
            .flex_col()
            .child(div().flex_1().min_h_0().child(column))
            .children(
                self.problem(cx)
                    .map(|problem| super::start::start_problem("draft-problem", problem)),
            )
    }
}
