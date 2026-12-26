//! A stack of changes: its row, its body, the strip over one of its changes, its chip.

#![expect(
    clippy::disallowed_methods,
    reason = "a story's canvas is a fixed size, not part of the interface"
)]

use gargouille_model::{ItemKey, ItemState, ItemType};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Window, div, rems, size};

use super::Story;
use crate::live::ItemSnapshot;
use crate::tokens::{ControlSize, Space, Width};
use crate::{
    Button, ButtonVariant, CheckState, ChecksStatus, ContextChip, IconName, ItemCard, ItemChip, ItemHeader, ItemIcon,
    ItemMark, LinkedItem, LinkedItems, StackBar, StackBody, StackEntry, StackStrip, StackStripLabels, StackedProgress,
    StackedStatus, samples,
};

pub(super) fn stories() -> Vec<Story> {
    let story = |component, name, width: f32, height: f32, render| Story {
        component,
        name,
        size: size(rems(width), rems(height)),
        render,
    };
    vec![
        story("ItemIcon", "stack-marks", 14., 3., stack_marks),
        story("LinkedItems", "stack-linked", 29.7, 11., stack_linked),
        story("StackBar", "stack-bars", 29.7, 7., stack_bars),
        story("StackBody", "stack-body", 29.7, 32., stack_body),
        story("StackBody", "stack-body-narrow", 18., 16., stack_body_narrow),
        story("StackBody", "stack-body-one", 29.7, 6., stack_body_one),
        story("StackStrip", "stack-strips", 29.7, 13., stack_strips),
        story("StackStrip", "stack-strip-open", 32., 34., stack_strip_open),
        story("StackStrip", "stack-strip-long", 32., 32., stack_strip_long),
        story("StackStrip", "stack-strip-narrow", 26., 17., stack_strip_narrow),
        story("StackStrip", "stack-strip-loading", 32., 12., stack_strip_loading),
        story("ItemChip", "stack-chips", 36., 7.5, stack_chips),
        story("ItemChip", "stack-chip-card", 36., 14., stack_chip_card),
        story("ItemCard", "stack-card", 28., 8., stack_card),
    ]
}

/// The pull requests of a stack, in the order they are merged, with where they stand.
const CHANGES: [(u64, &str, StackedStatus); 11] = [
    (
        1057,
        "chore(xtask): the app's modules import only from those below",
        StackedStatus::Merged,
    ),
    (
        1058,
        "refactor: the helpers pages lend each other are parts",
        StackedStatus::Merged,
    ),
    (
        1059,
        "refactor: the inbox's groups and moving through them",
        StackedStatus::Merged,
    ),
    (
        1060,
        "refactor: an item's menu asks which connection it is of",
        StackedStatus::Merged,
    ),
    (
        1061,
        "refactor(settings): the settings know no page of the app",
        StackedStatus::Passed,
    ),
    (
        1062,
        "refactor: what runs with no window has a module",
        StackedStatus::Passed,
    ),
    (1063, "fix: typo", StackedStatus::None),
    (
        1064,
        "refactor(sessions): starting a session is a page",
        StackedStatus::Passed,
    ),
    (
        1066,
        "refactor(settings): the agents are a store of their own",
        StackedStatus::Passed,
    ),
    (
        1067,
        "refactor(settings): the agents' two pages are views of their own",
        StackedStatus::Failed,
    ),
    (
        1072,
        "refactor(app): the pages import nothing of the shell",
        StackedStatus::Running,
    ),
];

const BAR: &str = "4 of 11 merged, 4 passing, 1 without checks, 1 failing, 1 running";
const DETAIL: &str = "into main · 4 merged · 1 failing · 1 running";
const LIST: &str = "Pull requests of the stack";

fn entry(number: u64, title: &'static str, status: StackedStatus) -> StackEntry {
    let (state, label) = match status {
        StackedStatus::Merged => (ItemState::Merged, "Merged"),
        StackedStatus::Passed => (ItemState::Open, "Open, checks passed"),
        StackedStatus::Failed => (ItemState::Open, "Open, checks failing"),
        StackedStatus::Running => (ItemState::Open, "Open, checks running"),
        StackedStatus::None => (ItemState::Draft, "Draft"),
    };
    StackEntry {
        key: ItemKey::change("github", "github.com", "acme/widget", number),
        mark: ItemMark::new(ItemType::PullRequest, state, samples::GITHUB),
        reference: format!("#{number}").into(),
        title: title.into(),
        status,
        status_label: label.into(),
    }
}

fn entries() -> Vec<StackEntry> {
    CHANGES
        .map(|(number, title, status)| entry(number, title, status))
        .into()
}

