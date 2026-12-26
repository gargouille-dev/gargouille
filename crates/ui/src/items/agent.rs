use std::rc::Rc;

use gpui_kit::Focusable as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::component::{StyledExt as _, ThemeStyled as _};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, ClickEvent, ElementId, Entity, FocusHandle, FontWeight, Role, SharedString, StyleRefinement,
    TestSupportExt as _, Window, canvas, div,
};

use crate::display::ChipRemove;
use crate::keyboard;
use crate::measure::natural_width;
use crate::overlays::{Drawn, Escape, Tip};
use crate::theme::ActiveSurfaces as _;
use gpui_kit::component::bubble::{Bubble, BubbleVariant};
use gpui_kit::component::message::{
    Message as KitMessage, MessageAlignment, MessageContent, MessageFooter, MessageHeader,
};
use gpui_kit::component::message_scroller::{MessageScroller, MessageScrollerState};

use crate::tokens::{ControlSize, Radius, Space, Typography, TypographyExt as _, Width};
use crate::{Button, ButtonVariant, Hint, Kbd, Label, Popover, PopoverDismiss, PopoverSide, Textarea, TextareaState};

/// What an agent is doing about something.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentState {
    /// Blocked on the user: a question, a permission, a draft to post.
    NeedsYou,
    /// Running.
    Working,
    /// Finished; its result is ready.
    Done,
    /// Stopped on an error.
    Failed,
    /// Not running, and nothing to show for it: waiting for the next prompt, detached, closed.
    /// Drawn quietly, neither good nor bad news.
    Idle,
}

impl AgentState {
    /// Its colour: the attention colour for what needs the user, the accent while it works.
    pub(crate) fn color(self, cx: &App) -> gpui_kit::Hsla {
        let theme = cx.theme();
        match self {
            Self::NeedsYou => theme.warning,
            Self::Working => theme.primary,
            Self::Done => theme.success,
            Self::Failed => theme.danger,
            Self::Idle => theme.muted_foreground,
        }
    }
}

/// An agent's state as a dot and a word: on a row, a tab, a session.
#[derive(Debug, IntoElement)]
pub struct AgentStatus {
    style: StyleRefinement,
    id: ElementId,
    state: AgentState,
    label: SharedString,
}

impl AgentStatus {
    /// `state`, saying `label` (its translation: "Needs you", "Working"…).
    pub fn new(id: impl Into<ElementId>, state: AgentState, label: impl Into<SharedString>) -> Self {
        Self {
            style: StyleRefinement::default(),
            id: id.into(),
            state,
            label: label.into(),
        }
    }
}

impl RenderOnce for AgentStatus {
    fn render(mut self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let style = std::mem::take(&mut self.style);

        let color = self.state.color(cx);
        (div()
            .id(self.id.clone())
            .test_support()
            .role(Role::Status)
            .aria_label(self.label.clone())
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap(Space::Xs)
            .child(div().size(Space::Sm).rounded_full().bg(color))
            .child(
                Label::new(self.label)
                    .id((self.id, "label"))
                    .typography(Typography::Sm)
                    .text_color(color),
            ))
        .refine_style(&style)
    }
}

impl Styled for AgentStatus {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

type ClickHandler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// What the agent made of something, written onto it: a headline, why it matters, and the actions
/// it suggests. Nothing it suggests runs until the user clicks.
#[derive(IntoElement)]
pub struct Brief {
    style: StyleRefinement,
    id: ElementId,
    agent: SharedString,
    headline: SharedString,
    summary: Option<SharedString>,
    why: Option<SharedString>,
    meta: Option<SharedString>,
    actions: Vec<(SharedString, bool, Option<ClickHandler>)>,
    provenance: Option<SharedString>,
    rating: Option<Rating>,
    what_was_wrong: Option<WhatWasWrong>,
}

/// How the user rates what an agent wrote: the names of the two buttons, and what each does.
struct Rating {
    up: SharedString,
    down: SharedString,
    on_up: ClickHandler,
    on_down: ClickHandler,
}

impl Brief {
    /// A brief by `agent` ("Claude"), saying `headline`.
    pub fn new(id: impl Into<ElementId>, agent: impl Into<SharedString>, headline: impl Into<SharedString>) -> Self {
        Self {
            style: StyleRefinement::default(),
            id: id.into(),
            agent: agent.into(),
            headline: headline.into(),
            summary: None,
            why: None,
            meta: None,
            actions: Vec::new(),
            provenance: None,
            rating: None,
            what_was_wrong: None,
        }
    }

    /// A brief being written: a [`PendingBrief`], the placeholder its card shows until the
    /// agent answers.
    pub fn pending(id: impl Into<ElementId>, label: impl Into<SharedString>) -> PendingBrief {
        PendingBrief {
            style: StyleRefinement::default(),
            id: id.into(),
            label: label.into(),
        }
    }

    /// Who may see it and who wrote it, at its foot ("Only visible to you · written by
    /// claude/haiku").
    #[must_use]
    pub fn provenance(mut self, provenance: impl Into<SharedString>) -> Self {
        self.provenance = Some(provenance.into());
        self
    }

