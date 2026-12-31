use gpui_kit::component::StyledExt as _;
use gpui_kit::prelude::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gpui_kit::{
    AnyElement, App, Bounds, ElementId, Entity, Pixels, Role, SharedString, StyleRefinement, TestSupportExt as _,
    Window, canvas, div,
};

use crate::overlays::MenuBuilder;
use crate::tokens::{ControlSize, Space, Width};
use crate::{
    Button, ButtonVariant, Composer, DropdownMenu, IconName, Label, Menu, Popover, PopoverDismiss, SearchList,
    SearchListEvent, SearchListState,
};

/// Builds the list of a [`SessionSetting`]'s choices, each time it draws.
type SearchBuilder = Rc<dyn Fn(&mut Window, &mut App) -> SearchList>;

/// What a [`SessionSetting`] opens: a menu of its values, or a list of them found by typing.
enum Choices {
    Menu(MenuBuilder),
    Search(Entity<SearchListState>, SearchBuilder),
}

/// One setting of a session not started yet, under its composer: what it sets, its icon, its
/// value, and a menu of the other values ("Worktree", a branch icon, "New worktree"), or a
/// list of them found by typing when there are many (where it runs: the clones). A small
/// ghost button showing the icon and the value, a caret after them; a value longer than
/// [`Width::RowTitle`] is cut in its middle (both ends of `owner/name` stay), whole in its
/// tooltip. To assistive technology it is named by what it sets and its value ("Worktree: New
/// worktree"): the value alone doesn't say what it sets. It doesn't shrink below that cut yet
/// ([#725](https://github.com/gargouille-dev/gargouille/issues/725)): a column narrower than one
/// setting overflows.
///
/// Given to [`ConversationStart::setting`]; the agent is the first one.
#[derive(IntoElement)]
pub struct SessionSetting {
    id: ElementId,
    name: SharedString,
    icon: IconName,
    value: SharedString,
    choices: Option<Choices>,
    disabled: Option<SharedString>,
    default_open: bool,
}

impl SessionSetting {
    /// The setting `name` ("Worktree", translated), drawn as `icon` and its `value`.
    pub fn new(
        id: impl Into<ElementId>,
        name: impl Into<SharedString>,
        icon: IconName,
        value: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            icon,
            value: value.into(),
            choices: None,
            disabled: None,
            default_open: false,
        }
    }

    /// The menu it opens: its values, the current one checked; built each time it opens.
    #[must_use]
    pub fn menu(mut self, menu: impl Fn(&mut Window, &mut App) -> Menu + 'static) -> Self {
        self.choices = Some(Choices::Menu(Rc::new(menu)));
        self
    }

    /// Its values in a list found by typing, in a popover under it, rather than a menu: where a
    /// session runs, among the clones. `list` is the field's; `content` builds the
    /// [`SearchList`] (flat, not hanging) each time it draws, from what its owner found for what
    /// is typed ([`SearchListEvent::Query`]), the current value
    /// [`checked`](crate::SearchListRow::checked).
    ///
    /// Opening it puts the focus in the field, the arrows on the checked value. A choice taken
    /// ([`SearchListEvent::Confirm`], its owner acting on it) or Escape ([`SearchListEvent::Dismiss`],
    /// at once, as every popup) closes it, the focus back on its button; a click outside closes it
    /// too, the focus where the click put it. However it closes, the field is emptied and its
    /// owner told ([`SearchListEvent::Query`] with nothing), so it opens next with every value.
    ///
    /// The owner finds on `Query` (a remote search debounced there) and `content` only reads
    /// what was found: it runs each time the popover draws. The list is kept to the room the
    /// popover has on the side it opens ([`SearchList::within`]), and Escape leaves at once
    /// ([`SearchList::escape_leaves`]); both are set here.
    #[must_use]
    pub fn search(
        mut self,
        list: &Entity<SearchListState>,
        content: impl Fn(&mut Window, &mut App) -> SearchList + 'static,
    ) -> Self {
        self.choices = Some(Choices::Search(list.clone(), Rc::new(content)));
        self
    }

    /// Off for `reason` ("Can't be changed while the session starts"): drawn dimmed, its caret
    /// kept, it opens nothing (a click, Enter, Space); said disabled, its tooltip and description
    /// its whole value, then the reason. It is no tab stop (gpui-kit's disabled button) until
    /// [#723](https://github.com/gargouille-dev/gargouille/issues/723); keep what it waits for in sight
    /// nearby (the composer's status, "Starting the session…").
    #[must_use]
    pub fn disabled(mut self, reason: impl Into<SharedString>) -> Self {
        self.disabled = Some(reason.into());
        self
    }

    /// Opens what it opens when first drawn: for a story.
    #[must_use]
    #[cfg(feature = "stories")]
    pub(crate) fn default_open(mut self) -> Self {
        self.default_open = true;
        self
    }
}

/// Where a [`SessionSetting`]'s button was last drawn, as its popover's room depends on it.
type Placed = Rc<Cell<Option<Bounds<Pixels>>>>;