/// A stack of 40: the first 12 merged, one failing.
fn many() -> Vec<StackEntry> {
    (1..=40)
        .map(|place| {
            let status = match place {
                1..=12 => StackedStatus::Merged,
                31 => StackedStatus::Failed,
                38.. => StackedStatus::Running,
                _ => StackedStatus::Passed,
            };
            entry(
                2000 + place,
                "refactor: one more step of the same long work, small enough to read",
                status,
            )
        })
        .collect()
}

fn labels(position: usize, count: usize, merged: usize) -> StackStripLabels {
    StackStripLabels {
        place: format!("{position} of {count}").into(),
        list: LIST.into(),
        whole: "Whole stack".into(),
        whole_detail: format!("{merged} of {count} merged").into(),
        previous: "Previous pull request of the stack".into(),
        next: "Next pull request of the stack".into(),
        loading: "Loading the stack…".into(),
    }
}

fn mark(state: ItemState) -> ItemMark {
    ItemMark::new(ItemType::Stack, state, samples::GITHUB)
}

/// `snapshot`, a sample stack's, with what a stack says of itself.
pub(super) fn told(snapshot: ItemSnapshot) -> ItemSnapshot {
    let (words, detail, label, changes) = if snapshot.state == ItemState::Merged {
        (
            "(stack of 3)",
            "into main",
            "3 of 3 merged",
            vec![StackedStatus::Merged; 3],
        )
    } else {
        (
            "(stack of 11)",
            DETAIL,
            BAR,
            CHANGES.map(|(_, _, status)| status).into(),
        )
    };
    ItemSnapshot {
        words: Some(words.into()),
        detail: Some(detail.into()),
        progress: Some(StackedProgress {
            label: label.into(),
            changes,
        }),
        ..snapshot
    }
}

fn stack_marks(_: &mut Window, _: &mut App) -> AnyElement {
    let states = [ItemState::Open, ItemState::Merged, ItemState::Closed];
    div()
        .flex()
        .gap(Space::Lg)
        .children(states.map(|state| ItemIcon::new(ItemType::Stack, state)))
        .children(states.map(mark))
        .into_any_element()
}

/// A stack among the linked items, chosen, and one offered.
fn stack_linked(_: &mut Window, cx: &mut App) -> AnyElement {
    let selected = gpui_kit::component::ActiveTheme::theme(cx).list_active;
    LinkedItems::new("stack-linked", "Linked")
        .item(
            LinkedItem::new(
                "linked-epic",
                ItemMark::new(ItemType::Issue, ItemState::Open, samples::GITHUB),
                "widget#1047",
                "[Epic] Code structure",
            )
            .on_click(|_, _, _| {}),
        )
        .item(
            LinkedItem::new(
                "linked-stack",
                mark(ItemState::Open).on(selected),
                "widget#1065",
                "Stack · 4 of 11 merged",
            )
            .at_rest(ChecksStatus::new(
                "linked-stack-checks",
                CheckState::Failure,
                "A pull request's checks fail",
            ))
            .hover_action(
                Button::icon(
                    "linked-stack-browse",
                    IconName::ExternalLink,
                    "Open widget#1065 in the browser",
                )
                .variant(ButtonVariant::Ghost)
                .size(ControlSize::Sm),
            )
            .selected(true)
            .on_click(|_, _, _| {}),
        )
        .suggested(
            "Worked on",
            [LinkedItem::new(
                "offered-stack",
                mark(ItemState::Open),
                "widget#1080",
                "Stack of 5 pull requests",
            )
            .suggestion("Link widget#1080", |_, _, _| {}, "Dismiss widget#1080", |_, _, _| {})],
        )
        .into_any_element()
}

/// The bar of a stack of 11, of one, of 40 (a segment each) and of 80 (joined).
fn stack_bars(_: &mut Window, _: &mut App) -> AnyElement {
    let bar = |id: &'static str, label: &'static str, changes: Vec<StackedStatus>| {
        StackBar::new(
            id,
            StackedProgress {
                label: label.into(),
                changes,
            },
        )
    };
    let long = |merged: usize, passed: usize| {
        let mut changes = vec![StackedStatus::Merged; merged];
        changes.extend(vec![StackedStatus::Passed; passed]);
        changes.push(StackedStatus::Failed);
        changes
    };
    div()
        .flex()
        .flex_col()
        .gap(Space::Lg)
        .child(bar("bar-11", BAR, CHANGES.map(|(_, _, status)| status).into()))
        .child(bar("bar-1", "0 of 1 merged, 1 passing", vec![StackedStatus::Passed]))
        .child(bar("bar-40", "12 of 40 merged, 27 passing, 1 failing", long(12, 27)))
        .child(bar("bar-80", "50 of 80 merged, 29 passing, 1 failing", long(50, 29)))
        .into_any_element()
}