    /// 👍 and 👎 at its foot, named `up` and `down` (translated): the user's verdict on it, kept as
    /// feedback; with [`Brief::what_was_wrong`], 👎 asks what was wrong.
    #[must_use]
    pub fn rating(
        mut self,
        up: impl Into<SharedString>,
        down: impl Into<SharedString>,
        on_up: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
        on_down: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.rating = Some(Rating {
            up: up.into(),
            down: down.into(),
            on_up: Rc::new(on_up),
            on_down: Rc::new(on_down),
        });
        self
    }

    /// 👎 also asks what was wrong ([`WhatWasWrong`]), in a popover at its button. The 👎 itself
    /// is still the rating's `on_down`, as the question opens: answered or skipped, it counts.
    /// It opens from a click or from Enter or Space, so `on_down`'s `ClickEvent` is then a
    /// default one, with no position or modifiers.
    #[must_use]
    pub fn what_was_wrong(mut self, ask: WhatWasWrong) -> Self {
        self.what_was_wrong = Some(ask);
        self
    }

    /// What happened, in a sentence or two.
    #[must_use]
    pub fn summary(mut self, summary: impl Into<SharedString>) -> Self {
        self.summary = Some(summary.into());
        self
    }

    /// Why it is the user's business ("Your approval was reset").
    #[must_use]
    pub fn why(mut self, why: impl Into<SharedString>) -> Self {
        self.why = Some(why.into());
        self
    }

    /// When and how it was written, after the agent's name ("brief · 2 min ago").
    #[must_use]
    pub fn meta(mut self, meta: impl Into<SharedString>) -> Self {
        self.meta = Some(meta.into());
        self
    }

    /// Adds a suggested action; `primary` for the one it recommends.
    #[must_use]
    pub fn action(
        mut self,
        label: impl Into<SharedString>,
        primary: bool,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.actions.push((label.into(), primary, Some(Rc::new(on_click))));
        self
    }
}

impl RenderOnce for Brief {
    fn render(mut self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let style = std::mem::take(&mut self.style);

        let accent = cx.surfaces().agent_border;
        let has_actions = !self.actions.is_empty();
        let actions = self
            .actions
            .into_iter()
            .enumerate()
            .map(|(index, (label, primary, handler))| {
                let button = Button::new(ElementId::Name(format!("{}-action-{index}", self.id).into()), label)
                    .size(ControlSize::Sm)
                    .variant(if primary {
                        ButtonVariant::Primary
                    } else {
                        ButtonVariant::Outline
                    });
                match handler {
                    Some(handler) => button.on_click(move |event, window, cx| handler(event, window, cx)),
                    None => button,
                }
            });
        (card(self.id.clone(), Tone::Agent, cx)
            .test_support()
            .role(Role::Article)
            .aria_label(self.headline.clone())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(Space::Xs)
                    .child(Icon::new(IconName::Sparkles).text_color(accent))
                    .child(
                        Label::new(self.agent)
                            .id((self.id.clone(), "agent"))
                            .typography(Typography::Sm)
                            .font_weight(FontWeight::MEDIUM),
                    )
                    .children(
                        self.meta
                            .map(|meta| Label::secondary(meta).id((self.id.clone(), "meta"))),
                    ),
            )
            .child(
                Label::new(self.headline)
                    .id((self.id.clone(), "headline"))
                    .font_weight(FontWeight::SEMIBOLD),
            )
            .children(
                self.summary
                    .map(|summary| Label::new(summary).id((self.id.clone(), "summary"))),
            )
            .children(self.why.map(|why| Label::secondary(why).id((self.id.clone(), "why"))))
            .when(has_actions, |brief| {
                brief.child(div().flex().flex_wrap().gap(Space::Sm).children(actions))
            })
            .when(self.provenance.is_some() || self.rating.is_some(), |brief| {
                brief.child(footer(
                    self.id.clone(),
                    self.provenance,
                    self.rating,
                    self.what_was_wrong,
                    cx,
                ))
            }))
        .refine_style(&style)
    }
}

