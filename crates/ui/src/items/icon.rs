use crate::tokens::Tone;
use gargouille_model::{ItemState, ItemType};
use gpui_kit::assets::IconName;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, ElementId, Hsla, Role, SharedString, TestSupportExt as _, Window, div};

use gpui_kit::component::tag::Tag;
use gpui_kit::component::{ColorName, Sizable as _};

/// What an item is, in the colour of its state: the one place an item's kind and state become a
/// picture.
///
/// Given a label (its kind and state, translated), it is an image with that name; without one it
/// is decoration, beside text that says the same.
#[derive(Debug, Clone, IntoElement)]
pub struct ItemIcon {
    item_type: ItemType,
    state: ItemState,
    label: Option<(ElementId, SharedString)>,
}

impl ItemIcon {
    /// The icon of an item of `item_type` in `state`.
    #[must_use]
    pub fn new(item_type: ItemType, state: ItemState) -> Self {
        Self {
            item_type,
            state,
            label: None,
        }
    }

    /// Names it `label` ("Open pull request"), with the element id `id`: an image of that name,
    /// the name in a tooltip on hover.
    #[must_use]
    pub fn label(mut self, id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        self.label = Some((id.into(), label.into()));
        self
    }

    fn name(&self) -> IconName {
        let change = is_change(self.item_type);
        match (change, self.item_type, self.state) {
            (true, _, ItemState::Merged) => IconName::GitMerge,
            (true, _, ItemState::Closed) => IconName::GitPullRequestClosed,
            (true, _, ItemState::Draft) => IconName::GitPullRequestDraft,
            (true, ..) => IconName::GitPullRequest,
            // One picture whatever its state, which its colour says.
            (false, ItemType::Stack, _) => IconName::Layers,
            (false, ItemType::Ticket, ItemState::Done) => IconName::TicketCheck,
            (false, ItemType::Ticket, ItemState::Closed) => IconName::TicketSlash,
            (false, ItemType::Ticket, _) => IconName::Ticket,
            (false, _, ItemState::Closed) => IconName::CircleSlash,
            (false, _, ItemState::Done) => IconName::CircleCheckBig,
            (false, _, ItemState::Unknown) => IconName::CircleQuestionMark,
            (false, ..) => IconName::CircleDot,
        }
    }
}

impl RenderOnce for ItemIcon {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let icon = Icon::new(self.name()).text_color(state_color(self.item_type, self.state, cx));
        match self.label {
            Some((id, label)) => named(id, label, icon),
            None => icon.into_any_element(),
        }
    }
}

/// An item's picture (its [`ItemIcon`], its [`ItemMark`](crate::ItemMark)) named `label`, its
/// kind and state: an image of that name, with the element id `id`, the name in a tooltip on
/// hover. The one place a named item picture is drawn.
pub(crate) fn named(id: ElementId, label: SharedString, picture: impl IntoElement) -> AnyElement {
    let tip = label.clone();
    div()
        .id(id)
        .test_support()
        .role(Role::Image)
        .aria_label(label)
        .flex_shrink_0()
        .flex()
        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
        .child(picture)
        .into_any_element()
}

/// How an item's state reads, as the forges draw it: the one place an item's kind and state
/// become a colour, for its picture and its word alike.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StateLook {
    /// Still open: green.
    Open,
    /// Merged, or closed as done: purple.
    Done,
    /// A change closed unmerged, turned down: red.
    Rejected,
    /// Nothing to act on: a draft, an unknown state, an issue or ticket closed without being
    /// done (not planned, a duplicate). Grey.
    Quiet,
}

/// Whether an item of `item_type` is a change (a pull or merge request): closed, it was turned
/// down, not set aside. Every type is named, so a new one has to choose a side.
fn is_change(item_type: ItemType) -> bool {
    match item_type {
        ItemType::PullRequest | ItemType::MergeRequest => true,
        ItemType::Issue
        | ItemType::Ticket
        | ItemType::Discussion
        | ItemType::Advisory
        | ItemType::Release
        | ItemType::Milestone
        | ItemType::Commit
        | ItemType::Stack => false,
    }
}

