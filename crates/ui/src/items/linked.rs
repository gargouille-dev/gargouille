use gargouille_model::{ItemState, ItemType};
use gpui_kit::StyleRefinement;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Icon;
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, ClickEvent, Div, ElementId, FontWeight, Hsla, Rems, SharedString, Window, div};

use gargouille_model::SourceIdentity;

use super::ItemIcon;
use crate::assets::source_mark;
use crate::overlays::MenuBuilder;
use crate::theme::ActiveSurfaces as _;
use crate::theme::source_color;
use crate::tokens::{ControlSize, Row};
use crate::tokens::{Radius, Space, Typography, TypographyExt as _};
use crate::{Button, ButtonVariant, Item, ItemSize, Label, Menu, Spinner};
use gpui_kit::assets::IconName;

/// What an item is and where it comes from at once: its icon, with its source's mark at the
/// corner, or beside it ([`ItemMark::beside`]). On tabs, linked items, chips.
#[derive(Debug, Clone, IntoElement)]
pub struct ItemMark {
    item_type: ItemType,
    state: ItemState,
    source: SourceIdentity,
    beside: bool,
    backdrop: Option<Hsla>,
    label: Option<(ElementId, SharedString)>,
}

impl ItemMark {
    /// The mark of an item of `item_type` in `state`, from `source`.
    #[must_use]
    pub fn new(item_type: ItemType, state: ItemState, source: SourceIdentity) -> Self {
        Self {
            item_type,
            state,
            source,
            beside: false,
            backdrop: None,
            label: None,
        }
    }

    /// Names it `label`, its kind and state ("Open pull request"), with the element id `id`: an
    /// image of that name, the name in a tooltip on hover. Where nothing beside it says the
    /// state (an item's head), its colour and its name do. Without one it is decoration.
    #[must_use]
    pub fn label(mut self, id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        self.label = Some((id.into(), label.into()));
        self
    }

    /// Its name ([`ItemMark::label`]), if it has one: what a head that leaves it out says instead.
    pub(crate) fn name(&self) -> Option<&SharedString> {
        self.label.as_ref().map(|(_, label)| label)
    }

    /// The colour of what it sits on when not the island (a row selected): the disc under its
    /// source's mark takes it, so that it does not show as a blot over the icon.
    #[must_use]
    pub fn on(mut self, backdrop: impl Into<Hsla>) -> Self {
        self.backdrop = Some(backdrop.into());
        self
    }

    /// Its source's mark after its icon rather than over its corner: where a row is too short to
    /// hold the mark over the icon's corner without hiding it (a suggestion).
    #[must_use]
    pub fn beside(mut self) -> Self {
        self.beside = true;
        self
    }
}

impl RenderOnce for ItemMark {
    fn render(mut self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        match self.label.take() {
            Some((id, label)) => super::icon::named(id, label, self.drawn(cx)),
            None => self.drawn(cx),
        }
    }
}

impl ItemMark {
    /// Its icon and its source's mark.
    fn drawn(self, cx: &App) -> AnyElement {
        let surfaces = cx.surfaces();
        let color = source_color(&self.source, cx);
        let mark = Icon::new(super::source::Mark(source_mark(&self.source)))
            .size(Space::Sm)
            .text_color(color);
        if self.beside {
            return div()
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap(Space::Xxs)
                .child(ItemIcon::new(self.item_type, self.state))
                .child(mark)
                .into_any_element();
        }
        div()
            .relative()
            .flex_shrink_0()
            .size(Space::Lg)
            // Room for the mark, which sits over the corner.
            .mr(Space::Xxs)
            .flex()
            .items_center()
            .justify_center()
            .child(ItemIcon::new(self.item_type, self.state))
            // The mark sits on a disc of the island's colour, so it stays readable over the icon.
            .child(
                div()
                    .absolute()
                    .bottom(Space::Xs.negative())
                    .right(Space::Xs.negative())
                    .size(Space::Md)
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(Radius::Full.get(cx))
                    .bg(self.backdrop.unwrap_or(surfaces.island))
                    .child(mark),
            )
            .into_any_element()
    }
}

/// An item linked to the one on screen: a fix, a backport, the ticket it closes. On one line:
/// its mark, its reference, how it relates, its title; at its end, what to know about it now
/// (its checks, the agent's state). An [`Item`] of size [`ItemSize::Xs`], a link: in an
/// [`ItemGroup`](crate::ItemGroup), linked items are one tab stop, the arrows moving among them.
/// Always the density's [`Row::OneLine`] high, whatever it holds.
#[derive(IntoElement)]
pub struct LinkedItem {
    style: StyleRefinement,
    id: ElementId,
    mark: ItemMark,
    reference: SharedString,
    title: Title,
    relation: Option<SharedString>,
    actions: Vec<AnyElement>,
    hover_actions: Vec<crate::HoverAction>,
    at_rest: Option<AnyElement>,
    selected: bool,
    show_tip: bool,
    on_click: Option<ClickHandler>,
    menu: Option<MenuBuilder>,
}