impl Styled for Brief {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

/// How a brief's card is coloured: what an agent wrote, or what stands in its place.
#[derive(Clone, Copy)]
enum Tone {
    /// The agent's colours: a brief, or one being written.
    Agent,
    /// No colour: nothing an agent wrote, as while briefs are off.
    Neutral,
}

/// The card a brief is written on, and whatever shows in its place: one inset, radius and
/// border for all of them, so the page's top block doesn't move as one replaces another.
fn card(id: ElementId, tone: Tone, cx: &App) -> gpui_kit::Stateful<gpui_kit::Div> {
    let card = div()
        .id(id)
        .flex()
        .flex_col()
        .gap(Space::Sm)
        .p(Space::Md)
        .rounded(Radius::Lg.get(cx))
        .border_1();
    match tone {
        Tone::Agent => {
            let surfaces = cx.surfaces();
            card.bg(surfaces.agent).border_color(surfaces.agent_border)
        }
        Tone::Neutral => card.border_color(cx.theme().border),
    }
}

/// A brief being written, made with [`Brief::pending`]: the brief's card saying its label
/// ("Writing the brief…") over two lines still loading, about as tall as a short brief, with no
/// actions. A `Status` named by its label; its lines stay still with reduced motion.
#[derive(Debug, IntoElement)]
pub struct PendingBrief {
    style: StyleRefinement,
    id: ElementId,
    label: SharedString,
}

impl RenderOnce for PendingBrief {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let accent = cx.surfaces().agent_border;
        let id = self.id;
        (card(id.clone(), Tone::Agent, cx)
            .test_support()
            .role(Role::Status)
            .aria_label(self.label.clone())
            // Its first line where the brief's is: the agent's mark, then what is happening.
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(Space::Xs)
                    .child(Icon::new(IconName::Sparkles).text_color(accent))
                    .child(Label::secondary(self.label).id((id.clone(), "label"))),
            )
            .child(crate::Skeleton::text(Typography::Md).id((id.clone(), "line-1")))
            .child(
                div()
                    .w(gpui_kit::relative(0.6))
                    .child(crate::Skeleton::text(Typography::Md).id((id, "line-2"))),
            ))
        .refine_style(&self.style)
    }
}

impl Styled for PendingBrief {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

/// What stands in a [`Brief`]'s place when there is none to show: the brief's card without its
/// colour (nothing an agent wrote), a [`Hint`]'s line in it, a `Status` named by its text. One
/// card for [`BriefOff`] and [`BriefFailed`], which differ in what their line says and offers.
#[derive(Debug)]
struct HintCard {
    id: ElementId,
    text: SharedString,
    hint: Hint,
    style: StyleRefinement,
}

impl HintCard {
    fn new(id: impl Into<ElementId>, text: impl Into<SharedString>, icon: IconName) -> Self {
        let id = id.into();
        let text = text.into();
        Self {
            hint: Hint::new(id.clone(), text.clone()).icon(icon),
            id,
            text,
            style: StyleRefinement::default(),
        }
    }

    fn render(self, cx: &App) -> impl IntoElement {
        (card(self.id, Tone::Neutral, cx)
            .test_support()
            .role(Role::Status)
            .aria_label(self.text)
            .child(self.hint.into_line(cx)))
        .refine_style(&self.style)
    }
}

/// What shows where a [`Brief`] would, while briefs are off (no model chosen): the brief's card
/// without its colour, saying so as a [`Hint`] does, a button to the settings that turn them on,
/// and a close its owner remembers. A `Status` named by its text. Made with [`Brief::off`].
#[derive(Debug, IntoElement)]
pub struct BriefOff(HintCard);

/// What shows where a [`Brief`] would when it could not be written: the brief's card without
/// its colour (nothing was written), saying so as a [`Hint`] does with its icon in the warning
/// tone (as [`ItemRow::failed`](crate::ItemRow::failed)'s marker), and a Retry button its owner
/// handles. A `Status` named by its text. Made with [`Brief::failed`].
#[derive(Debug, IntoElement)]
pub struct BriefFailed(HintCard);

impl Brief {
    /// Briefs are off: `text` says so and how to turn them on, translated by its owner ("Briefs
    /// are off: choose a model in Settings › AI providers").
    pub fn off(id: impl Into<ElementId>, text: impl Into<SharedString>) -> BriefOff {
        BriefOff(HintCard::new(id, text, IconName::Sparkles))
    }

    /// The brief could not be written: `text` says so, translated by its owner ("The brief
    /// couldn't be written"). A [`BriefFailed`], in the brief's place on the page.
    pub fn failed(id: impl Into<ElementId>, text: impl Into<SharedString>) -> BriefFailed {
        let mut card = HintCard::new(id, text, IconName::CircleAlert);
        card.hint = card.hint.tone(crate::tokens::Tone::Warning);
        BriefFailed(card)
    }
}

impl BriefOff {
    /// A button named `label` ("Open settings"), `{id}-action`, opening the settings.
    #[must_use]
    pub fn on_settings(
        mut self,
        label: impl Into<SharedString>,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.0.hint = self.0.hint.on_action(label, handler);
        self
    }

    /// A × button named `label` ("Dismiss"), `{id}-close`: the owner stops showing it, and
    /// remembers.
    #[must_use]
    pub fn on_close(
        mut self,
        label: impl Into<SharedString>,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.0.hint = self.0.hint.on_close(label, handler);
        self
    }
}

impl BriefFailed {
    /// A button named `label` ("Retry"), `{id}-action`, writing the brief again.
    #[must_use]
    pub fn on_retry(
        mut self,
        label: impl Into<SharedString>,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.0.hint = self.0.hint.on_action(label, handler);
        self
    }
}

impl RenderOnce for BriefOff {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        self.0.render(cx)
    }
}

impl RenderOnce for BriefFailed {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        self.0.render(cx)
    }
}

impl Styled for BriefOff {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.0.style
    }
}

