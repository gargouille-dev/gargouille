use std::rc::Rc;

use gpui_kit::component::{ActiveTheme as _, Icon, StyledExt as _};
use gpui_kit::prelude::*;
use gpui_kit::{App, ElementId, Role, SharedString, StyleRefinement, TestSupportExt as _, Window, div};

use crate::display::CutText;
use crate::tokens::{ControlSize, Space, Typography, TypographyExt as _};
use crate::{Button, Collapsible, IconName, Label, LineStatus, Spinner};

use super::work_card::{ToggleHandler, card, line, mark_slot};

/// One step of a [`StepsCard`]: what it does, how it goes, how long it took, why it failed.
#[derive(IntoElement)]
pub struct CardStep {
    id: ElementId,
    text: SharedString,
    status: LineStatus,
    state: SharedString,
    time: Option<SharedString>,
    reason: Option<SharedString>,
}

impl CardStep {
    /// A step saying `text`, in the tense of its `status` ("Clone acme/widget", "Cloning
    /// acme/widget", "Couldn't clone acme/widget"); `state` is its status in a word ("running"),
    /// for assistive technology.
    pub fn new(
        id: impl Into<ElementId>,
        text: impl Into<SharedString>,
        status: LineStatus,
        state: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            text: text.into(),
            status,
            state: state.into(),
            time: None,
            reason: None,
        }
    }

    /// How long it took, or has taken so far: "12s".
    #[must_use]
    pub fn time(mut self, time: impl Into<SharedString>) -> Self {
        self.time = Some(time.into());
        self
    }

    /// Why it failed, or what stopping it left, under it: whole, on as many lines as it needs. A
    /// failed step's is said at once by assistive technology.
    #[must_use]
    pub fn reason(mut self, reason: impl Into<SharedString>) -> Self {
        self.reason = Some(reason.into());
        self
    }
}

impl RenderOnce for CardStep {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (muted, success) = (cx.theme().muted_foreground, cx.theme().success);
        let to_come = self.status == LineStatus::Pending;
        let mark = self
            .status
            .mark((self.id.clone(), "mark"), self.state.clone(), success, cx);
        let said = [Some(&self.text), Some(&self.state), self.time.as_ref()];
        let name = said
            .into_iter()
            .flatten()
            .map(AsRef::as_ref)
            .collect::<Vec<&str>>()
            .join(", ");
        let text = self.text.clone();
        let text = CutText::new((self.id.clone(), "text"), text.clone()).label(
            move |id| {
                Label::new(text.clone())
                    .id(id)
                    .typography(Typography::Sm)
                    .when(to_come, |label| label.text_color(muted))
            },
            window,
            cx,
        );
        let role = if self.status == LineStatus::Failed {
            Role::Alert
        } else {
            Role::Status
        };
        div()
            .id(self.id.clone())
            .test_support()
            .role(Role::ListItem)
            .aria_label(name)
            .flex()
            .flex_col()
            .child(
                line()
                    .min_h(ControlSize::Md.height())
                    .child(mark_slot(mark))
                    .child(div().flex_1().min_w_0().flex().child(text))
                    .children(
                        self.time
                            .map(|time| Label::secondary(time).id((self.id.clone(), "time")).flex_shrink_0()),
                    ),
            )
            .children(self.reason.map(|reason| {
                line().pb(Space::Xs).child(mark_slot(div())).child(
                    div()
                        .id((self.id.clone(), "reason"))
                        .test_support()
                        .role(role)
                        .aria_label(reason.clone())
                        .flex_1()
                        .min_w_0()
                        .child(Label::secondary(reason)),
                )
            }))
    }
}

