//! A stack of changes, each made on the one before: how far it is as a bar, its changes in the
//! order they are merged, and, over one of them, a strip that goes to the others. Every word comes
//! from the caller; no forge is named here.

use std::rc::Rc;

use gargouille_model::{ItemKey, ItemState, ItemType, StackedChange, StackedChecks};
use gpui_kit::component::{ActiveTheme as _, StyledExt as _};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, ElementId, FocusHandle, Hsla, Pixels, Role, SharedString, StyleRefinement, TestSupportExt as _,
    Window, canvas, div,
};

use super::linked::{Title, title_row};
use super::{CheckState, ChecksStatus, ItemIcon, ItemMark, segments};
use crate::keyboard;
use crate::overlays::{Drawn, larger_side};
use crate::tokens::{
    ActiveDensity as _, ControlSize, Radius, Row, ScrollbarWidth, Space, Tone, Typography, TypographyExt as _, Width,
};
use crate::{Button, ButtonVariant, IconName, Item, ItemGroup, ItemSize, Label, Popover, PopoverDismiss, Spinner};

/// The most changes a [`StackBar`] draws one segment each: past it, in the margin of a page, the
/// gaps between them would take as much room as they do.
const SEGMENTS: usize = 60;

/// The most rows a [`StackStrip`]'s dropdown shows at once, the window allowing: past it, they
/// scroll.
const ROWS: u16 = 14;

type OpenHandler = Rc<dyn Fn(&ItemKey, &mut Window, &mut App)>;
type GoHandler = Rc<dyn Fn(&StackTarget, &mut Window, &mut App)>;

/// Where a change of a stack stands: one segment of a [`StackBar`], the end of its row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StackedStatus {
    /// Merged, whatever its checks said.
    Merged,
    /// Its checks all passed.
    Passed,
    /// One of its checks at least failed.
    Failed,
    /// Its checks still run.
    Running,
    /// Nothing to say: no checks, or it was closed.
    None,
}

impl From<&StackedChange> for StackedStatus {
    fn from(change: &StackedChange) -> Self {
        match (change.state, change.checks) {
            (ItemState::Merged, _) => Self::Merged,
            (ItemState::Closed, _) | (_, None) => Self::None,
            (_, Some(StackedChecks::Passed)) => Self::Passed,
            (_, Some(StackedChecks::Failed)) => Self::Failed,
            (_, Some(StackedChecks::Running)) => Self::Running,
        }
    }
}

impl StackedStatus {
    /// The state of its checks, where its row shows one.
    fn checks(self) -> Option<CheckState> {
        match self {
            Self::Passed => Some(CheckState::Success),
            Self::Failed => Some(CheckState::Failure),
            Self::Running => Some(CheckState::Pending),
            Self::Merged | Self::None => None,
        }
    }

    fn color(self, cx: &App) -> Hsla {
        let theme = cx.theme();
        match self {
            Self::Merged => Tone::Done.color(cx),
            Self::Passed => theme.success,
            Self::Failed => theme.danger,
            Self::Running => theme.primary,
            Self::None => segments::rest(cx),
        }
    }
}

/// How far a stack is: where each of its changes stands, and that in words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackedProgress {
    /// What the bar says, every state in it counted, as its colours tell nothing to who can't see
    /// them: "4 of 11 merged, 5 passing, 1 failing, 1 running".
    pub label: SharedString,
    /// Where its changes stand, in the order they are merged.
    pub changes: Vec<StackedStatus>,
}

/// How far a stack of changes is, as a bar with one segment a change, in the order they are
/// merged. As wide as its place. Many changes' segments join where they say the same.
#[derive(Debug, IntoElement)]
pub struct StackBar {
    style: StyleRefinement,
    id: ElementId,
    progress: StackedProgress,
}

impl StackBar {
    /// The bar of `progress`.
    pub fn new(id: impl Into<ElementId>, progress: StackedProgress) -> Self {
        Self {
            style: StyleRefinement::default(),
            id: id.into(),
            progress,
        }
    }
}

impl RenderOnce for StackBar {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let StackedProgress { label, changes } = self.progress;
        let merged = changes
            .iter()
            .filter(|status| **status == StackedStatus::Merged)
            .count();
        let colors: Vec<_> = changes.iter().map(|status| status.color(cx)).collect();
        segments::bar(self.id, label, merged, &colors, SEGMENTS, cx).refine_style(&self.style)
    }
}