impl Styled for BriefFailed {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.0.style
    }
}

/// The foot of a brief: who wrote it for whom, and the rating.
fn footer(
    id: ElementId,
    provenance: Option<SharedString>,
    rating: Option<Rating>,
    ask: Option<WhatWasWrong>,
    cx: &App,
) -> gpui_kit::Div {
    let rate = |id: ElementId, icon: IconName, label: SharedString| {
        Button::icon(id, icon, label)
            .variant(ButtonVariant::Ghost)
            .size(ControlSize::Sm)
    };
    div()
        .flex()
        .items_center()
        .gap(Space::Xs)
        .children(provenance.map(|provenance| {
            div()
                .flex()
                .items_center()
                .gap(Space::Xs)
                .child(Icon::new(IconName::Eye))
                .child(Label::secondary(provenance).id((id.clone(), "provenance")))
        }))
        .child(div().flex_1())
        .children(rating.map(|rating| {
            div()
                .flex()
                .child({
                    let on_up = rating.on_up;
                    rate((id.clone(), "up").into(), IconName::ThumbsUp, rating.up)
                        .on_click(move |event, window, cx| on_up(event, window, cx))
                })
                .child({
                    let down = rate((id.clone(), "down").into(), IconName::ThumbsDown, rating.down);
                    let on_down = rating.on_down;
                    match ask {
                        None => down
                            .on_click(move |event, window, cx| on_down(event, window, cx))
                            .into_any_element(),
                        Some(ask) => ask.at(id, down, on_down, cx),
                    }
                })
        }))
}

type SendHandler = Rc<dyn Fn(&SharedString, &mut Window, &mut App)>;
type Action = Rc<dyn Fn(&mut Window, &mut App)>;

/// The words of the question a brief's 👎 asks, translated by its owner.
#[derive(Debug, Clone)]
pub struct WhatWasWrongLabels {
    /// The question, and its form's name: "What was wrong?"
    pub title: SharedString,
    /// The field's name: "What was wrong".
    pub field: SharedString,
    /// "Send".
    pub send: SharedString,
    /// "Skip".
    pub skip: SharedString,
}

/// What a brief's 👎 asks ([`Brief::what_was_wrong`]): a popover at the button, with a field
/// (its state kept by the owner, who clears it), Send, which gives `on_send` its text, trimmed,
/// and closes, and Skip, which closes. Send waits for something written; Ctrl+Enter (Cmd+Enter
/// on macOS) sends too. The field has the focus when it opens, and Tab leaves it for Skip and
/// Send; Escape or a click outside closes it, and the focus goes back to 👎.
pub struct WhatWasWrong {
    field: Entity<TextareaState>,
    labels: WhatWasWrongLabels,
    on_send: SendHandler,
    default_open: bool,
}

impl WhatWasWrong {
    /// The question in `labels`' words, written in `field`; Send gives `on_send` the text.
    pub fn new(
        field: &Entity<TextareaState>,
        labels: WhatWasWrongLabels,
        on_send: impl Fn(&SharedString, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            field: field.clone(),
            labels,
            on_send: Rc::new(on_send),
            default_open: false,
        }
    }

    /// Opens it when first drawn, as a story shows it. Not a way to reopen it: opened so, the 👎
    /// does not count and the field does not take the focus (only the user's 👎 does both).
    #[must_use]
    pub fn default_open(mut self, open: bool) -> Self {
        self.default_open = open;
        self
    }

    /// The 👎 button `down` of the brief `id`, opening this question: `{id}-wrong`, a form.
    ///
    /// The 👎 counts as the question opens, from a click or from Enter or Space on the button
    /// (the popover takes those keys, the button's own click would miss them), so `on_down` is
    /// called there, with a default `ClickEvent`. The field takes the focus as it opens: the
    /// answer is typed at once.
    fn at(self, id: ElementId, down: Button, on_down: ClickHandler, cx: &App) -> AnyElement {
        let default_open = self.default_open;
        let focus = self.field.read(cx).focus_handle(cx);
        let ask = Rc::new(self);
        Popover::dismissable((id.clone(), "wrong-popover"), down, move |dismiss, _, cx| {
            ask.form(&id, dismiss, cx)
        })
        .side(PopoverSide::BelowEnd)
        .default_open(default_open)
        .keep_focus(&focus)
        .on_open_change(move |open, window, cx| {
            if *open {
                on_down(&ClickEvent::default(), window, cx);
            }
        })
        .into_any_element()
    }