type ClickHandler = std::rc::Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// What a [`LinkedItem`] shows after its reference.
#[derive(Debug, Clone)]
pub(super) enum Title {
    /// Its title.
    Known(SharedString),
    /// Nothing: only the key is known.
    None,
    /// Still loading: a spinner and its words.
    Loading(SharedString),
    /// Why there is none ("Not found, or no access"), muted.
    Missing(SharedString),
}

impl LinkedItem {
    /// The item `reference` ("acme/widget#42"), titled `title`.
    pub fn new(
        id: impl Into<ElementId>,
        mark: ItemMark,
        reference: impl Into<SharedString>,
        title: impl Into<SharedString>,
    ) -> Self {
        Self {
            style: StyleRefinement::default(),
            id: id.into(),
            mark,
            reference: reference.into(),
            title: Title::Known(title.into()),
            relation: None,
            actions: Vec::new(),
            hover_actions: Vec::new(),
            at_rest: None,
            selected: false,
            show_tip: false,
            on_click: None,
            menu: None,
        }
    }

    /// The item `reference`, whose title is not known: a link whose item was never read. Only its
    /// reference shows; say why with [`LinkedItem::loading`] or [`LinkedItem::missing`].
    pub fn untitled(id: impl Into<ElementId>, mark: ItemMark, reference: impl Into<SharedString>) -> Self {
        let mut item = Self::new(id, mark, reference, "");
        item.title = Title::None;
        item
    }

    /// Its title is being read: a spinner and `label` ("Loading…") where it goes.
    #[must_use]
    pub fn loading(mut self, label: impl Into<SharedString>) -> Self {
        self.title = Title::Loading(label.into());
        self
    }

    /// It has no title to show, and `reason` ("Not found, or no access") says why, in its place.
    #[must_use]
    pub fn missing(mut self, reason: impl Into<SharedString>) -> Self {
        self.title = Title::Missing(reason.into());
        self
    }

    /// What clicking it does: open the item, show it in the panel.
    #[must_use]
    pub fn on_click(mut self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(std::rc::Rc::new(handler));
        self
    }

    /// How it relates ("fixes", "backport of"), translated.
    #[must_use]
    pub fn relation(mut self, relation: impl Into<SharedString>) -> Self {
        self.relation = Some(relation.into());
        self
    }

    /// Something at its end: its checks' state, the agent's; repeat for several.
    #[must_use]
    pub fn action(mut self, action: impl IntoElement) -> Self {
        self.actions.push(action.into_any_element());
        self
    }

    /// A button (or a button's menu) like [`LinkedItem::action`], but shown only while the row
    /// is hovered, has the focus or the keys of its list, or its menu is open ("Open in the
    /// browser", ⋯); its place is kept, so nothing moves. Tab reaches it from the row the
    /// keyboard is on, and Enter or Space on it don't open the row. Repeat for several.
    #[must_use]
    pub fn hover_action(mut self, action: impl Into<crate::HoverAction>) -> Self {
        self.hover_actions.push(action.into());
        self
    }

    /// What to know about it now, at its very end (its checks' state): its
    /// [`hover_action`](Self::hover_action)s take its place while they show. Without one, it stays.
    #[must_use]
    pub fn at_rest(mut self, element: impl IntoElement) -> Self {
        self.at_rest = Some(element.into_any_element());
        self
    }

    /// Shows its tooltip (what it says whole, while it is cut) as the keyboard on it does: for
    /// a story.
    #[must_use]
    #[cfg(feature = "stories")]
    pub(crate) fn show_tip(mut self, show: bool) -> Self {
        self.show_tip = show;
        self
    }

    /// Whether it is the one shown beside or under the list.
    #[must_use]
    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    /// Makes it a suggestion: an item found (by the agent, in a session) and not linked yet, with
    /// a button that links it and one that dismisses it at its end. `link` and `dismiss` name
    /// them ("Link acme/widget#42"); they are icons, the names their tooltips. Its buttons take
    /// Enter and Space as theirs: the row does not open.
    #[must_use]
    pub fn suggestion(
        self,
        link: impl Into<SharedString>,
        on_link: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
        dismiss: impl Into<SharedString>,
        on_dismiss: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        let id = self.id.clone();
        self.action(
            Button::icon((id.clone(), "link"), IconName::Link, link)
                .variant(ButtonVariant::Ghost)
                .size(ControlSize::Sm)
                .on_click(on_link),
        )
        .action(
            Button::icon((id, "dismiss"), IconName::Close, dismiss)
                .variant(ButtonVariant::Ghost)
                .size(ControlSize::Sm)
                .on_click(on_dismiss),
        )
    }

    /// The menu of a right click: the item's, the same everywhere.
    #[must_use]
    pub fn context_menu(mut self, menu: impl Fn(&mut Window, &mut App) -> Menu + 'static) -> Self {
        self.menu = Some(std::rc::Rc::new(menu));
        self
    }
}

