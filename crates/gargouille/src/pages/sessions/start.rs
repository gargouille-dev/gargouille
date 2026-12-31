//! Where a conversation starts, before its first message, wherever it is: an item's tab (the item
//! and those it links) or a session started with several items chosen together. One
//! [`ConversationStart`] around the composer, the items the agent will read attached to the
//! composer as [`ContextChip`]s (each with its mark, each removable). The composer folds them
//! past two lines behind a "+N more", so 30 items take no more room than a few; nothing is listed
//! above it.

use std::rc::Rc;

use gargouille_model::{Container, ItemKey};
use gargouille_ui::tokens::{Space, Width};
use gargouille_ui::{
    Alert, AlertVariant, Author, ChipFoldLabels, Composer, ContextChip, Conversation, ConversationStart, Markdown,
    Message, StepsCard,
};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, ClickEvent, Div, ElementId, Role, ScrollHandle, SharedString, Stateful, TestSupportExt as _,
    Window, div,
};

use crate::state::{Bridge, stacks};
use crate::text;

/// What the agent reads where a conversation starts: `items`, each chip `{chips}-{item}`.
pub(crate) struct Reads<'a> {
    pub(crate) items: &'a [ItemKey],
    pub(crate) chips: &'static str,
}

/// The start `id` around `composer`, named `label`: what the agent reads (`reads`) attached to
/// the composer, each chip removed as `remove` says for its item.
pub(crate) fn conversation_start<R>(
    id: &'static str,
    label: impl Into<SharedString>,
    composer: Composer,
    Reads { items, chips }: Reads<'_>,
    bridge: &Bridge,
    remove: impl Fn(ItemKey) -> R,
    cx: &App,
) -> ConversationStart
where
    R: Fn(&ClickEvent, &mut Window, &mut App) + 'static,
{
    let chips = items.iter().map(|key| {
        let left_out = rust_i18n::t!("start.leave_out", item = bridge.engine().reference(key)).into_owned();
        item_chip(key, chips, bridge, cx).on_remove(left_out, remove(key.clone()))
    });
    let composer = composer.attachments(fold_labels(), chips);
    ConversationStart::new(id, label, composer)
}

/// The chip of item `key`, which the agent reads: its mark, its reference; its id `{chips}-{key}`.
fn item_chip(key: &ItemKey, chips: &str, bridge: &Bridge, cx: &App) -> ContextChip {
    let id = ElementId::Name(format!("{chips}-{key}").into());
    let chip = ContextChip::new(id, bridge.engine().reference(key));
    let chip = match bridge.live().progress(key) {
        Some(progress) => chip.words(stacks::words(progress)),
        None => chip,
    };
    chip.leading(crate::parts::item::mark_of(bridge, key, cx))
}

/// The words of the composer's folded chips.
pub(crate) fn fold_labels() -> ChipFoldLabels {
    ChipFoldLabels {
        more: Rc::new(|hidden| rust_i18n::t!("start.more", count = hidden).into_owned().into()),
        fewer: text("start.fewer"),
    }
}

/// The name of a session's start about `items`, chosen together: about the one item, about how
/// many, or a plain message to the agent once none is left.
pub(crate) fn items_label(bridge: &Bridge, items: &[ItemKey]) -> SharedString {
    match items {
        [] => text("start.composer"),
        [item] => rust_i18n::t!("start.label", item = bridge.engine().reference(item))
            .into_owned()
            .into(),
        _ => rust_i18n::t!("start.label_items", count = items.len())
            .into_owned()
            .into(),
    }
}

/// The column `id` a conversation's `start` fills, scrolled when the window is too short for it:
/// a session's on its start, a draft's, an item's before its conversation. What `leads` it (an
/// item's events and brief: the timeline's first rows) is drawn above, its rows and the start
/// spaced as the conversation's rows are, so the timeline keeps its pitch once the conversation
/// takes the column.
pub(crate) fn start_column(id: &'static str, leads: Vec<AnyElement>, start: ConversationStart) -> Stateful<Div> {
    let lead = (!leads.is_empty()).then(|| {
        div()
            .flex_shrink_0()
            .pt(Conversation::ROW_GAP)
            .flex()
            .flex_col()
            .gap(Conversation::ROW_GAP)
            .children(leads)
    });
    div()
        .id(id)
        .size_full()
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .gap(Conversation::ROW_GAP)
        .children(lead)
        .child(start.h_auto().flex_grow(1.).flex_shrink_0())
}

/// The column `id` of a conversation while its session starts, as a session's own: what `leads` it
/// (an item's events and brief), the user's `message`, the `card` of its steps, the `composer` at
/// its foot; scrolled as `scroll` says.
pub(crate) fn starting_column(
    id: &'static str,
    leads: Vec<AnyElement>,
    message: Option<Message>,
    card: Option<StepsCard>,
    scroll: &ScrollHandle,
    composer: Composer,
) -> Div {
    // Across as a session's conversation and composer are.
    let across = || div().w_full().max_w(Width::Reading).mx_auto().px(Space::Xl);
    div()
        .size_full()
        .flex()
        .flex_col()
        .child(
            div()
                .id(id)
                .test_support()
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(scroll)
                .child(
                    across()
                        .py(Conversation::ROW_GAP)
                        .flex()
                        .flex_col()
                        .gap(Conversation::ROW_GAP)
                        .children(leads)
                        .children(message)
                        .children(card),
                ),
        )
        .child(across().pb(Space::Md).child(composer))
}

/// The user's first message while its session starts, in the chat as it will be once it did: its
/// words (`said`), the `items` its agent reads as chips (`{chips}-{item}`), its bare references read in
/// `home`.
pub(crate) fn first_message(
    said: &SharedString,
    items: &[ItemKey],
    chips: &'static str,
    home: Option<Container>,
    bridge: &Bridge,
    cx: &App,
) -> Message {
    let mut message = Message::new("start-message", Author::You, text("session.you"));
    if !said.trim().is_empty() {
        message = message.body(Markdown::new("start-message-text", said.clone()).when_some(home, Markdown::home));
    }
    if !items.is_empty() {
        let chips = items.iter().map(|key| item_chip(key, chips, bridge, cx));
        message = message.body(div().flex().flex_wrap().gap(Space::Xs).pt(Space::Xs).children(chips));
    }
    message
}

/// Why a session's first message was refused, under its start, in the reading column (`id`, its alert
/// `{id}-alert`): found by its id and named by its words, which the design system's alert is not.
pub(crate) fn start_problem(id: &'static str, problem: SharedString) -> impl IntoElement {
    div()
        .w_full()
        .max_w(Width::Reading)
        .mx_auto()
        .px(Space::Xl)
        .pb(Space::Md)
        .flex_shrink_0()
        .child(
            div()
                .id(id)
                .test_support()
                .role(Role::Alert)
                .aria_label(problem.clone())
                .child(Alert::new(
                    ElementId::Name(format!("{id}-alert").into()),
                    AlertVariant::Destructive,
                    problem,
                )),
        )
}