    /// The question, its field, Send and Skip. Ctrl+Enter (Cmd+Enter on macOS) sends too, as
    /// Send shows; Tab leaves the field for Skip and Send.
    fn form(&self, id: &ElementId, dismiss: &PopoverDismiss, cx: &App) -> AnyElement {
        let part = |part: &'static str| -> ElementId { (id.clone(), part).into() };
        let blank = self.field.read(cx).value().trim().is_empty();
        // What Send does, from its button or its shortcut: the answer, trimmed, and it closes.
        let send: Action = {
            let (on_send, dismiss, field) = (self.on_send.clone(), dismiss.clone(), self.field.clone());
            Rc::new(move |window, cx| {
                let text = field.read(cx).value();
                let text = text.trim();
                if text.is_empty() {
                    return;
                }
                on_send(&SharedString::from(text.to_owned()), window, cx);
                dismiss.dismiss(window, cx);
            })
        };
        let on_key = send.clone();
        let button = Button::new(part("wrong-send"), self.labels.send.clone())
            .variant(ButtonVariant::Primary)
            .size(ControlSize::Sm)
            .disabled(blank)
            .on_click(move |_, window, cx| send(window, cx));
        let skip = {
            let dismiss = dismiss.clone();
            Button::new(part("wrong-skip"), self.labels.skip.clone())
                .variant(ButtonVariant::Ghost)
                .size(ControlSize::Sm)
                .on_click(move |_, window, cx| dismiss.dismiss(window, cx))
        };
        div()
            .id(part("wrong"))
            .test_support()
            .role(Role::Form)
            .aria_label(self.labels.title.clone())
            .capture_key_down(move |event, window, cx| {
                if keyboard::sends(event, cx) {
                    cx.stop_propagation();
                    on_key(window, cx);
                }
            })
            .w(Width::Dock)
            .flex()
            .flex_col()
            .gap(Space::Sm)
            .child(
                Label::new(self.labels.title.clone())
                    .id(part("wrong-title"))
                    .font_weight(FontWeight::MEDIUM),
            )
            .child(Textarea::new(part("wrong-field"), &self.field, self.labels.field.clone()).prose(true))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(Space::Sm)
                    .child(skip)
                    // Its shortcut beside Send, the button it presses.
                    .child(Kbd::new(part("wrong-send-key"), keyboard::send_shortcut(cx)))
                    .child(button),
            )
            .into_any_element()
    }
}

impl std::fmt::Debug for WhatWasWrong {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WhatWasWrong")
            .field("labels", &self.labels)
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for Brief {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Brief")
            .field("id", &self.id)
            .field("headline", &self.headline)
            .finish_non_exhaustive()
    }
}

/// Who wrote a [`Message`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Author {
    /// The user.
    You,
    /// An agent.
    Agent,
}

/// The group a [`Message`]'s actions show on hover in.
const MESSAGE_GROUP: &str = "message";

/// One message of a conversation with an agent: the user's in a quiet bubble at the end, the
/// agent's as text under its name, the full width. Its actions (copy, rate) show on hover.
///
/// Follows [shadcn-svelte's message](https://www.shadcn-svelte.com/docs/components/message) and
/// [bubble](https://www.shadcn-svelte.com/docs/components/bubble), on gpui-kit's.
#[derive(IntoElement)]
pub struct Message {
    style: StyleRefinement,
    id: ElementId,
    author: Author,
    name: SharedString,
    time: Option<SharedString>,
    body: Vec<AnyElement>,
    actions: Vec<Button>,
}

impl Message {
    /// A message by `author`, named `name` ("You", "Claude").
    pub fn new(id: impl Into<ElementId>, author: Author, name: impl Into<SharedString>) -> Self {
        Self {
            style: StyleRefinement::default(),
            id: id.into(),
            author,
            name: name.into(),
            time: None,
            body: Vec::new(),
            actions: Vec::new(),
        }
    }

    /// What was said: [`Markdown`](crate::Markdown), a [`Trace`](crate::Trace), a
    /// [`Plan`](crate::Plan); repeat for several, one under the other.
    #[must_use]
    pub fn body(mut self, body: impl IntoElement) -> Self {
        self.body.push(body.into_any_element());
        self
    }

    /// When it was said ("20m"), by its name.
    #[must_use]
    pub fn time(mut self, time: impl Into<SharedString>) -> Self {
        self.time = Some(time.into());
        self
    }

    /// Adds an action shown on hover: an icon [`Button`] (copy, 👍, 👎, retry).
    #[must_use]
    pub fn action(mut self, button: Button) -> Self {
        self.actions.push(button);
        self
    }
}