/// A stack's body under its head, as in a page's margin.
fn stack_body(_: &mut Window, _: &mut App) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(Space::Sm)
        .child(ItemHeader::new(
            "stack-head",
            mark(ItemState::Open).label("stack-head-state", "Open stack"),
            "acme/widget#1065",
            "Stack of 11 pull requests",
        ))
        .child(
            StackBody::new("stack", LIST, BAR, entries())
                .detail(DETAIL)
                .on_open(|_, _, _| {}),
        )
        .into_any_element()
}

/// In a narrow panel: the titles give way, not the checks.
fn stack_body_narrow(_: &mut Window, _: &mut App) -> AnyElement {
    let some: Vec<_> = entries().split_off(6);
    StackBody::new("stack-narrow", LIST, "2 of 5 passing", some)
        .detail("into a-branch-with-quite-a-long-name · 1 failing · 1 running")
        .on_open(|_, _, _| {})
        .into_any_element()
}

fn stack_body_one(_: &mut Window, _: &mut App) -> AnyElement {
    let one: Vec<_> = entries().into_iter().skip(4).take(1).collect();
    StackBody::new("stack-one", LIST, "0 of 1 merged, 1 passing", one)
        .detail("into main")
        .on_open(|_, _, _| {})
        .into_any_element()
}

/// The strip over the first change, one in the middle, the last, and the only one.
fn stack_strips(_: &mut Window, _: &mut App) -> AnyElement {
    let strip = |id: &'static str, position| {
        StackStrip::new(id, position, ItemState::Open, entries(), labels(position, 11, 4)).on_go(|_, _, _| {})
    };
    let one: Vec<_> = entries().into_iter().take(1).collect();
    div()
        .flex()
        .flex_col()
        .gap(Space::Lg)
        .child(strip("strip-first", 1))
        .child(strip("strip-middle", 5))
        .child(strip("strip-last", 11))
        .child(StackStrip::new("strip-one", 1, ItemState::Merged, one, labels(1, 1, 1)).on_go(|_, _, _| {}))
        .into_any_element()
}

fn open_strip(width: Width, strip: StackStrip) -> AnyElement {
    div()
        .w(width)
        .child(strip.default_open(true).on_go(|_, _, _| {}))
        .into_any_element()
}

fn stack_strip_open(_: &mut Window, _: &mut App) -> AnyElement {
    let strip = StackStrip::new("strip", 10, ItemState::Open, entries(), labels(10, 11, 4));
    open_strip(Width::Margin, strip)
}

/// A stack of 40: its rows scroll, the current one in view.
fn stack_strip_long(_: &mut Window, _: &mut App) -> AnyElement {
    let strip = StackStrip::new("strip", 31, ItemState::Open, many(), labels(31, 40, 12));
    open_strip(Width::Margin, strip)
}

/// In a narrow panel, the dropdown stays as wide as a side panel.
fn stack_strip_narrow(_: &mut Window, _: &mut App) -> AnyElement {
    let some: Vec<_> = entries().split_off(7);
    let strip = StackStrip::new("strip", 3, ItemState::Open, some, labels(3, 4, 0));
    open_strip(Width::Sidebar, strip)
}

fn stack_strip_loading(_: &mut Window, _: &mut App) -> AnyElement {
    let strip = StackStrip::new("strip", 10, ItemState::Open, Vec::new(), labels(10, 11, 4));
    open_strip(Width::Margin, strip)
}

/// A stack named in a text, open and merged; attached to a message.
fn stack_chips(_: &mut Window, cx: &mut App) -> AnyElement {
    super::live::install(cx);
    let chip = |reference: &'static str| {
        div()
            .flex()
            .child(ItemChip::new(reference, super::live::key(reference), reference))
    };
    div()
        .flex()
        .flex_col()
        .gap(Space::Sm)
        .child(chip("acme/widget#1065"))
        .child(chip("acme/widget#1031"))
        .child(
            div().flex().child(
                ContextChip::new("stack-context", "widget#1065")
                    .words("(stack of 11)")
                    .leading(mark(ItemState::Open))
                    .on_remove("Leave out widget#1065", |_, _, _| {}),
            ),
        )
        .into_any_element()
}

/// The pointer rests on the chip ([`pointer`](super::pointer)): its card.
fn stack_chip_card(_: &mut Window, cx: &mut App) -> AnyElement {
    super::live::install(cx);
    div()
        .flex()
        .child(ItemChip::new(
            "stack-card",
            super::live::key("acme/widget#1065"),
            "acme/widget#1065",
        ))
        .into_any_element()
}

fn stack_card(_: &mut Window, cx: &mut App) -> AnyElement {
    super::live::install(cx);
    let item = crate::live::snapshot(&super::live::key("acme/widget#1065"), cx).expect("a sample item");
    div()
        .w(Width::HoverCard)
        .child(ItemCard::new("card", item))
        .into_any_element()
}
