//! Where a conversation starts, before its first message, wherever it is: an item's tab (the item
//! and those it links) or a session started with several items chosen together. One
//! [`ConversationStart`] around the composer, the items the agent will read attached to the
//! composer as [`ContextChip`]s (each with its mark, each removable). The composer folds them
//! past two lines behind a "+N more", so 30 items take no more room than a few; nothing is listed
//! above it.

use std::rc::Rc;

use gargouille_model::ItemKey;
use gargouille_ui::tokens::{Space, Width};
use gargouille_ui::{
    Alert, AlertVariant, ChipFoldLabels, Composer, ComposerStatus, ContextChip, Conversation, ConversationStart,
};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Div, Stateful, div};
use gpui_kit::{App, ClickEvent, ElementId, Role, SharedString, TestSupportExt as _, Window};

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
    let engine = bridge.engine();
    let chips = items.iter().map(|key| {
        let reference = engine.reference(key);
        let chip = ContextChip::new(ElementId::Name(format!("{chips}-{key}").into()), reference.clone());
        let chip = match bridge.live().progress(key) {
            Some(progress) => chip.words(stacks::words(progress)),
            None => chip,
        };
        chip.leading(crate::parts::item::mark_of(bridge, key, cx)).on_remove(
            rust_i18n::t!("start.leave_out", item = reference).into_owned(),
            remove(key.clone()),
        )
    });
    let composer = composer.attachments(fold_labels(), chips);
    ConversationStart::new(id, label, composer)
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

/// What the composer of a session not started yet says of its start: the repository looked for
/// (a first message waiting for it), the one cloned, the session starting, or ready.
/// Each can be stopped from the composer (Stop in Send's place, Escape): it then leaves nothing.
pub(crate) fn start_status(looking_for: Option<&str>, cloning: Option<&str>, starting: bool) -> ComposerStatus {
    let stoppable = |said: String| ComposerStatus::stoppable(said, text("session.draft.stop"));
    match (looking_for, cloning) {
        (_, Some(repository)) => {
            stoppable(rust_i18n::t!("session.draft.cloning", repository = repository).into_owned())
        }
        (Some(repository), None) if starting => {
            stoppable(rust_i18n::t!("session.draft.looking_for", repository = repository).into_owned())
        }
        (_, None) if starting => stoppable(text("session.draft.starting").to_string()),
        _ => ComposerStatus::Ready,
    }
}

/// Why a session did not start, under its start, in the reading column (`id`, its alert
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
