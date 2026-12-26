//! A session's sub-agents and how far each one is: a list of rows, each with its plan as a bar.

use std::rc::Rc;

use gargouille_model::agent::{PlanEntry, PlanStatus};
use gpui_kit::component::{ActiveTheme as _, Icon, StyledExt as _};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, ClickEvent, Div, ElementId, FontWeight, Pixels, Rems, Role, SharedString, StyleRefinement, Window, div,
};

use crate::display::CutText;
use crate::measure::natural_width;
use crate::tokens::{ActiveDensity as _, ControlSize, Row, Space, Typography};
use crate::{
    Button, ButtonVariant, Collapsible, HoverCard, IconName, Item, ItemGroup, ItemSize, Label, LineStatus, Plan,
};

use super::work_card::{ToggleHandler, bar_width, card, text_column};

type Handler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;
/// The words of a count: "+2 more".
type CountLabel = Rc<dyn Fn(usize) -> SharedString>;

/// The most steps drawn one piece each: past it, at [`Width::PlanBar`](crate::tokens::Width::PlanBar), the gaps between the
/// pieces would take as much room as the pieces.
const PIECES: usize = 24;

/// How far a plan is, as a bar with one piece a step: done, in progress, to do, in the plan's
/// order. A long plan's pieces join where they say the same, each as wide as its steps' share.
/// As wide as its place.
///
/// [`Plan`] says the steps themselves; [`Progress`](crate::Progress) is for what is
/// not made of steps.
#[derive(Debug, IntoElement)]
pub struct PlanBar {
    style: StyleRefinement,
    id: ElementId,
    label: SharedString,
    steps: Vec<PlanStatus>,
}

impl PlanBar {
    /// The bar of `steps`; `label` says how far it is, in words ("2 of 3 todos done").
    pub fn new(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        steps: impl IntoIterator<Item = PlanStatus>,
    ) -> Self {
        Self {
            style: StyleRefinement::default(),
            id: id.into(),
            label: label.into(),
            steps: steps.into_iter().collect(),
        }
    }
}

/// How many of `steps` are done.
fn done(steps: impl IntoIterator<Item = PlanStatus>) -> usize {
    steps.into_iter().filter(|step| *step == PlanStatus::Completed).count()
}

impl RenderOnce for PlanBar {
    fn render(mut self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let style = std::mem::take(&mut self.style);
        let theme = cx.theme();
        let (success, primary, rest) = (theme.success, theme.primary, super::segments::rest(cx));
        let colors: Vec<_> = self
            .steps
            .iter()
            .map(|status| match status {
                PlanStatus::Completed => success,
                PlanStatus::InProgress => primary,
                PlanStatus::Pending => rest,
            })
            .collect();
        let done = done(self.steps.iter().copied());
        super::segments::bar(self.id, self.label, done, &colors, PIECES, cx).refine_style(&style)
    }
}

impl Styled for PlanBar {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

/// One sub-agent of a session: where it stands, its title, what it is on now, and its plan as a
/// [`PlanBar`] with how many steps are done ("2/3"). Without a plan, neither bar nor count. A row
/// of a [`SubagentList`].
pub struct SubagentRow {
    id: ElementId,
    title: SharedString,
    status: LineStatus,
    status_label: SharedString,
    activity: Option<SharedString>,
    plan: Option<(SharedString, Vec<PlanEntry>)>,
    cancel: Option<(SharedString, Handler)>,
    open: Option<Handler>,
}

impl FluentBuilder for SubagentRow {}

impl SubagentRow {
    /// The sub-agent `title`, in `status`, `status_label` in words ("Running").
    pub fn new(
        id: impl Into<ElementId>,
        title: impl Into<SharedString>,
        status: LineStatus,
        status_label: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            status,
            status_label: status_label.into(),
            activity: None,
            plan: None,
            cancel: None,
            open: None,
        }
    }

    /// What it is on, under its title: its todo in progress, what it does now, why it failed.
    /// Without one, its status in words.
    #[must_use]
    pub fn activity(mut self, activity: impl Into<SharedString>) -> Self {
        self.activity = Some(activity.into());
        self
    }