impl Styled for StackBar {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

/// One change of a stack, as its row shows it in a [`StackBody`] and in a [`StackStrip`]'s
/// dropdown.
#[derive(Debug, Clone)]
pub struct StackEntry {
    /// The change: what a choice of its row gives.
    pub key: ItemKey,
    /// Its mark.
    pub mark: ItemMark,
    /// Its reference, short, the stack saying the rest: "#1067".
    pub reference: SharedString,
    /// Its title.
    pub title: SharedString,
    /// Where it stands.
    pub status: StackedStatus,
    /// Its state and its checks' in words, as its colours and icons say them: "Merged", "Open,
    /// checks failing".
    pub status_label: SharedString,
}

impl StackEntry {
    /// Its row in the list `list`, at `place` from 1: the place, its mark on `backdrop`, its
    /// reference and its title, cut at its end, whole in a tooltip while it is; its checks.
    fn row(&self, list: &ElementId, place: usize, selected: bool, backdrop: Option<Hsla>, cx: &App) -> Item {
        let id = ElementId::from((list.clone(), SharedString::from(self.key.to_string())));
        let backdrop = if selected {
            Some(cx.theme().list_active)
        } else {
            backdrop
        };
        let mark = match backdrop {
            Some(backdrop) => self.mark.clone().on(backdrop),
            None => self.mark.clone(),
        };
        let title = Title::Known(self.title.clone());
        let line = title_row(&id, &self.reference, None, &title, true);
        // The same line, not cut and under another id: what its tooltip measures it against.
        let natural = {
            let (id, reference) = (ElementId::from((id.clone(), "natural")), self.reference.clone());
            move |_: &mut Window, _: &mut App| title_row(&id, &reference, None, &title, false).into_any_element()
        };
        let checks = self
            .status
            .checks()
            .map(|state| ChecksStatus::new((id.clone(), "checks"), state, self.status_label.clone()));
        let row = Item::new(id.clone())
            .size(ItemSize::Xs)
            .row(Row::OneLine)
            .label(format!(
                "{place}, {}, {}, {}",
                self.reference, self.status_label, self.title
            ))
            .media(
                div()
                    .flex()
                    .items_center()
                    .gap(Space::Sm)
                    .child(
                        // The places end on one line, up to two digits.
                        div().min_w(Space::Lg).flex().justify_end().child(
                            Label::secondary(place.to_string())
                                .id((id, "place"))
                                .typography(Typography::Xs),
                        ),
                    )
                    .child(mark),
            )
            .title_element(line)
            .title_tip(format!("{}, {}", self.reference, self.title), natural, false)
            .selected(selected)
            .link(true);
        match checks {
            Some(checks) => row.value_element(checks),
            None => row,
        }
    }
}

/// What a stack holds, under its head: where it stands in a line, its [`StackBar`], then its
/// changes in the order they are merged, numbered from 1.
///
/// The changes are one tab stop: Up, Down, Home and End move among them, Enter or Space opens the
/// one the keys are on, as a click does.
#[derive(IntoElement)]
pub struct StackBody {
    style: StyleRefinement,
    id: ElementId,
    label: SharedString,
    progress: SharedString,
    entries: Rc<[StackEntry]>,
    detail: Option<SharedString>,
    focus: Option<FocusHandle>,
    on_open: Option<OpenHandler>,
}

impl StackBody {
    /// The changes `entries` of a stack, in the order they are merged; `label` names their list
    /// ("Pull requests of the stack"), `progress` says how far they are, for the bar
    /// ([`StackedProgress::label`]).
    pub fn new(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        progress: impl Into<SharedString>,
        entries: impl Into<Rc<[StackEntry]>>,
    ) -> Self {
        Self {
            style: StyleRefinement::default(),
            id: id.into(),
            label: label.into(),
            progress: progress.into(),
            entries: entries.into(),
            detail: None,
            focus: None,
            on_open: None,
        }
    }