/// What is done before something can go on, step by step, on a card: every step from the first
/// moment, those to come too, each with its mark and its time; the one that failed says why. Its
/// header says what it is all for, how it stands (a mark, not a colour alone) and how long it
/// took, and holds its action (Stop). Over, its owner folds it to that line
/// ([`open`](Self::open)).
///
/// Not a [`PlanCard`](crate::PlanCard): a plan is an agent's words, on one line until it is
/// unfolded, with a bar of how far it is; its steps have no time and don't fail. Both have the
/// same frame and columns.
///
/// Its header is a disclosure: a tab stop, Enter or Space folds it; its action is a button after
/// it, not in it.
#[derive(IntoElement)]
pub struct StepsCard {
    style: StyleRefinement,
    id: ElementId,
    title: SharedString,
    status: LineStatus,
    time: Option<SharedString>,
    steps: Vec<CardStep>,
    action: Option<Button>,
    open: bool,
    on_toggle: Option<ToggleHandler>,
}

impl StepsCard {
    /// The card titled `title`, which says how it all stands ("Starting the session", "The
    /// session didn't start"), its mark `status`; open.
    pub fn new(id: impl Into<ElementId>, title: impl Into<SharedString>, status: LineStatus) -> Self {
        Self {
            style: StyleRefinement::default(),
            id: id.into(),
            title: title.into(),
            status,
            time: None,
            steps: Vec::new(),
            action: None,
            open: true,
            on_toggle: None,
        }
    }

    /// How long it all took, or has taken so far, after the title: "22s".
    #[must_use]
    pub fn time(mut self, time: impl Into<SharedString>) -> Self {
        self.time = Some(time.into());
        self
    }

    /// Adds a step.
    #[must_use]
    pub fn step(mut self, step: CardStep) -> Self {
        self.steps.push(step);
        self
    }

    /// What can be done with it, at its header's end: a small [`Button`] ("Stop").
    #[must_use]
    pub fn action(mut self, action: Button) -> Self {
        self.action = Some(action);
        self
    }

    /// Whether its steps show: with [`on_toggle`](Self::on_toggle), its owner's state; without,
    /// how it starts, then it keeps its own.
    #[must_use]
    pub fn open(mut self, open: bool) -> Self {
        self.open = open;
        self
    }

    /// What folding or unfolding does, given the new state.
    #[must_use]
    pub fn on_toggle(mut self, handler: impl Fn(&bool, &mut Window, &mut App) + 'static) -> Self {
        self.on_toggle = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for StepsCard {
    fn render(mut self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let style = std::mem::take(&mut self.style);
        let id = self.id.clone();
        let mark = match self.status {
            LineStatus::Running => Spinner::new((id.clone(), "mark"), self.title.clone())
                .size(ControlSize::Sm)
                .into_any_element(),
            LineStatus::Done => Icon::new(IconName::CircleCheck)
                .text_color(cx.theme().success)
                .into_any_element(),
            status => status.mark((id.clone(), "mark"), self.title.clone(), cx.theme().success, cx),
        };
        let strip = Collapsible::new((id.clone(), "strip"), self.title.clone())
            .columns()
            .open(self.open)
            .status(mark)
            .when_some(self.time, Collapsible::description)
            .when_some(self.action, Collapsible::trailing)
            .content(
                div()
                    .id((id, "steps"))
                    .test_support()
                    .role(Role::List)
                    .aria_label(self.title.clone())
                    .flex()
                    .flex_col()
                    .children(self.steps),
            );
        let strip = match self.on_toggle {
            Some(handler) => strip.on_toggle(move |open, window, cx| handler(open, window, cx)),
            None => strip,
        };
        card(self.id, cx)
            .role(Role::Group)
            .aria_label(self.title)
            .child(strip)
            .refine_style(&style)
    }
}

impl Styled for StepsCard {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl std::fmt::Debug for CardStep {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CardStep")
            .field("id", &self.id)
            .field("status", &self.status)
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for StepsCard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StepsCard")
            .field("id", &self.id)
            .field("status", &self.status)
            .field("steps", &self.steps)
            .finish_non_exhaustive()
    }
}