    /// Its plan, `label` saying how far it is ("Update the ACP fixtures: 2 of 3 todos done"). Its
    /// steps show whole in a [`HoverCard`] over the bar, for the pointer resting there or the keys
    /// on the row. A plan of no steps is none.
    #[must_use]
    pub fn plan(mut self, label: impl Into<SharedString>, steps: &[PlanEntry]) -> Self {
        self.plan = (!steps.is_empty()).then(|| (label.into(), steps.to_vec()));
        self
    }

    /// A button that cancels it, named `label` ("Cancel Update the ACP fixtures"), its tooltip
    /// too: given only while it may be cancelled. Quiet until the row is hovered or the keyboard
    /// is on it, as every row's actions.
    #[must_use]
    pub fn on_cancel(
        mut self,
        label: impl Into<SharedString>,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.cancel = Some((label.into(), Rc::new(handler)));
        self
    }

    /// What a click on the row does: opening its session.
    #[must_use]
    pub fn on_click(mut self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.open = Some(Rc::new(handler));
        self
    }

    /// How many of its steps are done: "2/3".
    fn count(&self) -> Option<SharedString> {
        self.plan
            .as_ref()
            .map(|(_, steps)| format!("{}/{}", done(steps.iter().map(|step| step.status)), steps.len()).into())
    }

    /// The row, its bar `bar_width` wide, the place of its count `count_width` wide whether it has one or not, so that the
    /// bars of a list line up; its cancel button takes that place.
    fn into_item(self, (bar_width, count_width): (Rems, Pixels), window: &mut Window, cx: &mut App) -> Item {
        let id = self.id.clone();
        let count = self.count();
        let success = cx.theme().success;
        let mark = match self.status {
            // It waits for the user, not for its turn: a pause would say nothing is asked of them.
            LineStatus::Paused => Icon::new(IconName::TriangleAlert)
                .text_color(cx.theme().warning)
                .into_any_element(),
            status => status.mark((id.clone(), "status"), self.title.clone(), success, cx),
        };
        // One slot whatever the mark, a spinner or an icon, so the titles line up.
        let mark = div().w(Space::Lg).flex().justify_center().child(mark);
        let name = format!("{}, {}", self.title, self.status_label);
        let title_text = self.title.clone();
        let title = Label::new(self.title.clone())
            .id((id.clone(), "title"))
            .font_weight(FontWeight::MEDIUM)
            .truncate();
        let natural = {
            let (title, id) = (self.title.clone(), id.clone());
            move |_: &mut Window, _: &mut App| {
                Label::new(title.clone())
                    .id((id.clone(), "title-natural"))
                    .font_weight(FontWeight::MEDIUM)
                    .whitespace_nowrap()
                    .into_any_element()
            }
        };
        let activity = self.activity.unwrap_or(self.status_label);
        let activity = CutText::new((id.clone(), "activity"), activity.clone()).label(
            move |id| Label::secondary(activity.clone()).id(id).whitespace_nowrap(),
            window,
            cx,
        );
        let mut item = Item::new(id.clone())
            .size(ItemSize::Xs)
            // As high as every list's rows of two lines, in the user's density.
            .h(cx.density().row_height(Row::TwoLines))
            .label(name)
            .media(mark)
            .title_element(title)
            .px(Space::Sm)
            .title_tip(title_text.clone(), natural, false)
            .description_element(activity);
        item = item.at_rest(count_slot(count, (id.clone(), "count").into(), count_width));
        if let Some((label, steps)) = self.plan {
            let (id, title) = (id.clone(), title_text);
            item = item.value_with(move |keyboard, escape| {
                plan_value(&id, title, label, steps, bar_width)
                    .keyboard(keyboard, escape)
                    // The bar shrinks with the row.
                    .min_w_0()
                    .into_any_element()
            });
        }
        let clickable = self.open.is_some();
        if let Some(open) = self.open {
            item = item.on_click(move |event, window, cx| open(event, window, cx));
        }
        match self.cancel {
            Some((label, cancel)) => {
                let button = Button::icon((id, "cancel"), IconName::Square, label)
                    .variant(ButtonVariant::Ghost)
                    .size(ControlSize::Sm)
                    .on_click(move |event, window, cx| cancel(event, window, cx));
                // The keys are never on a row nothing opens: its button then stays in sight, a
                // tab stop of its own.
                if clickable {
                    item.hover_action(button)
                } else {
                    item.action(button)
                }
            }
            None => item,
        }
    }
}