    /// A line over the bar: "into main · 4 merged · 1 failing".
    #[must_use]
    pub fn detail(mut self, detail: impl Into<SharedString>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    /// Takes the keys of its list through `focus`, a tab stop its owner keeps, to move the focus
    /// to it: when the user comes back from one of its changes.
    #[must_use]
    pub fn track_focus(mut self, focus: &FocusHandle) -> Self {
        self.focus = Some(focus.clone());
        self
    }

    /// What choosing a change does, given its key.
    #[must_use]
    pub fn on_open(mut self, handler: impl Fn(&ItemKey, &mut Window, &mut App) + 'static) -> Self {
        self.on_open = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for StackBody {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let id = self.id;
        let progress = StackedProgress {
            label: self.progress,
            changes: self.entries.iter().map(|entry| entry.status).collect(),
        };
        let rows = ElementId::from((id.clone(), "changes"));
        let mut list = ItemGroup::new(rows.clone(), self.label.clone());
        if let Some(focus) = &self.focus {
            list = list.focus(focus);
        }
        for (at, entry) in self.entries.iter().enumerate() {
            let mut row = entry.row(&rows, at + 1, false, None, cx);
            if let Some(handler) = self.on_open.clone() {
                let key = entry.key.clone();
                row = row.on_click(move |_, window, cx| handler(&key, window, cx));
            }
            list = list.item(row);
        }
        div()
            .id(id.clone())
            .test_support()
            .role(Role::Group)
            .aria_label(self.label)
            .flex()
            .flex_col()
            .gap(Space::Md)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(Space::Sm)
                    .children(self.detail.map(|detail| {
                        Label::secondary(detail)
                            .id((id.clone(), "detail"))
                            .typography(Typography::Sm)
                    }))
                    .child(StackBar::new((id, "progress"), progress)),
            )
            .child(list)
            .refine_style(&self.style)
    }
}

impl Styled for StackBody {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl std::fmt::Debug for StackBody {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StackBody")
            .field("id", &self.id)
            .field("entries", &self.entries.len())
            .finish_non_exhaustive()
    }
}

/// Where a [`StackStrip`] goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StackTarget {
    /// The stack itself: its [`StackBody`].
    Whole,
    /// One of its changes.
    Change(ItemKey),
}

/// The words of a [`StackStrip`], translated by its owner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackStripLabels {
    /// Which change this is, of how many: "10 of 11".
    pub place: SharedString,
    /// What the dropdown lists, and names the strip: "Pull requests of the stack".
    pub list: SharedString,
    /// The dropdown's first row, the stack itself: "Whole stack".
    pub whole: SharedString,
    /// How far the stack is, at the end of that row: "4 of 11 merged".
    pub whole_detail: SharedString,
    /// The button to the change merged before this one: "Previous pull request of the stack".
    pub previous: SharedString,
    /// The button to the change merged after this one: "Next pull request of the stack".
    pub next: SharedString,
    /// In the dropdown while the changes are not known yet: "Loading the stack…".
    pub loading: SharedString,
}

/// Over a change of a stack: which one it is, in a button opening the list of them all, and a
/// button to the one before and the one after, disabled at the ends.
///
/// The dropdown holds the stack itself, then the rows of a [`StackBody`], this change's selected
/// and in view, the keys on it: Up, Down, Home and End move, Enter or Space goes there, Escape
/// closes it. Closed, the focus is back on its button; a choice then tells its owner, who moves
/// the focus if what it shows next has no strip (the whole stack).
///
/// Until the changes are known, their place alone is: the dropdown says they load, and the
/// previous and next buttons wait.
#[derive(IntoElement)]
pub struct StackStrip {
    style: StyleRefinement,
    id: ElementId,
    position: usize,
    entries: Rc<[StackEntry]>,
    state: ItemState,
    labels: StackStripLabels,
    default_open: bool,
    focus: Option<FocusHandle>,
    on_go: Option<GoHandler>,
}

impl StackStrip {
    /// The strip over the change at `position`, from 1, of a stack in `state` holding `entries`,
    /// in the order they are merged (none: not known yet).
    pub fn new(
        id: impl Into<ElementId>,
        position: usize,
        state: ItemState,
        entries: impl Into<Rc<[StackEntry]>>,
        labels: StackStripLabels,
    ) -> Self {
        Self {
            style: StyleRefinement::default(),
            id: id.into(),
            position,
            entries: entries.into(),
            state,
            labels,
            default_open: false,
            focus: None,
            on_go: None,
        }
    }

    /// Its dropdown open when first drawn.
    #[must_use]
    pub fn default_open(mut self, open: bool) -> Self {
        self.default_open = open;
        self
    }

    /// Takes the focus of its dropdown's button through `focus`, a tab stop its owner keeps, to
    /// move the focus to it: when a change is chosen in the [`StackBody`] it takes the place of.
    #[must_use]
    pub fn track_focus(mut self, focus: &FocusHandle) -> Self {
        self.focus = Some(focus.clone());
        self
    }

    /// What a choice in the dropdown, or the previous or next button, does.
    #[must_use]
    pub fn on_go(mut self, handler: impl Fn(&StackTarget, &mut Window, &mut App) + 'static) -> Self {
        self.on_go = Some(Rc::new(handler));
        self
    }