impl RenderOnce for Message {
    fn render(mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let style = std::mem::take(&mut self.style);

        // Its actions show on hover, and while the keyboard is on one of them: Tab reaches them.
        let focus = window.use_keyed_state((self.id.clone(), "focus"), cx, |_, cx| cx.focus_handle());
        let focus = focus.read(cx).clone();
        let focused = focus.contains_focused(window, cx);
        let muted = cx.theme().muted_foreground;
        let mine = self.author == Author::You;
        let id = self.id.clone();
        let body = div().flex().flex_col().gap(Space::Md).children(self.body);
        let content = if mine {
            MessageContent::new().bubble(
                Bubble::new()
                    .with_variant(BubbleVariant::Muted)
                    .alignment(MessageAlignment::End)
                    .child(body),
            )
        } else {
            MessageContent::new().w_full().child(body.w_full())
        };
        let header = (!mine).then(|| {
            MessageHeader::new().child(
                div()
                    .flex()
                    .items_center()
                    .gap(Space::Xs)
                    .child(Icon::new(IconName::Bot).text_color(muted))
                    .child(
                        Label::new(self.name.clone())
                            .id((id.clone(), "name"))
                            .typography(Typography::Sm)
                            .font_weight(FontWeight::MEDIUM),
                    )
                    .children(
                        self.time
                            .clone()
                            .map(|time| Label::secondary(time).id((id.clone(), "time"))),
                    ),
            )
        });
        let footer = (!self.actions.is_empty() || (mine && self.time.is_some())).then(|| {
            MessageFooter::new().child(
                crate::keyboard::quiet_until_hovered(
                    div()
                        .id((id.clone(), "actions"))
                        .test_support()
                        .flex()
                        .items_center()
                        .gap(Space::Xxs),
                    MESSAGE_GROUP,
                    focused,
                )
                .when(mine, |footer| {
                    footer.children(self.time.map(|time| Label::secondary(time).id((id.clone(), "time"))))
                })
                .children(
                    self.actions
                        .into_iter()
                        .map(|button| button.variant(ButtonVariant::Ghost).size(ControlSize::Sm)),
                ),
            )
        });
        (div()
            .id(self.id)
            .test_support()
            .role(Role::Article)
            .aria_label(self.name)
            .group(MESSAGE_GROUP)
            .track_focus(&focus)
            .w_full()
            .child(
                KitMessage::new()
                    .alignment(if mine {
                        MessageAlignment::End
                    } else {
                        MessageAlignment::Start
                    })
                    .when_some(header, KitMessage::header)
                    .content(content)
                    .when_some(footer, KitMessage::footer),
            ))
        .refine_style(&style)
    }
}

impl Styled for Message {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl std::fmt::Debug for Message {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Message")
            .field("id", &self.id)
            .field("author", &self.author)
            .finish_non_exhaustive()
    }
}

type RowRenderer = Box<dyn FnMut(usize, &mut Window, &mut App) -> AnyElement>;

/// A conversation with an agent, scrolling: its messages and markers centred at the reading
/// width. It follows what the agent writes while the reader is at the end; scrolled up, a
/// button jumps back to the latest. Only what is visible is drawn.
///
/// A tab stop: Home scrolls to its start, End to the latest.
///
/// With older messages not loaded yet ([`Conversation::earlier`]), a button to load them comes
/// first, above the oldest message: it scrolls with the conversation, so it shows exactly while
/// the start does. [`Conversation::shows_start`] tells the same, to load them without a click.
/// Loaded with [`MessageScrollerState::prepend`], they keep the reader where they were; pressing
/// the button gives the focus to the conversation, as the button scrolls out of sight.
///
/// Follows [shadcn-svelte's message scroller](https://www.shadcn-svelte.com/docs/components/message-scroller), on gpui-kit's.
#[derive(IntoElement)]
pub struct Conversation {
    style: StyleRefinement,
    id: ElementId,
    state: Entity<MessageScrollerState>,
    jump: SharedString,
    row: RowRenderer,
    earlier: Option<(SharedString, ClickHandler)>,
    earlier_loading: bool,
}

impl Conversation {
    /// The space between two of its rows. What its owner draws in line with them (the rows that
    /// lead a [`ConversationStart`](crate::ConversationStart) before the conversation takes the column) keeps the same
    /// pitch with it.
    pub const ROW_GAP: Space = Space::Md;

    /// The conversation whose rows `state` counts, each drawn by `row`; `jump` names the button
    /// back to the latest ("Jump to latest", translated).
    pub fn new<E: IntoElement>(
        id: impl Into<ElementId>,
        state: &Entity<MessageScrollerState>,
        jump: impl Into<SharedString>,
        mut row: impl FnMut(usize, &mut Window, &mut App) -> E + 'static,
    ) -> Self {
        Self {
            style: StyleRefinement::default(),
            id: id.into(),
            state: state.clone(),
            jump: jump.into(),
            row: Box::new(move |index, window, cx| row(index, window, cx).into_any_element()),
            earlier: None,
            earlier_loading: false,
        }
    }

    /// Older messages are left to load: a button named `label` ("Load earlier messages"), above
    /// the oldest message, loads them.
    #[must_use]
    pub fn earlier(
        mut self,
        label: impl Into<SharedString>,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.earlier = Some((label.into(), Rc::new(handler)));
        self
    }

    /// The older messages are loading: the button shows a spinner and takes no click.
    #[must_use]
    pub fn earlier_loading(mut self, loading: bool) -> Self {
        self.earlier_loading = loading;
        self
    }

    /// Whether the start of the conversation `state` scrolls shows: scrolled to the top, or
    /// everything fits without scrolling. While it does, the older messages are the next to read.
    ///
    /// For a `state` aligned to the top, the default. One aligned to the bottom
    /// (`MessageScrollerState::with_alignment`) reports no row at its top while it shows its end,
    /// so a short conversation there does not count as showing its start; the button of
    /// [`Conversation::earlier`] shows in its first row all the same.
    #[must_use]
    pub fn shows_start(state: &Entity<MessageScrollerState>, cx: &App) -> bool {
        let top = state.read(cx).logical_scroll_top();
        top.item_ix == 0 && top.offset_in_item <= gpui_kit::Pixels::ZERO
    }
}