/// The most lines of a plan its card shows at once; a longer one scrolls there, from the step it
/// is on.
const CARD_LINES: u16 = 16;

/// The bar of the row `id`'s plan, named `label`; over it, the plan's `steps` under the
/// sub-agent's `title`.
fn plan_value(
    id: &ElementId,
    title: SharedString,
    label: SharedString,
    steps: Vec<PlanEntry>,
    width: Rems,
) -> HoverCard {
    let bar = PlanBar::new((id.clone(), "plan"), label, steps.iter().map(|step| step.status));
    // As high as a small control: a bar alone is too thin to rest the pointer on.
    let trigger = div()
        .h(ControlSize::Sm.height())
        .flex()
        .items_center()
        .child(bar.w(width));
    let card = id.clone();
    HoverCard::new((id.clone(), "plan-hover"), trigger, move |_, _| {
        // The card is its frame.
        Plan::new((card.clone(), "plan-steps"), title.clone())
            .entries(&steps)
            .scrolls()
            .border_0()
            .p_0()
            .min_h_0()
            .max_h(Typography::Md.lines(CARD_LINES))
            .into_any_element()
    })
}

/// A count, drawn and measured the same way.
fn count_label(count: SharedString, id: ElementId) -> Label {
    Label::secondary(count).id(id).whitespace_nowrap()
}

/// The place of a count at the end of a row or a header, `width` wide at least.
pub(super) fn count_slot(count: Option<SharedString>, id: ElementId, width: Pixels) -> Div {
    div()
        .flex_shrink_0()
        .min_w(width)
        .flex()
        .justify_end()
        .children(count.map(|count| count_label(count, id)))
}

/// The width of the [`count_slot`]s of the card `id`: its widest of `counts`, and at least a count
/// of two digits a side, so that the bars of the cards above a composer line up too.
pub(super) fn count_width(
    id: &ElementId,
    counts: impl IntoIterator<Item = SharedString>,
    window: &mut Window,
    cx: &mut App,
) -> Pixels {
    std::iter::once(SharedString::from("00/00"))
        .chain(counts)
        .enumerate()
        .map(|(index, count)| {
            let id = ElementId::from((id.clone(), format!("count-{index}")));
            let build = {
                let (id, count) = (id.clone(), count.clone());
                move |_: &mut Window, _: &mut App| count_label(count, (id, "natural").into()).into_any_element()
            };
            natural_width(&id, "count-width", &count, build, window, cx)
        })
        .fold(Pixels::ZERO, Pixels::max)
}

/// The most rows a list shows at once: more scroll, so that it never takes the conversation's room.
const ROWS: u16 = 8;

/// A session's sub-agents, on a card of its own just above its composer: a title, how many run and
/// are done, a [`SubagentRow`] each, so how far each one is reads without opening it. It folds to
/// its title's line, open by default. Past
/// [`max_rows`](Self::max_rows), the rest are behind a "+2 more" button: give first the rows that
/// matter most. Unfolded, past eight rows they scroll.
///
/// Its rows are an [`ItemGroup`]: one tab stop, the arrows move among them, Enter opens the one
/// they are on, Tab then reaches its cancel button.
#[derive(IntoElement)]
pub struct SubagentList {
    style: StyleRefinement,
    id: ElementId,
    title: SharedString,
    summary: Option<SharedString>,
    rows: Vec<SubagentRow>,
    fold: Option<(usize, CountLabel, SharedString)>,
    open: bool,
    on_toggle: Option<ToggleHandler>,
}