    /// The button to the change `to` (from 1), if the stack has one there; disabled otherwise.
    /// `place` is the dropdown's button: the focus goes there when this one is about to be
    /// disabled under it, at an end.
    fn step(
        &self,
        (part, icon, label): (&'static str, IconName, &SharedString),
        to: Option<usize>,
        place: &FocusHandle,
        window: &mut Window,
        cx: &mut App,
    ) -> Button {
        let id = ElementId::from((self.id.clone(), part));
        let own = keyboard::tab_stop(&id, window, cx).0;
        let button = Button::icon(id, icon, label.clone())
            .variant(ButtonVariant::Ghost)
            .size(ControlSize::Sm)
            .track_focus(&own);
        let target = to.and_then(|to| Some((to, self.entries.get(to.checked_sub(1)?)?)));
        let Some((to, entry)) = target else {
            return button.disabled(true);
        };
        let last = to == 1 || to == self.entries.len();
        let (target, place, on_go) = (
            StackTarget::Change(entry.key.clone()),
            place.clone(),
            self.on_go.clone(),
        );
        button.on_click(move |_, window, cx| {
            if last && own.is_focused(window) {
                window.focus(&place, cx);
            }
            if let Some(on_go) = &on_go {
                on_go(&target, window, cx);
            }
        })
    }
}

/// What a [`StackStrip`]'s dropdown draws from.
struct Dropdown {
    id: ElementId,
    position: usize,
    entries: Rc<[StackEntry]>,
    state: ItemState,
    labels: StackStripLabels,
    on_go: Option<GoHandler>,
    /// The focus of the strip's button, and of the list.
    button: FocusHandle,
    list: FocusHandle,
    /// Where the strip was drawn last.
    strip: Drawn,
}

impl Dropdown {
    /// What choosing `target` does: close the dropdown, the focus back on its button, then go.
    fn go(&self, target: StackTarget, dismiss: &PopoverDismiss) -> impl Fn(&mut Window, &mut App) + 'static {
        let (dismiss, button, on_go) = (dismiss.clone(), self.button.clone(), self.on_go.clone());
        move |window, cx| {
            dismiss.dismiss(window, cx);
            // Opened by a click, its button may never have had the focus.
            window.focus(&button, cx);
            if let Some(on_go) = &on_go {
                on_go(&target, window, cx);
            }
        }
    }

    /// The width and the most height of its list: as wide as the strip it hangs from, but no
    /// narrower than a side panel; as tall as its rows, within the room the window has.
    fn size(&self, window: &Window, cx: &App) -> (Pixels, Pixels) {
        let rem = window.rem_size();
        let padding = Space::Md.rems().to_pixels(rem) * 2.;
        let strip = self.strip.get();
        let inset = Space::Xxs.rems().to_pixels(rem) * 2.;
        let width = strip.map_or_else(
            || Width::Margin.rems().to_pixels(rem),
            |strip| (strip.size.width - inset).max(Width::Side.rems().to_pixels(rem)),
        );
        let rows = cx.density().rows_height(Row::OneLine, ROWS).to_pixels(rem);
        let room = (larger_side(strip, window) - padding).max(Pixels::ZERO);
        (width - padding, rows.min(room))
    }

    fn draw(&self, dismiss: &PopoverDismiss, window: &mut Window, cx: &mut App) -> AnyElement {
        let (width, height) = self.size(window, cx);
        // Another list once the changes are known: it opens on the current one, the keys and the
        // scroll with it, as if they had been known from the start. The focus is the strip's.
        let part = if self.entries.is_empty() { "loading" } else { "changes" };
        let rows = ElementId::from((self.id.clone(), part));
        let whole = self.go(StackTarget::Whole, dismiss);
        let mut list = ItemGroup::new(rows.clone(), self.labels.list.clone())
            .focus(&self.list)
            .scrolls(height)
            .item(
                Item::new((rows.clone(), "whole"))
                    .size(ItemSize::Xs)
                    .row(Row::OneLine)
                    .label(format!("{}, {}", self.labels.whole, self.labels.whole_detail))
                    .media(ItemIcon::new(ItemType::Stack, self.state))
                    .title(self.labels.whole.clone())
                    .value_element(
                        Label::secondary(self.labels.whole_detail.clone())
                            .id((rows.clone(), "whole-detail"))
                            .typography(Typography::Xs)
                            .truncate(),
                    )
                    .link(true)
                    .pr(ScrollbarWidth::Reach.rems())
                    .on_click(move |_, window, cx| whole(window, cx)),
            )
            .separator();
        let popover = cx.theme().popover;
        for (at, entry) in self.entries.iter().enumerate() {
            let go = self.go(StackTarget::Change(entry.key.clone()), dismiss);
            list = list.item(
                entry
                    .row(&rows, at + 1, at + 1 == self.position, Some(popover), cx)
                    // A long stack's scrollbar covers nothing of its rows.
                    .pr(ScrollbarWidth::Reach.rems())
                    .on_click(move |_, window, cx| go(window, cx)),
            );
        }
        if self.entries.is_empty() {
            let loading = self.labels.loading.clone();
            list = list.item(
                Item::new((rows.clone(), "loading"))
                    .size(ItemSize::Xs)
                    .row(Row::OneLine)
                    .media(Spinner::new((rows, "spinner"), loading.clone()).size(ControlSize::Sm))
                    .title(loading),
            );
        }
        div().w(width).child(list).into_any_element()
    }
}