/// The popover of `id`'s choices found by typing, named `name`, opened by `trigger`: closed by
/// a choice, by Escape or by a click outside. With it, where its button is to be measured.
#[expect(clippy::too_many_arguments, reason = "the setting's parts, read together")]
fn search_popover(
    id: &ElementId,
    name: SharedString,
    trigger: Button,
    list: &Entity<SearchListState>,
    content: SearchBuilder,
    default_open: bool,
    window: &mut Window,
    cx: &mut App,
) -> (Popover, Placed) {
    // Where its button was last drawn: the popover's room is on its larger side.
    let placed = window
        .use_keyed_state((id.clone(), "placed"), cx, |_, _| Placed::default())
        .read(cx)
        .clone();
    let placed_at = placed.clone();
    // What closes the popover while it is open, given by it as it draws its content.
    let open_popover = window
        .use_keyed_state((id.clone(), "open-popover"), cx, |_, _| {
            Rc::new(RefCell::new(None::<PopoverDismiss>))
        })
        .read(cx)
        .clone();
    // Its button's focus, where a choice or Escape brings it back: a click on the button doesn't
    // focus it, so the popover alone would leave the focus nowhere.
    let button = window
        .use_keyed_state((id.clone(), "button"), cx, |_, cx| cx.focus_handle())
        .read(cx)
        .clone();
    let to_close = open_popover.clone();
    let back = button.clone();
    let events = list.clone();
    // Keyed by the list too: a new list under the same id is listened to.
    window.use_keyed_state(
        (id.clone(), format!("closes-{}", list.entity_id())),
        cx,
        move |window, cx| {
            window.subscribe(&events, cx, move |_, event: &SearchListEvent, window, cx| {
                if matches!(event, SearchListEvent::Confirm(_) | SearchListEvent::Dismiss)
                    && let Some(dismiss) = to_close.borrow_mut().take()
                {
                    dismiss.dismiss(window, cx);
                    window.focus(&back, cx);
                }
            })
        },
    );
    let field = list.read(cx).focus_handle(cx);
    let reset = list.clone();
    let popover = Popover::dismissable(
        (id.clone(), "choices"),
        trigger.track_focus(&button),
        move |dismiss, window, cx| {
            *open_popover.borrow_mut() = Some(dismiss.clone());
            let room = room(placed.get(), window);
            div()
                .w(Width::ListPane)
                .child(content(window, cx).escape_leaves().within(room))
                .into_any_element()
        },
    )
    .caret()
    .label(name)
    .keep_focus(&field)
    .default_open(default_open)
    // However it closes, it opens next as it first did: nothing typed, every value.
    .on_open_change(move |open, window, cx| {
        if !open {
            reset.update(cx, |list, cx| list.reset(window, cx));
        }
    });
    (popover, placed_at)
}

/// The room a popover under or over a button at `placed` has, on its larger side, inside it: what
/// the kit's popups leave on that side ([`larger_side`](crate::overlays::larger_side)), less the popover's padding.
fn room(placed: Option<Bounds<Pixels>>, window: &Window) -> Pixels {
    let padding = Space::Md.rems().to_pixels(window.rem_size()) * 2.;
    (crate::overlays::larger_side(placed, window) - padding).max(Pixels::ZERO)
}

impl RenderOnce for SessionSetting {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let off = self.disabled.is_some();
        // Its tooltip is its description too: its whole value (cut in the button), then, while it
        // is off, why.
        let tooltip = match self.disabled {
            Some(reason) => SharedString::from(format!("{}\n{reason}", self.value)),
            None => self.value.clone(),
        };
        let trigger = Button::new(self.id.clone(), self.value.clone())
            .leading_icon(self.icon)
            .variant(ButtonVariant::Ghost)
            .size(ControlSize::Sm)
            .accessible_name(format!("{}: {}", self.name, self.value))
            .tooltip(tooltip)
            .disabled(off)
            .cut_in_middle(Width::RowTitle)
            .min_w_0();
        let name = self.name.clone();
        let mut placed = None;
        // Off, it is its button alone, its caret kept: nothing opens it (a key on it while it was
        // focused as it turned off included), and nothing moves.
        let choices = match self.choices.filter(|_| !off) {
            Some(Choices::Search(list, content)) => {
                let (popover, at) =
                    search_popover(&self.id, name, trigger, &list, content, self.default_open, window, cx);
                placed = Some(at);
                popover.into_any_element()
            }
            Some(Choices::Menu(menu)) => {
                DropdownMenu::new(trigger, move |window, cx| menu(window, cx)).into_any_element()
            }
            None if off => {
                let size = trigger.size_or(ControlSize::Sm);
                trigger.into_kit(size).dropdown_caret(true).into_any_element()
            }
            None => DropdownMenu::new(trigger, |_, _| Menu::new()).into_any_element(),
        };
        // No wider than its row either: in a narrow column it shrinks, its value cut further.
        div()
            .relative()
            .flex()
            .min_w_0()
            .max_w_full()
            .child(choices)
            // Where it is, measured as it is drawn: the room its popover has.
            .children(placed.map(|placed| {
                canvas(move |bounds, _, _| placed.set(Some(bounds)), |_, (), _, _| {})
                    .absolute()
                    .inset_0()
            }))
    }
}