impl SubagentList {
    /// The card, titled `title` ("Sub-agents").
    pub fn new(id: impl Into<ElementId>, title: impl Into<SharedString>) -> Self {
        Self {
            style: StyleRefinement::default(),
            id: id.into(),
            title: title.into(),
            summary: None,
            rows: Vec::new(),
            fold: None,
            open: true,
            on_toggle: None,
        }
    }

    /// Whether it is open: with [`on_toggle`](Self::on_toggle), its owner's state; without, how
    /// it starts, then it keeps its own.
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

    /// Where they stand, after the title: "4 running · 1 done".
    #[must_use]
    pub fn summary(mut self, summary: impl Into<SharedString>) -> Self {
        self.summary = Some(summary.into());
        self
    }

    /// Adds a sub-agent; repeat for several.
    #[must_use]
    pub fn row(mut self, row: SubagentRow) -> Self {
        self.rows.push(row);
        self
    }

    /// Shows the first `rows` only, the rest behind a button named by `more`, given how many
    /// ("+2 more"), then folded back by one named `fewer` ("Show fewer").
    #[must_use]
    pub fn max_rows(
        mut self,
        rows: usize,
        more: impl Fn(usize) -> SharedString + 'static,
        fewer: impl Into<SharedString>,
    ) -> Self {
        self.fold = Some((rows, Rc::new(more), fewer.into()));
        self
    }
}

impl RenderOnce for SubagentList {
    fn render(mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let style = std::mem::take(&mut self.style);
        let id = self.id.clone();
        // Over every row, folded away or not, so unfolding moves no bar.
        let counts: Vec<_> = self.rows.iter().filter_map(SubagentRow::count).collect();
        let count_width = count_width(&id, counts, window, cx);
        let (bar_width, measure) = bar_width(&id, window, cx);

        let unfolded = window.use_keyed_state((id.clone(), "unfolded"), cx, |_, _| false);
        let open = *unfolded.read(cx);
        let total = self.rows.len();
        let more = self.fold.filter(|(rows, ..)| *rows < total).map(|(rows, more, fewer)| {
            if !open {
                self.rows.truncate(rows);
            }
            let label = if open { fewer } else { more(total - rows) };
            Button::new((id.clone(), "more"), label)
                .variant(ButtonVariant::Ghost)
                .size(ControlSize::Sm)
                .aria_expanded(open)
                .on_click(move |_, _, cx| {
                    unfolded.update(cx, |open, cx| {
                        *open = !*open;
                        cx.notify();
                    });
                })
        });
        let items: Vec<Item> = self
            .rows
            .into_iter()
            .map(|row| row.into_item((bar_width, count_width), window, cx))
            .collect();

        let rows = div()
            .flex()
            .flex_col()
            .gap(Space::Xs)
            .child(
                ItemGroup::new((id.clone(), "rows"), self.title.clone())
                    .items(items)
                    // Not the gaps between them: the last row in sight is cut, which shows that
                    // they scroll.
                    .scrolls(cx.density().rows_height(Row::TwoLines, ROWS)),
            )
            .children(more.map(|more| text_column().child(more)));
        let strip = Collapsible::new((id, "strip"), self.title.clone())
            .columns()
            .open(self.open)
            .when_some(self.summary, Collapsible::description)
            .content(rows);
        let strip = match self.on_toggle {
            Some(handler) => strip.on_toggle(move |open, window, cx| handler(open, window, cx)),
            None => strip,
        };
        card(self.id, cx)
            .role(Role::Group)
            .aria_label(self.title)
            .child(measure)
            .child(strip)
            .refine_style(&style)
    }
}

impl Styled for SubagentList {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl std::fmt::Debug for SubagentList {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SubagentList")
            .field("id", &self.id)
            .field("rows", &self.rows)
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for SubagentRow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SubagentRow")
            .field("id", &self.id)
            .field("status", &self.status)
            .finish_non_exhaustive()
    }
}