/// The button that loads a conversation's older messages, above its oldest message.
#[derive(Clone, IntoElement)]
struct EarlierButton {
    id: ElementId,
    label: SharedString,
    handler: ClickHandler,
    loading: bool,
    /// The conversation's focus.
    log: FocusHandle,
}

impl RenderOnce for EarlierButton {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let (handler, log) = (self.handler, self.log);
        div()
            .flex()
            .justify_center()
            .pt(Space::Sm)
            .pb(Conversation::ROW_GAP)
            .child(
                Button::new(self.id, self.label)
                    .leading_icon(IconName::ArrowUp)
                    .variant(ButtonVariant::Outline)
                    .size(ControlSize::Sm)
                    .loading(self.loading)
                    .on_click(move |event, window, cx| {
                        // The older messages go in above, the reader staying where they were: the
                        // button scrolls out of sight, and out of the drawn rows. The focus stays in
                        // the conversation; Home brings the button back.
                        window.focus(&log, cx);
                        handler(event, window, cx);
                    }),
            )
    }
}

impl RenderOnce for Conversation {
    fn render(mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let style = std::mem::take(&mut self.style);

        let (focus, ring) = keyboard::tab_stop(&self.id, window, cx);
        // Drawn with the rows, each time: the button always says and does what it was last given.
        let earlier_id: ElementId = (self.id.clone(), "earlier").into();
        let earlier = self.earlier.map(|(label, handler)| EarlierButton {
            id: earlier_id,
            label,
            handler,
            loading: self.earlier_loading,
            log: focus.clone(),
        });
        let keys = self.state.clone();
        let mut row = self.row;
        let background = cx.surfaces().island;
        (div()
            .id(self.id.clone())
            .test_support()
            .role(Role::Log)
            .size_full()
            .track_focus(&focus)
            .on_key_down(move |event, _, cx| {
                if event.keystroke.modifiers.modified() {
                    return;
                }
                match event.keystroke.key.as_str() {
                    "home" => keys.update(cx, |state, cx| {
                        state.scroll_to_item(0, cx);
                    }),
                    "end" => keys.update(cx, |state, cx| state.scroll_to_end(cx)),
                    _ => return,
                }
                cx.stop_propagation();
            })
            .when(ring, |log| log.focus_ring_style(window, cx))
            .child(
                MessageScroller::new((self.id, "scroller"), self.state, move |index, window, cx| {
                    div()
                        .w_full()
                        .max_w(Width::Reading)
                        .mx_auto()
                        .px(Space::Xl)
                        // The button that loads earlier messages comes first, above the oldest.
                        .when_some(earlier.clone().filter(|_| index == 0), |first, button| {
                            first.child(button)
                        })
                        .child(row(index, window, cx))
                })
                // One gap of the spacing scale between rows, instead of the kit's.
                .with_row_style(StyleRefinement::default().px_0().pt_0().pb(Self::ROW_GAP))
                .with_jump_button_label(self.jump)
                .with_bottom_fade(background)
                .size_full(),
            ))
        .refine_style(&style)
    }
}

impl Styled for Conversation {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl std::fmt::Debug for Conversation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Conversation")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

/// Something given to the agent as context: an item, a task, a file. A small pill with its mark
/// and name. A name longer than its room (the share of a row it is given) is cut in its middle,
/// so a reference keeps its owner and its number. It is whole in its accessible name and its
/// tooltip (`{id}-label-tip`), shown on hover and while its × has the focus from the keyboard,
/// Escape hiding it.
#[derive(IntoElement)]
pub struct ContextChip {
    style: StyleRefinement,
    id: ElementId,
    label: SharedString,
    words: Option<SharedString>,
    leading: Option<AnyElement>,
    remove: Option<(SharedString, ClickHandler)>,
    remove_focus: Option<FocusHandle>,
    show_tip: bool,
}

impl ContextChip {
    /// A chip naming `label`.
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            style: StyleRefinement::default(),
            id: id.into(),
            label: label.into(),
            words: None,
            leading: None,
            remove: None,
            remove_focus: None,
            show_tip: false,
        }
    }

    /// Its id.
    pub(crate) fn id(&self) -> &ElementId {
        &self.id
    }

    /// Its ×'s focus, given by the [`Composer`](crate::Composer) it is in, which moves the focus
    /// when it goes.
    pub(crate) fn remove_focus(mut self, focus: FocusHandle) -> Self {
        self.remove_focus = Some(focus);
        self
    }

    /// A × that removes it, named `label` ("Leave out KEY-1288"), its tooltip too, and what it
    /// does: Enter, Space, Backspace or Delete on it removes it too. In a
    /// [`Composer`](crate::Composer), the focus then goes to the previous chip's × (else the
    /// next one's, else the field), so the keyboard keeps its place; elsewhere its owner moves it.
    #[must_use]
    pub fn on_remove(
        mut self,
        label: impl Into<SharedString>,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.remove = Some((label.into(), Rc::new(handler)));
        self
    }

    /// Shows its tooltip (its name whole, while it is cut) as the pointer on its name does: for a
    /// story.
    #[must_use]
    #[cfg(feature = "stories")]
    pub(crate) fn show_tip(mut self, show: bool) -> Self {
        self.show_tip = show;
        self
    }

    /// What follows its name, muted, brackets included ("(stack of 11)"), as an
    /// [`ItemChip`](crate::ItemChip) says it: in its accessible name too, and kept whole, the name
    /// giving way.
    #[must_use]
    pub fn words(mut self, words: impl Into<SharedString>) -> Self {
        self.words = Some(words.into());
        self
    }

    /// Its mark: a [`SourceMark`](crate::SourceMark), an [`ItemIcon`](crate::ItemIcon).
    #[must_use]
    pub fn leading(mut self, element: impl IntoElement) -> Self {
        self.leading = Some(element.into_any_element());
        self
    }
}