impl From<LinkedItem> for Item {
    fn from(mut linked: LinkedItem) -> Self {
        let style = std::mem::take(&mut linked.style);
        let id = linked.id.clone();
        let said = match &linked.title {
            Title::Known(text) | Title::Loading(text) | Title::Missing(text) => {
                (!text.is_empty()).then(|| text.clone())
            }
            Title::None => None,
        };
        let name: SharedString = [Some(linked.reference.clone()), linked.relation.clone(), said.clone()]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(", ")
            .into();
        let title = title_row(&id, &linked.reference, linked.relation.as_ref(), &linked.title, true);
        // The same row, not cut and under another id: what its tooltip measures it against.
        let natural = {
            let (id, reference, relation, said) = (
                ElementId::from((id.clone(), "natural")),
                linked.reference.clone(),
                linked.relation.clone(),
                linked.title.clone(),
            );
            move |_: &mut Window, _: &mut App| {
                title_row(&id, &reference, relation.as_ref(), &said, false).into_any_element()
            }
        };
        let mut item = Item::new(id)
            .size(ItemSize::Xs)
            .row(Row::OneLine)
            .label(name.clone())
            .media(linked.mark)
            .title_element(title)
            // A long reference is cut, the title first gone: what the row says whole in its
            // tooltip, on hover and while the keyboard is on it.
            .title_tip(name.clone(), natural, linked.show_tip)
            .selected(linked.selected)
            .link(true);
        for action in linked.actions {
            item = item.action(action);
        }
        if let Some(rest) = linked.at_rest {
            // As wide as the buttons taking its place: one control each, and the gaps between.
            let buttons = linked.hover_actions.iter().fold(None, |width: Option<Rems>, _| {
                let button = ControlSize::Sm.height();
                Some(width.map_or(button, |width| width + Space::Xs.rems() + button))
            });
            item = item.at_rest(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .when_some(buttons, Styled::min_w)
                    .child(rest),
            );
        }
        for action in linked.hover_actions {
            item = item.hover_action(action);
        }
        if let Some(handler) = linked.on_click {
            item = item.on_click(move |event, window, cx| handler(event, window, cx));
        }
        if let Some(menu) = linked.menu {
            item = item.context_menu(move |window, cx| menu(window, cx));
        }
        *item.style() = style;
        item
    }
}

/// The title row of the linked item `id`: its reference, relation and title. `cut`, as it is
/// drawn: the reference cut in its middle and the title at its end when the row is too narrow;
/// not cut, on one line at its natural width, as its tooltip measures it.
pub(super) fn title_row(
    id: &ElementId,
    reference: &SharedString,
    relation: Option<&SharedString>,
    title: &Title,
    cut: bool,
) -> Div {
    let fit = |label: Label| {
        if cut {
            label.flex_1().min_w_0().truncate()
        } else {
            label.whitespace_nowrap()
        }
    };
    let title_part = match title {
        Title::Known(title) => Some(fit(Label::secondary(title.clone()).id((id.clone(), "title"))).into_any_element()),
        Title::None => None,
        // Said in words beside a spinner: a blank bar read as an empty card.
        Title::Loading(label) => Some(
            div()
                .when(cut, |part| part.flex_1().min_w_0())
                .flex()
                .items_center()
                .gap(Space::Xs)
                .child(
                    div()
                        .flex_shrink_0()
                        .child(Spinner::new((id.clone(), "spinner"), label.clone()).size(ControlSize::Sm)),
                )
                .child(fit(Label::secondary(label.clone()).id((id.clone(), "title"))))
                .into_any_element(),
        ),
        Title::Missing(reason) => Some(
            fit(Label::secondary(reason.clone()).id((id.clone(), "title")))
                .italic()
                .into_any_element(),
        ),
    };
    let reference = Label::new(reference.clone())
        .id((id.clone(), "reference"))
        .typography(Typography::Sm)
        .font_weight(FontWeight::MEDIUM);
    div()
        .when(cut, |row| row.flex_1().min_w_0())
        .flex()
        .items_center()
        .gap(Space::Sm)
        .child(if cut {
            super::reference::cut_reference(reference)
        } else {
            reference.whitespace_nowrap()
        })
        .children(relation.map(|relation| {
            Label::secondary(relation.clone())
                .id((id.clone(), "relation"))
                .flex_shrink_0()
        }))
        .children(title_part)
}

impl RenderOnce for LinkedItem {
    fn render(mut self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        // Selected, its mark sits on the selection's colour.
        if self.selected {
            self.mark = self.mark.on(cx.theme().list_active);
        }
        Item::from(self)
    }
}

impl Styled for LinkedItem {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl std::fmt::Debug for LinkedItem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LinkedItem")
            .field("id", &self.id)
            .field("reference", &self.reference)
            .finish_non_exhaustive()
    }
}