fn state_look(item_type: ItemType, state: ItemState) -> StateLook {
    let change = is_change(item_type);
    match state {
        ItemState::Open => StateLook::Open,
        ItemState::Merged | ItemState::Done => StateLook::Done,
        ItemState::Closed if change => StateLook::Rejected,
        ItemState::Closed | ItemState::Draft | ItemState::Unknown => StateLook::Quiet,
    }
}

/// The colour of an item's state, as GitHub and GitLab draw it.
fn state_color(item_type: ItemType, state: ItemState, cx: &App) -> Hsla {
    let theme = cx.theme();
    match state_look(item_type, state) {
        StateLook::Open => theme.success,
        StateLook::Done => Tone::Done.color(cx),
        StateLook::Rejected => theme.danger,
        StateLook::Quiet => theme.muted_foreground,
    }
}

/// An item's state as a word: the one place an item's state becomes a word.
#[derive(Debug, IntoElement)]
pub struct StateTag {
    id: ElementId,
    item_type: ItemType,
    state: ItemState,
    label: SharedString,
}

impl StateTag {
    /// The `state` of an item of `item_type`, saying `label` (its translation). The type
    /// matters: a change closed unmerged is red, an issue closed without being done is grey.
    pub fn new(
        id: impl Into<ElementId>,
        item_type: ItemType,
        state: ItemState,
        label: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            item_type,
            state,
            label: label.into(),
        }
    }
}

impl RenderOnce for StateTag {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        // Outlined, in the colours of the forges: quiet enough to sit on a busy row.
        let tag = match state_look(self.item_type, self.state) {
            StateLook::Open => Tag::success(),
            StateLook::Done => Tag::color(ColorName::Purple),
            StateLook::Rejected => Tag::danger(),
            StateLook::Quiet => Tag::secondary(),
        };
        div()
            .id(self.id.clone())
            .test_support()
            .role(Role::Status)
            .aria_label(self.label.clone())
            .flex()
            .child(tag.outline().small().child(self.label))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHANGES: [ItemType; 2] = [ItemType::PullRequest, ItemType::MergeRequest];
    /// Everything that isn't a change: closed, it was set aside, not turned down.
    const ISSUES: [ItemType; 8] = [
        ItemType::Issue,
        ItemType::Ticket,
        ItemType::Discussion,
        ItemType::Advisory,
        ItemType::Release,
        ItemType::Milestone,
        ItemType::Commit,
        ItemType::Stack,
    ];

    #[test]
    fn a_change_closed_unmerged_is_rejected() {
        for item_type in CHANGES {
            assert_eq!(
                state_look(item_type, ItemState::Closed),
                StateLook::Rejected,
                "{item_type:?}"
            );
        }
    }

    #[test]
    fn an_issue_closed_without_being_done_is_quiet() {
        for item_type in ISSUES {
            assert_eq!(
                state_look(item_type, ItemState::Closed),
                StateLook::Quiet,
                "{item_type:?}"
            );
        }
    }

    #[test]
    fn the_other_states_read_the_same_for_every_type() {
        for item_type in CHANGES.into_iter().chain(ISSUES) {
            assert_eq!(state_look(item_type, ItemState::Open), StateLook::Open);
            assert_eq!(state_look(item_type, ItemState::Merged), StateLook::Done);
            assert_eq!(state_look(item_type, ItemState::Done), StateLook::Done);
            assert_eq!(state_look(item_type, ItemState::Draft), StateLook::Quiet);
            assert_eq!(state_look(item_type, ItemState::Unknown), StateLook::Quiet);
        }
    }

    #[test]
    fn a_stack_is_the_layers_in_every_state() {
        for state in [ItemState::Open, ItemState::Merged, ItemState::Closed] {
            assert_eq!(ItemIcon::new(ItemType::Stack, state).name(), IconName::Layers);
        }
    }

    #[test]
    fn a_ticket_closed_without_being_done_is_slashed_not_checked() {
        assert_eq!(
            ItemIcon::new(ItemType::Ticket, ItemState::Closed).name(),
            IconName::TicketSlash
        );
        assert_eq!(
            ItemIcon::new(ItemType::Ticket, ItemState::Done).name(),
            IconName::TicketCheck
        );
    }
}