impl RenderOnce for ContextChip {
    fn render(mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let style = std::mem::take(&mut self.style);

        let theme = cx.theme();
        let (background, border, muted) = (theme.background, theme.border, theme.muted_foreground);
        let id = self.id.clone();
        let name: SharedString = match &self.words {
            Some(words) => format!("{} {words}", self.label).into(),
            None => self.label.clone(),
        };
        // The keys are on it while its × has the focus from the keyboard: it shows its tooltip,
        // and its Escape hides it. The chip itself takes no focus, so a click on it leaves the
        // focus where it is.
        let remove_focus = match self.remove_focus.take() {
            Some(focus) => focus,
            None => window
                .use_keyed_state((id.clone(), "remove-focus"), cx, |_, cx| cx.focus_handle())
                .read(cx)
                .clone(),
        };
        let keyboard = remove_focus.is_focused(window) && window.last_input_was_keyboard();
        let escape = window
            .use_keyed_state((id.clone(), "escape"), cx, |_, _| Escape::default())
            .read(cx)
            .clone();
        escape.frame();
        let drawn = window
            .use_keyed_state((id.clone(), "drawn"), cx, |_, _| Drawn::default())
            .read(cx)
            .clone();
        // Its label cut in its middle past its room, so a reference keeps its owner and number;
        // whole in its tooltip and its name.
        let label = |label_id: ElementId| {
            Label::new(self.label.clone())
                .id(label_id)
                .typography(Typography::Sm)
                .whitespace_nowrap()
        };
        let whole = {
            let natural = label((id.clone(), "natural").into());
            natural_width(
                &id,
                "label",
                &self.label,
                move |_, _| natural.into_any_element(),
                window,
                cx,
            )
        };
        let text = div()
            .id((id.clone(), "text"))
            .flex()
            .min_w_0()
            .child(super::reference::cut_reference(label((id.clone(), "label").into())));
        let text = Tip::new(
            ElementId::Name(format!("{id}-label").into()),
            name.clone(),
            escape.clone(),
        )
        .when_narrower_than(whole)
        .keyboard(keyboard || self.show_tip)
        .over(drawn.clone())
        .wrap(text, window, cx);
        let keys = escape;
        (div()
            .id(self.id.clone())
            .test_support()
            .role(Role::Label)
            .aria_label(name)
            .on_key_down(move |event, window, cx| keys.on_key(event, window, cx))
            .relative()
            .max_w_full()
            .min_w_0()
            .flex()
            .items_center()
            .gap(Space::Xs)
            .px(Space::Sm)
            .h(ControlSize::Sm.height())
            .rounded(Radius::Md.get(cx))
            .bg(background)
            .border_1()
            .border_color(border)
            .child(
                canvas(move |bounds, _, _| drawn.set(Some(bounds)), |_, (), _, _| {})
                    .absolute()
                    .inset_0(),
            )
            .children(self.leading.map(|leading| div().flex_shrink_0().child(leading)))
            .child(text)
            .children(self.words.map(|words| {
                Label::secondary(words)
                    .id((id.clone(), "words"))
                    .typography(Typography::Sm)
                    .whitespace_nowrap()
                    .flex_shrink_0()
            }))
            .when(self.remove.is_some(), |chip| chip.pr(Space::Xs))
            .children(self.remove.map(|(label, handler)| {
                // The × a line of the chip's text tall, in its quiet colour.
                div()
                    .flex_shrink_0()
                    .typography(Typography::Sm)
                    .text_color(muted)
                    .child(ChipRemove::new((self.id, "remove"), label, handler).track_focus(&remove_focus))
            })))
        .refine_style(&style)
    }
}

impl Styled for ContextChip {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl std::fmt::Debug for ContextChip {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ContextChip")
            .field("id", &self.id)
            .field("label", &self.label)
            .finish_non_exhaustive()
    }
}