impl std::fmt::Debug for SessionSetting {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionSetting")
            .field("id", &self.id)
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

/// Where a conversation starts, before its first message: the composer in the middle of the
/// reading column (as a new session starts in an IDE's agent), what the agent will read above
/// it (its [`ContextChip`](crate::ContextChip)s, each removable), the session's settings right
/// under it (the agent, where it runs, how), then a few things to ask.
/// The composer is three lines tall, unless given [`Composer::min_lines`](crate::Composer::min_lines).
/// Once a message is sent, the conversation takes its place and the composer moves to its foot.
///
/// To assistive technology it is a group named by `label` ("Start a conversation about
/// acme/infra#57").
#[derive(IntoElement)]
pub struct ConversationStart {
    style: StyleRefinement,
    id: ElementId,
    label: SharedString,
    composer: Composer,
    above: Option<AnyElement>,
    context_label: Option<SharedString>,
    context: Vec<AnyElement>,
    settings_label: Option<SharedString>,
    settings: Vec<AnyElement>,
    suggestions: Vec<AnyElement>,
}

impl ConversationStart {
    /// The start around `composer`; `label` names it.
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>, composer: Composer) -> Self {
        Self {
            style: StyleRefinement::default(),
            id: id.into(),
            label: label.into(),
            composer,
            above: None,
            context_label: None,
            context: Vec::new(),
            settings_label: None,
            settings: Vec::new(),
            suggestions: Vec::new(),
        }
    }

    /// Something above it all, at the composer's width: how the last start ended
    /// ([`StepsCard`](crate::StepsCard)).
    #[must_use]
    pub fn above(mut self, element: impl IntoElement) -> Self {
        self.above = Some(element.into_any_element());
        self
    }

    /// What says the chips are what the agent reads ("Claude reads"), before them.
    #[must_use]
    pub fn context_label(mut self, label: impl Into<SharedString>) -> Self {
        self.context_label = Some(label.into());
        self
    }

    /// Adds what the agent reads: a [`ContextChip`](crate::ContextChip); repeat for several.
    #[must_use]
    pub fn context(mut self, chip: impl IntoElement) -> Self {
        self.context.push(chip.into_any_element());
        self
    }

    /// Names its settings for assistive technology ("Session settings"): the row of
    /// [`ConversationStart::setting`]s is a group of that name.
    #[must_use]
    pub fn settings_label(mut self, label: impl Into<SharedString>) -> Self {
        self.settings_label = Some(label.into());
        self
    }

    /// Adds a setting of the session to be, in a row right under the composer, from its start
    /// edge: the agent first, then where it runs ("Scratch folder"), how ("New worktree"); repeat
    /// for several, in their order. On a start the agent is here, not in the composer's toolbar
    /// (give the composer no [`Composer::agent`](crate::Composer::agent)). Tab reaches them after
    /// the composer, before the suggestions; the row wraps when narrow.
    #[must_use]
    pub fn setting(mut self, setting: SessionSetting) -> Self {
        self.settings.push(setting.into_any_element());
        self
    }

    /// Adds a thing to ask: a ghost [`Button`] that sends it; repeat for several.
    #[must_use]
    pub fn suggestion(mut self, suggestion: impl IntoElement) -> Self {
        self.suggestions.push(suggestion.into_any_element());
        self
    }
}

impl RenderOnce for ConversationStart {
    fn render(mut self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let style = std::mem::take(&mut self.style);
        let id = self.id.clone();
        let context = (!self.context.is_empty()).then(|| {
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(Space::Sm)
                .children(
                    self.context_label
                        .map(|label| Label::secondary(label).id((id.clone(), "context-label"))),
                )
                .children(self.context)
        });
        let settings_label = self.settings_label;
        let settings = (!self.settings.is_empty()).then(|| {
            div()
                .id((id.clone(), "settings"))
                .test_support()
                .when_some(settings_label, |row, label| row.role(Role::Group).aria_label(label))
                .flex()
                .flex_wrap()
                .items_center()
                .gap(Space::Xs)
                .children(self.settings)
        });
        let suggestions =
            (!self.suggestions.is_empty()).then(|| div().flex().flex_wrap().gap(Space::Xs).children(self.suggestions));
        // Centred while there is room; taller than the column (a short window, a long prompt),
        // it scrolls from its top instead of spilling past both edges.
        (div()
            .id(self.id)
            .test_support()
            .role(Role::Group)
            .aria_label(self.label)
            .size_full()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .child(
                div()
                    .my_auto()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(Space::Sm)
                    .children(self.above)
                    .children(context)
                    .child(self.composer.min_lines_or(3))
                    .children(settings)
                    .children(suggestions),
            ))
        .refine_style(&style)
    }
}

impl Styled for ConversationStart {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl std::fmt::Debug for ConversationStart {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConversationStart")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}