impl RenderOnce for StackStrip {
    fn render(mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let id = self.id.clone();
        let place_id = ElementId::from((id.clone(), "place"));
        let button = self
            .focus
            .take()
            .unwrap_or_else(|| keyboard::tab_stop(&place_id, window, cx).0);
        let list = keyboard::tab_stop(&(id.clone(), "changes").into(), window, cx).0;
        let drawn = window
            .use_keyed_state((id.clone(), "drawn"), cx, |_, _| Drawn::default())
            .read(cx)
            .clone();
        let known = !self.entries.is_empty();
        let previous = self.step(
            ("previous", IconName::ChevronLeft, &self.labels.previous),
            known.then(|| self.position.saturating_sub(1)),
            &button,
            window,
            cx,
        );
        let next = self.step(
            ("next", IconName::ChevronRight, &self.labels.next),
            known.then_some(self.position + 1),
            &button,
            window,
            cx,
        );
        let trigger = Button::new(place_id, self.labels.place.clone())
            .leading_icon(IconName::Layers)
            .variant(ButtonVariant::Ghost)
            .size(ControlSize::Sm)
            .accessible_name(format!("{}: {}", self.labels.list, self.labels.place))
            .track_focus(&button);
        let name = self.labels.list.clone();
        let dropdown = Dropdown {
            id: id.clone(),
            position: self.position,
            entries: self.entries,
            state: self.state,
            labels: self.labels,
            on_go: self.on_go,
            button,
            list: list.clone(),
            strip: drawn.clone(),
        };
        let popover = Popover::dismissable((id.clone(), "dropdown"), trigger, move |dismiss, window, cx| {
            dropdown.draw(dismiss, window, cx)
        })
        .caret()
        .label(name.clone())
        .keep_focus(&list)
        .default_open(self.default_open);
        div()
            .id(id)
            .test_support()
            .role(Role::Group)
            .aria_label(name)
            .relative()
            .w_full()
            .min_w_0()
            .flex()
            .items_center()
            .gap(Space::Xxs)
            .p(Space::Xxs)
            .rounded(Radius::Md.get(cx))
            .bg(cx.theme().muted)
            .child(
                canvas(move |bounds, _, _| drawn.set(Some(bounds)), |_, (), _, _| {})
                    .absolute()
                    .inset_0(),
            )
            .child(popover)
            .child(div().flex_1())
            .child(previous)
            .child(next)
            .refine_style(&self.style)
    }
}

impl Styled for StackStrip {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl std::fmt::Debug for StackStrip {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StackStrip")
            .field("id", &self.id)
            .field("position", &self.position)
            .field("entries", &self.entries.len())
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_merged_or_closed_says_so_whatever_its_checks() {
        let status = |state, checks| {
            StackedStatus::from(&StackedChange {
                key: ItemKey::change("k", "h", "a/b", 1),
                title: String::new(),
                state,
                checks,
            })
        };
        let failed = Some(StackedChecks::Failed);
        assert_eq!(status(ItemState::Merged, failed), StackedStatus::Merged);
        assert_eq!(status(ItemState::Closed, failed), StackedStatus::None);
        assert_eq!(status(ItemState::Open, failed), StackedStatus::Failed);
        assert_eq!(
            status(ItemState::Draft, Some(StackedChecks::Running)),
            StackedStatus::Running
        );
        assert_eq!(
            status(ItemState::Open, Some(StackedChecks::Passed)),
            StackedStatus::Passed
        );
        assert_eq!(status(ItemState::Open, None), StackedStatus::None);
    }
}
