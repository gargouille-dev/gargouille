use std::rc::Rc;

use gpui_kit::StyleRefinement;
use gpui_kit::component::{ActiveTheme as _, StyledExt as _, ThemeStyled as _};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, ClickEvent, Div, ElementId, Entity, FocusHandle, FontWeight, Length, Rems, Role, ScrollHandle,
    SharedString, TestSupportExt as _, Window, div,
};

use crate::keyboard;
use crate::measure::natural_width;
use crate::navigation::Part;
use crate::overlays::MenuBuilder;
use crate::overlays::{Drawn, Escape, Tip};
use crate::tokens::{ActiveDensity as _, Radius, Row, Space, Typography, TypographyExt as _};
use crate::{ContextMenu, FoundState, Label, Menu};

type ClickHandler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// How an [`Item`] stands out from what is around it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ItemVariant {
    /// No border, no fill: a row of a list.
    #[default]
    Default,
    /// A border around it: a card among others.
    Outline,
    /// A muted fill: something set apart, quieter than a card.
    Muted,
}

/// How much room an [`Item`] takes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ItemSize {
    /// Room around a title and a description of a few lines.
    #[default]
    Default,
    /// Tighter: a title and a line under it.
    Sm,
    /// A row of a list on one line, the density's [`Row::OneLine`] high at least.
    Xs,
}

impl ItemSize {
    /// Its padding across and down, the gap between its parts, and its corners.
    fn room(self) -> (Space, Space, Space, Radius) {
        match self {
            Self::Default => (Space::Md, Space::Md, Space::Md, Radius::Lg),
            Self::Sm => (Space::Sm, Space::Sm, Space::Sm, Radius::Md),
            Self::Xs => (Space::Xs, Space::Xxs, Space::Sm, Radius::Md),
        }
    }
}

/// A row of content: a mark, a title and a description, actions at its end; a header above and a
/// footer under it. A list's row, a card, a link: what it is comes from what it holds.
///
/// Follows [shadcn-svelte's item](https://www.shadcn-svelte.com/docs/components/item): its
/// slots (`media`, `title`, `description`, `actions`, `header`, `footer`), variants and sizes.
/// With a click handler it is a button (or a link, [`Item::link`]): a tab stop that Enter and
/// Space activate, unless an [`ItemGroup`] holds it, the group being the one tab stop.
#[derive(IntoElement)]
pub struct Item {
    style: StyleRefinement,
    id: ElementId,
    label: Option<SharedString>,
    variant: ItemVariant,
    size: ItemSize,
    /// The density's row it is always as high as, whatever it holds ([`Item::row`]).
    row: Option<Row>,
    media: Option<AnyElement>,
    title: Option<AnyElement>,
    title_text: Option<SharedString>,
    title_tip: Option<TitleTip>,
    escape: Option<Escape>,
    description: Option<AnyElement>,
    description_text: Option<SharedString>,
    value: Option<AnyElement>,
    value_text: Option<SharedString>,
    value_builder: Option<ValueBuilder>,
    actions: Vec<AnyElement>,
    actions_on_hover: bool,
    hover_actions: Vec<HoverAction>,
    at_rest: Option<AnyElement>,
    header: Option<AnyElement>,
    footer: Option<AnyElement>,
    on_click: Option<ClickHandler>,
    link: bool,
    selected: bool,
    /// Whether it offers its menu to its list, over what being selected or highlighted says.
    offers_menu: Option<bool>,
    menu: Option<MenuBuilder>,
    /// Set by an [`ItemGroup`] or [`Item::option`]: whether it is an option of a list, not a tab
    /// stop of its own.
    place: Place,
    /// The part of a page it is, if a search can find it ([`Item::found`]).
    found: Option<Part>,
    /// Its place among its list's options, from 1, and their count ([`ListOption`](crate::ListOption)).
    position: Option<(usize, usize)>,
}

/// Where an [`Item`] is: alone; in an [`ItemGroup`] (highlighted: the one the arrows are on
/// when the group has the keyboard's focus); or an option of a list whose keys are elsewhere.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    Alone,
    Grouped { highlighted: bool },
    Option { highlighted: bool },
}

impl Place {
    /// Whether the keys of its list are on it: it shows the focus ring.
    fn highlighted(self) -> bool {
        matches!(
            self,
            Self::Grouped { highlighted: true } | Self::Option { highlighted: true }
        )
    }
}

impl Item {
    /// An empty item.
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            style: StyleRefinement::default(),
            id: id.into(),
            label: None,
            variant: ItemVariant::default(),
            size: ItemSize::default(),
            row: None,
            media: None,
            title: None,
            title_text: None,
            title_tip: None,
            escape: None,
            description: None,
            description_text: None,
            value: None,
            value_text: None,
            value_builder: None,
            actions: Vec::new(),
            actions_on_hover: false,
            hover_actions: Vec::new(),
            at_rest: None,
            header: None,
            footer: None,
            on_click: None,
            link: false,
            selected: false,
            offers_menu: None,
            menu: None,
            place: Place::Alone,
            found: None,
            position: None,
        }
    }

    /// Whether, an option of its list, it offers its menu to Shift+F10 in the list: in a list
    /// where several are chosen, the one the keys are on, not every one selected.
    #[must_use]
    pub(crate) fn offers_menu(mut self, offers: bool) -> Self {
        self.offers_menu = Some(offers);
        self
    }

    /// Its variant: [`ItemVariant::Default`] unless set.
    #[must_use]
    pub fn variant(mut self, variant: ItemVariant) -> Self {
        self.variant = variant;
        self
    }

    /// Its size: [`ItemSize::Default`] unless set.
    #[must_use]
    pub fn size(mut self, size: ItemSize) -> Self {
        self.size = size;
        self
    }

    /// Its accessible name; its title's text unless set.
    #[must_use]
    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = Some(label.into());
        self
    }

    /// What it is, at its start: an icon, an [`ItemMark`](crate::ItemMark), an
    /// [`Avatar`](crate::Avatar), an image.
    #[must_use]
    pub fn media(mut self, media: impl IntoElement) -> Self {
        self.media = Some(media.into_any_element());
        self
    }

    /// Its title, on one line.
    #[must_use]
    pub fn title(mut self, title: impl Into<SharedString>) -> Self {
        self.title_text = Some(title.into());
        self.title = None;
        self
    }

    /// Always as high as the density's `row`: one line of content (no description, header nor
    /// footer), its controls small ([`ControlSize::Sm`](crate::tokens::ControlSize::Sm)), centred
    /// with no padding above or under them, so they fit inside it by construction. A list of
    /// such items is as tall as its rows say, so what is under it can keep its place.
    #[must_use]
    pub(crate) fn row(mut self, row: Row) -> Self {
        self.row = Some(row);
        self
    }

    /// Its title, made of several parts on one line: a reference, a tag, then a text. Give it
    /// a [`label`](Self::label).
    #[must_use]
    pub fn title_element(mut self, title: impl IntoElement) -> Self {
        self.title = Some(title.into_any_element());
        self.title_text = None;
        self
    }

    /// What it is in a sentence, under the title, quieter: two lines at most. It is also the
    /// row's accessible description, so a screen reader says it after the row's name; a reason
    /// its action is off ("More languages will come.") is said here, as [`Field`](crate::Field)
    /// says its error.
    #[must_use]
    pub fn description(mut self, description: impl Into<SharedString>) -> Self {
        let description = description.into();
        let id = (self.id.clone(), "description");
        self.description = Some(
            Label::secondary(description.clone())
                .id(id)
                .line_clamp(2)
                .into_any_element(),
        );
        self.description_text = Some(description);
        self
    }

    /// What it is under the title, made of several parts; not an accessible description, the
    /// parts say themselves.
    #[must_use]
    pub fn description_element(mut self, description: impl IntoElement) -> Self {
        self.description = Some(description.into_any_element());
        self.description_text = None;
        self
    }

    /// Adds an action at its end: a [`Button`](crate::Button), a [`Tag`](crate::Tag), a count;
    /// repeat for several.
    #[must_use]
    pub fn action(mut self, action: impl IntoElement) -> Self {
        self.actions.push(action.into_any_element());
        self
    }

    /// Its value at its end, before its actions: a path, a setting's value. In the monospace
    /// font, on one line; it takes at most half the row and, longer, is cut (…), whole in its
    /// tooltip. `{id}-value`, a text assistive technology reads after the title.
    #[must_use]
    pub fn value(mut self, value: impl Into<SharedString>) -> Self {
        self.value_text = Some(value.into());
        self.value = None;
        self
    }

    /// Its value at its end, before its actions, as an element: a [`SecretValue`](crate::SecretValue),
    /// a muted word ("None"). It takes at most half the row, as [`Item::value`] does.
    #[must_use]
    pub fn value_element(mut self, value: impl IntoElement) -> Self {
        self.value = Some(value.into_any_element());
        self.value_text = None;
        self
    }

    /// Its value at its end, as [`Item::value_element`], built once it is known whether the
    /// keyboard is on the item and which [`Escape`] hides what it shows there: a value with a
    /// [`HoverCard`](crate::HoverCard). For an item with a [title tip](Item::title_tip).
    pub(crate) fn value_with(mut self, build: impl FnOnce(bool, Escape) -> AnyElement + 'static) -> Self {
        self.value_builder = Some(Box::new(build));
        self
    }

    /// `text`, what its title says whole, in a tooltip over the row while its title is drawn
    /// narrower than `natural` draws it: its title not cut, built by the function that builds the
    /// title (measured again when `text` or the rem size changes). On hover and while the
    /// keyboard is on it; always, `shown`, for a story (with the ring the keyboard draws). Its
    /// title is `{id}-title`, its tooltip `{id}-title-tip`.
    pub(crate) fn title_tip(
        mut self,
        text: impl Into<SharedString>,
        natural: impl Fn(&mut Window, &mut App) -> AnyElement + 'static,
        shown: bool,
    ) -> Self {
        self.title_tip = Some(TitleTip {
            text: text.into(),
            natural: Rc::new(natural),
            shown,
        });
        self
    }

    /// Shows the actions only while the pointer is over it or the focus is in it, the place they
    /// take kept so nothing moves.
    #[must_use]
    pub fn actions_on_hover(mut self, on_hover: bool) -> Self {
        self.actions_on_hover = on_hover;
        self
    }

    /// A button (or a button's menu) at its end, after its [actions](Item::action), shown only
    /// while the pointer is over it, the focus is in it, the keys of its list are on it or its
    /// menu is open: "Open in the browser", ⋯. The place it takes is kept, so nothing moves.
    /// Tab reaches it from the row the keyboard is on, and only from there (a row the keyboard
    /// can't be on keeps it in the Tab order); Enter or Space on it are its own. Repeat for
    /// several.
    #[must_use]
    pub fn hover_action(mut self, action: impl Into<HoverAction>) -> Self {
        self.hover_actions.push(action.into());
        self
    }

    /// What shows at its end while its [`hover_action`](Self::hover_action)s don't: they take its
    /// place, so it is as wide as they are at least. Without one, it stays.
    #[must_use]
    pub(crate) fn at_rest(mut self, element: impl IntoElement) -> Self {
        self.at_rest = Some(element.into_any_element());
        self
    }

    /// Something above its row, the full width: a caption, a picture.
    #[must_use]
    pub fn header(mut self, header: impl IntoElement) -> Self {
        self.header = Some(header.into_any_element());
        self
    }

    /// Something under its row, the full width: a bar, facts.
    #[must_use]
    pub fn footer(mut self, footer: impl IntoElement) -> Self {
        self.footer = Some(footer.into_any_element());
        self
    }

    /// What a click, Enter or Space does: it becomes a button.
    #[must_use]
    pub fn on_click(mut self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }

    /// With a click handler, a link rather than a button: it goes to something (an item, a page)
    /// rather than doing something.
    #[must_use]
    pub fn link(mut self, link: bool) -> Self {
        self.link = link;
        self
    }

    /// Whether it is the chosen one of its list.
    #[must_use]
    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    /// Makes it the part `key` of a page a search can find: tinted while `state` says it is the one
    /// found, and brought into view in the [`FoundPage`](crate::FoundPage) holding it. Not
    /// [`selected`](Item::selected), which it is in a list.
    #[must_use]
    pub fn found(mut self, state: &Entity<FoundState>, key: impl Into<SharedString>) -> Self {
        self.found = Some(Part::new(state, key));
        self
    }

    /// Makes it an option of a list whose focus and keys are elsewhere: a field that keeps the
    /// focus and moves the selection with its arrows ([`SuggestionList`](crate::SuggestionList)).
    /// An option to assistive technology, selected or not; no tab stop and no keys of its own.
    #[must_use]
    pub fn option(mut self) -> Self {
        self.place = Place::Option { highlighted: false };
        self
    }

    /// Whether the keys of its list are on it while the list has the keyboard's focus: the focus
    /// ring. An [`option`](Item::option) of a [`ListBox`](crate::ListBox), which this makes it.
    #[must_use]
    pub fn highlighted(mut self, highlighted: bool) -> Self {
        self.place = match self.place {
            Place::Grouped { .. } => Place::Grouped { highlighted },
            Place::Alone | Place::Option { .. } => Place::Option { highlighted },
        };
        self
    }

    /// The menu of a right click (and Shift+F10).
    #[must_use]
    pub fn context_menu(mut self, menu: impl Fn(&mut Window, &mut App) -> Menu + 'static) -> Self {
        self.menu = Some(Rc::new(menu));
        self
    }

    /// Its title over its description, taken out of it; with its [`TitleTip`] while the title is
    /// cut, as `tips` say.
    fn content(&mut self, id: &ElementId, tips: Option<&Tips>, window: &mut Window, cx: &mut App) -> Div {
        let size = self.size;
        let title = self.title.take().or_else(|| {
            self.title_text.clone().map(|text| {
                Label::new(text)
                    .id((id.clone(), "title"))
                    .typography(if size == ItemSize::Xs {
                        Typography::Sm
                    } else {
                        Typography::Md
                    })
                    .font_weight(FontWeight::MEDIUM)
                    .truncate()
                    .into_any_element()
            })
        });
        let tip = self.title_tip.take();
        let title = title.map(|title| {
            let line = div().flex().items_center().gap(Space::Xs).min_w_0().child(title);
            match tip.zip(tips) {
                Some((tip, tips)) => {
                    let natural = tip.natural.clone();
                    let whole = natural_width(
                        id,
                        "title",
                        &tip.text,
                        move |window, cx| natural(window, cx),
                        window,
                        cx,
                    );
                    let tip_id = ElementId::Name(format!("{id}-title").into());
                    tips.tip(tip_id.clone(), tip.text, whole)
                        .shown(tip.shown)
                        .wrap(line.id(tip_id), window, cx)
                        .into_any_element()
                }
                None => line.into_any_element(),
            }
        });
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(if size == ItemSize::Default {
                Space::Xs
            } else {
                Space::Xxs
            })
            .children(title)
            .children(self.description.take())
    }

    /// Its value: an element, or its text cut and whole in a tooltip while cut, as `tips` say.
    fn value_part(
        &mut self,
        id: &ElementId,
        tips: Option<&Tips>,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<AnyElement> {
        if let Some(build) = self.value_builder.take() {
            let (keyboard, escape) = tips.map_or_else(Default::default, |tips| (tips.keyboard, tips.escape.clone()));
            return Some(build(keyboard, escape));
        }
        let (Some(text), Some(tips)) = (self.value_text.take(), tips) else {
            return self.value.take();
        };
        // The same label measured and drawn, cut only where it is drawn.
        let label = |text: SharedString, id: ElementId| Label::code(text).id(id).whitespace_nowrap();
        let natural = {
            let (text, id) = (text.clone(), id.clone());
            move |_: &mut Window, _: &mut App| {
                label(text.clone(), (id.clone(), "value-natural").into()).into_any_element()
            }
        };
        let whole = natural_width(id, "value", &text, natural, window, cx);
        let trigger = div()
            .id((id.clone(), "value-text"))
            .min_w_0()
            .child(label(text.clone(), (id.clone(), "value-label").into()).truncate());
        Some(
            tips.tip(ElementId::Name(format!("{id}-value").into()), text, whole)
                .wrap(trigger, window, cx)
                .into_any_element(),
        )
    }

    /// What its tooltips share, if it has any (none: nothing kept for them): where it was drawn
    /// last frame, the tooltips going over it so they cover none of the rows after it (the ones
    /// Down moves to); the [`Escape`] of what holds the keys, its group's or, when it is the tab
    /// stop (`own`), its own; and whether the keyboard is on it (`keyboard`).
    fn tips(&self, id: &ElementId, (keyboard, own): (bool, bool), window: &mut Window, cx: &mut App) -> Option<Tips> {
        if self.title_tip.is_none() && self.value_text.is_none() {
            return None;
        }
        let drawn = window
            .use_keyed_state((id.clone(), "drawn"), cx, |_, _| Drawn::default())
            .read(cx)
            .clone();
        let escape = match (&self.escape, own) {
            (Some(escape), _) => escape.clone(),
            (None, true) => {
                let escape = window
                    .use_keyed_state((id.clone(), "escape"), cx, |_, _| Escape::default())
                    .read(cx)
                    .clone();
                escape.frame();
                escape
            }
            // No key reaches it (a row its list's keys are not on): nothing to hide.
            (None, false) => Escape::default(),
        };
        Some(Tips {
            drawn,
            escape,
            keyboard,
        })
    }

    /// Its parts with their tooltips, taken out of it: whether it shows its ring, its title over
    /// its description, its value; its own Escape when it is the tab `stop` (the keys are its),
    /// and what measures where it is drawn, for its tooltips.
    fn drawn_parts(
        &mut self,
        id: &ElementId,
        stop: Option<&(FocusHandle, bool)>,
        window: &mut Window,
        cx: &mut App,
    ) -> Parts {
        // A story shows its title's tooltip as the keyboard on it does: with its ring.
        let ring = self.place.highlighted()
            || stop.is_some_and(|(_, ring)| *ring)
            || self.title_tip.as_ref().is_some_and(|tip| tip.shown);
        let tips = self.tips(id, (ring, stop.is_some()), window, cx);
        let content = self.content(id, tips.as_ref(), window, cx);
        let value = self.value_part(id, tips.as_ref(), window, cx);
        let escape = tips
            .as_ref()
            .filter(|_| stop.is_some() && self.escape.is_none())
            .map(|tips| tips.escape.clone());
        let measure = tips.map(|tips| measured(tips.drawn).into_any_element());
        Parts {
            ring,
            content,
            value,
            escape,
            measure,
        }
    }

    /// Its tab stop and whether it shows its focus, if it is a button or link of its own (in a
    /// group, the group is the tab stop and moves among them); and the handle its actions show
    /// with, as on hover, when the focus is on it or on one of their controls.
    fn focus(
        &self,
        id: &ElementId,
        grouped: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> (Option<(FocusHandle, bool)>, Option<FocusHandle>) {
        let stop = (self.on_click.is_some() && !grouped).then(|| keyboard::tab_stop(id, window, cx));
        let within = match &stop {
            Some((focus, _)) => Some(focus.clone()),
            None => self.has_quiet_actions().then(|| focus_within(id, window, cx)),
        };
        (stop, within)
    }

    /// Its actions at the end of its row, `hover` ones after the others, quiet until the row
    /// (its hover `group`) is hovered or `focused`; all of them quiet with `all_quiet`
    /// ([`Item::actions_on_hover`]). Their place is kept either way.
    fn actions(
        id: &ElementId,
        group: &SharedString,
        (focused, reachable): (bool, bool),
        all_quiet: bool,
        actions: Vec<AnyElement>,
        (hover, at_rest): (Vec<HoverAction>, &mut Option<AnyElement>),
    ) -> Option<impl IntoElement + use<>> {
        if actions.is_empty() && hover.is_empty() {
            return None;
        }
        // Out of the Tab order where the keyboard is not: one row's, not every row's.
        let hover: Vec<AnyElement> = hover.into_iter().map(|action| action.draw(reachable)).collect();
        // All quiet: the whole part is, its actions in one.
        let (shown, quiet) = if all_quiet {
            (actions.into_iter().chain(hover).collect(), Vec::new())
        } else {
            (actions, hover)
        };
        let quiet = (!quiet.is_empty()).then(|| {
            keyboard::quiet_until_hovered(
                div()
                    .id((id.clone(), "hover-actions"))
                    .test_support()
                    .flex()
                    .items_center()
                    .gap(Space::Xs),
                group.clone(),
                focused,
            )
            .children(quiet)
        });
        // Over what they take the place of.
        let quiet = quiet.map(|quiet| match at_rest.take() {
            Some(rest) => div()
                .relative()
                .flex()
                .child(keyboard::gives_way_on_hover(div(), group.clone(), focused).child(rest))
                .child(quiet.absolute().inset_0().justify_end())
                .into_any_element(),
            None => quiet.into_any_element(),
        });
        Some(
            div()
                .id((id.clone(), "actions"))
                .test_support()
                // A click on an action is the action's: it doesn't open the row too.
                .on_click(|_, _, cx| cx.stop_propagation())
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap(Space::Xs)
                .when(all_quiet, |actions| {
                    keyboard::quiet_until_hovered(actions, group.clone(), focused)
                })
                .children(shown)
                .children(quiet),
        )
    }

    /// Its height when one row high ([`Item::row`]): it then holds one line, no description,
    /// header nor footer.
    fn row_height(&self, cx: &App) -> Option<Rems> {
        debug_assert!(
            self.row.is_none() || (self.description.is_none() && self.header.is_none() && self.footer.is_none()),
            "an item one row high holds one line: no description, header nor footer"
        );
        self.row.map(|row| cx.density().row_height(row))
    }

    /// Whether some of its actions show only on hover and focus.
    fn has_quiet_actions(&self) -> bool {
        (self.actions_on_hover && !self.actions.is_empty()) || !self.hover_actions.is_empty()
    }

    /// What it is to assistive technology: an option of its group, a link or a button, or a
    /// group of what it holds.
    fn role(&self) -> Role {
        match (self.place, self.on_click.is_some()) {
            (Place::Option { .. }, _) | (Place::Grouped { .. }, true) => Role::ListBoxOption,
            (Place::Grouped { .. }, false) => Role::ListItem,
            (Place::Alone, true) if self.link => Role::Link,
            (Place::Alone, true) => Role::Button,
            (Place::Alone, false) => Role::Group,
        }
    }

    fn name(&self) -> SharedString {
        self.label
            .clone()
            .or_else(|| self.title_text.clone())
            .unwrap_or_default()
    }
}

impl RenderOnce for Item {
    fn render(mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let style = std::mem::take(&mut self.style);

        let name = self.name();
        let theme = cx.theme();
        let (border, muted_bg, hover, active) = (theme.border, theme.muted, theme.list_hover, theme.list_active);
        let tint = self.found.as_ref().and_then(|part| part.tint(cx));
        let id = self.id.clone();
        let ((padding_x, padding_y, gap, radius), height) = (self.size.room(), self.row_height(cx));
        let radius = radius.get(cx);
        let (has_description, description) = (self.description.is_some(), self.description_text.take());
        // In a list, the list is the tab stop (or the field its keys are in).
        let grouped = self.place != Place::Alone;
        let role = self.role();

        let (stop, within) = self.focus(&id, grouped, window, cx);
        let parts = self.drawn_parts(&id, stop.as_ref(), window, cx);
        let (menu_open, opened) = crate::overlays::menu_state(&id, self.menu.is_some(), window, cx);
        // Hover shows its quiet actions; so do the focus in it, the keys of its list on it and
        // its open menu.
        let focused = self.place.highlighted()
            || opened
            || within
                .as_ref()
                .is_some_and(|within| within.contains_focused(window, cx));
        // Its hover actions are tab stops where the keyboard is: on it, or in it. A row the
        // keyboard can't be on (no click, alone) keeps them in the Tab order.
        let reachable = focused || (!grouped && stop.is_none());
        let group: SharedString = format!("item-{id}").into();
        let actions = Self::actions(
            &id,
            &group,
            (focused, reachable),
            self.actions_on_hover,
            std::mem::take(&mut self.actions),
            (std::mem::take(&mut self.hover_actions), &mut self.at_rest),
        );

        let row = div()
            .flex()
            .gap(gap)
            .when(has_description && self.size == ItemSize::Default, |row| {
                row.items_start()
            })
            .when(!(has_description && self.size == ItemSize::Default), |row| {
                row.items_center()
            })
            .children(self.media.map(media_slot))
            .child(parts.content)
            .children(parts.value.map(|value| value_slot(&id, value)))
            .children(self.at_rest.map(|rest| div().flex_shrink_0().child(rest)))
            .children(actions);

        let on_click = self.on_click;
        let item = div()
            .id(id.clone())
            .test_support()
            .role(role)
            .aria_label(name.clone())
            .when_some(description, |item, description| item.aria_description(description))
            .when(grouped || self.selected, |item| item.aria_selected(self.selected))
            .when_some(self.position, |item, (position, count)| {
                item.aria_position_in_set(position).aria_size_of_set(count)
            })
            .group(group)
            .when_some(within, |item, within| item.track_focus(&within))
            .when_some(parts.escape, |item, escape| {
                item.on_key_down(move |event, window, cx| escape.on_key(event, window, cx))
            })
            .flex()
            .flex_col()
            .gap(gap)
            .px(padding_x)
            .py(padding_y)
            .when(self.size == ItemSize::Xs, |item| {
                item.min_h(cx.density().row_height(Row::OneLine)).justify_center()
            })
            .when_some(height, |item, height| item.h(height).py_0())
            .rounded(radius)
            .border_1()
            .border_color(if self.variant == ItemVariant::Outline {
                border
            } else {
                gpui_kit::transparent_black()
            })
            .when(self.variant == ItemVariant::Muted, |item| item.bg(muted_bg))
            .when_some(tint, Styled::bg)
            .when(self.selected, |item| item.bg(active))
            .when_some(on_click, |item, handler| {
                item.cursor_pointer()
                    .when(!self.selected && tint.is_none(), |item| {
                        item.hover(move |item| item.bg(hover))
                    })
                    .on_click(move |event, window, cx| {
                        if keyboard::clicks(role, event) {
                            handler(event, window, cx);
                        }
                    })
            })
            .when(parts.ring, |item| item.focus_ring_style(window, cx))
            .children(self.header)
            .child(row)
            .when_some(parts.measure, |item, measure| item.relative().child(measure))
            .children(self.footer)
            .refine_style(&style);
        // The selected option of a list offers its menu to it, from the keyboard or a click.
        let offers = matches!(self.place, Place::Option { .. })
            && self.offers_menu.unwrap_or(self.selected || self.place.highlighted());
        let item = Self::with_menu(&id, name, item, self.menu.zip(menu_open), offers, window, cx);
        Part::place(self.found.as_ref(), item, cx)
    }
}

impl Item {
    /// `item` with its menu on right click, if it has one. The selected option of a list `offers`
    /// it to the list: Shift+F10 opens it from there.
    fn with_menu(
        id: &ElementId,
        name: SharedString,
        item: impl IntoElement,
        menu: Option<(MenuBuilder, Entity<bool>)>,
        offers: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let Some((menu, open)) = menu else {
            return item.into_any_element();
        };
        let trigger =
            ContextMenu::new((id.clone(), "menu"), name, item, move |window, cx| menu(window, cx)).tracks(open);
        if !offers {
            return trigger.into_any_element();
        }
        let keys = crate::navigation::offered_menu_keys(id, window, cx);
        trigger.keys(keys).into_any_element()
    }
}

/// A button, or a button's menu, at the end of an [`Item`] shown only on hover and where the
/// keyboard is ([`Item::hover_action`]): only these can leave the Tab order while hidden.
pub struct HoverAction(HoverKind);

enum HoverKind {
    Button(crate::Button),
    Menu(crate::DropdownMenu),
}

impl HoverAction {
    /// Drawn, a tab stop or not.
    fn draw(self, tab_stop: bool) -> AnyElement {
        match self.0 {
            HoverKind::Button(button) => button.tab_stop(tab_stop).into_any_element(),
            HoverKind::Menu(menu) => menu.tab_stop(tab_stop).into_any_element(),
        }
    }
}

impl From<crate::Button> for HoverAction {
    fn from(button: crate::Button) -> Self {
        Self(HoverKind::Button(button))
    }
}

impl From<crate::DropdownMenu> for HoverAction {
    fn from(menu: crate::DropdownMenu) -> Self {
        Self(HoverKind::Menu(menu))
    }
}

impl std::fmt::Debug for HoverAction {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.0 {
            HoverKind::Button(button) => f.debug_tuple("HoverAction").field(button).finish(),
            HoverKind::Menu(menu) => f.debug_tuple("HoverAction").field(menu).finish(),
        }
    }
}

/// The place of an item's mark, before its title.
fn media_slot(media: AnyElement) -> Div {
    div()
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .child(media)
}

/// The value at the end of the item `id`, before its actions: at most half the row.
fn value_slot(id: &ElementId, value: AnyElement) -> impl IntoElement {
    div()
        .id((id.clone(), "value"))
        .test_support()
        .flex_initial()
        .min_w_0()
        .max_w(gpui_kit::relative(0.5))
        .flex()
        .items_center()
        .justify_end()
        .child(value)
}

/// The focus handle of the item `id` that holds the focus of its controls, so its quiet actions
/// show while the focus is in it: kept with it.
fn focus_within(id: &ElementId, window: &mut Window, cx: &mut App) -> FocusHandle {
    let within = window.use_keyed_state((id.clone(), "within"), cx, |_, cx| cx.focus_handle());
    within.read(cx).clone()
}

impl Styled for Item {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl std::fmt::Debug for Item {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Item")
            .field("id", &self.id)
            .field("label", &self.name())
            .field("variant", &self.variant)
            .field("size", &self.size)
            .finish_non_exhaustive()
    }
}

/// Items one under the other: a list of [`Item`]s.
///
/// Follows shadcn-svelte's item group. When its items can be clicked it is a list box (WAI-ARIA):
/// one tab stop, Up and Down (Home, End) move among them, Enter or Space activates the one the
/// arrows are on.
#[derive(IntoElement)]
pub struct ItemGroup {
    style: StyleRefinement,
    id: ElementId,
    label: SharedString,
    items: Vec<Item>,
    height: Option<Length>,
    focus: Option<FocusHandle>,
    separated: Vec<usize>,
}

impl ItemGroup {
    /// An empty group; `label` names it ("Linked items").
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            style: StyleRefinement::default(),
            id: id.into(),
            label: label.into(),
            items: Vec::new(),
            height: None,
            focus: None,
            separated: Vec::new(),
        }
    }

    /// At most `height` tall: past it, its items scroll, the one the arrows go to brought into
    /// view, and the selected one as it is first drawn.
    #[must_use]
    pub(crate) fn scrolls(mut self, height: impl Into<Length>) -> Self {
        self.height = Some(height.into());
        self
    }

    /// Takes the keys through `focus`, its owner's, only this group tracking it: kept by its owner
    /// to move the focus to it (as a popover holding it opens). A tab stop, as without one,
    /// however its owner made it.
    #[must_use]
    pub(crate) fn focus(mut self, focus: &FocusHandle) -> Self {
        self.focus = Some(focus.clone().tab_stop(true));
        self
    }

    /// A line between the items added so far and the next one.
    #[must_use]
    pub(crate) fn separator(mut self) -> Self {
        self.separated.push(self.items.len());
        self
    }

    /// Adds an item; repeat for several.
    #[must_use]
    pub fn item(mut self, item: impl Into<Item>) -> Self {
        self.items.push(item.into());
        self
    }

    /// Adds items.
    #[must_use]
    pub fn items(mut self, items: impl IntoIterator<Item = impl Into<Item>>) -> Self {
        self.items.extend(items.into_iter().map(Into::into));
        self
    }
}

impl RenderOnce for ItemGroup {
    fn render(mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let style = std::mem::take(&mut self.style);

        let id = self.id.clone();
        let handlers: Vec<Option<ClickHandler>> = self.items.iter().map(|item| item.on_click.clone()).collect();
        let interactive = handlers.iter().any(Option::is_some);
        // The arrows move among the items a click or a key does something on.
        let clickable: Vec<usize> = (0..handlers.len()).filter(|&at| handlers[at].is_some()).collect();
        let count = self.items.len();
        let first = self
            .items
            .iter()
            .position(|item| item.selected && item.on_click.is_some())
            .or_else(|| clickable.first().copied())
            .unwrap_or_default();
        let active: Entity<usize> = window.use_keyed_state((id.clone(), "active"), cx, move |_, _| first);
        let current = (*active.read(cx)).min(count.saturating_sub(1));
        let focus = self
            .focus
            .take()
            .unwrap_or_else(|| keyboard::tab_stop(&id, window, cx).0);
        let focused = interactive && focus.is_focused(window) && window.last_input_was_keyboard();
        // Escape hides what the row the keys are on shows to them, the keys not in the row.
        let escape = window
            .use_keyed_state((id.clone(), "escape"), cx, |_, _| Escape::default())
            .read(cx)
            .clone();
        escape.frame();
        let chosen = self.items.iter().position(|item| item.selected);
        let scroll = self.height.map(|height| (height, scrolled_to(&id, chosen, window, cx)));
        let follows = scroll.as_ref().map(|(_, scroll)| scroll.clone());
        let rem = window.rem_size();

        let separated = self.separated;
        let items = self.items.into_iter().enumerate().map(|(index, mut item)| {
            item.place = Place::Grouped {
                highlighted: focused && index == current,
            };
            if index == current {
                item.escape = Some(escape.clone());
            }
            let pointer = active.clone();
            // A click moves the arrows' place there too.
            div()
                .on_mouse_down(gpui_kit::MouseButton::Left, move |_, _, cx| {
                    pointer.update(cx, |active, cx| {
                        *active = index;
                        cx.notify();
                    });
                })
                // In the item's own place, so that the items count as many places as they are.
                .when(separated.contains(&index), |place| {
                    place.child(crate::Separator::horizontal().my(Space::Xs))
                })
                .child(item)
        });
        let keys = active.clone();
        let escaping = escape.clone();
        let group = div()
            .id(id)
            .test_support()
            .role(if interactive { Role::ListBox } else { Role::List })
            .aria_label(self.label)
            .flex()
            .flex_col()
            .gap(Space::Xxs)
            .when(interactive, |group| {
                let own = focus.clone();
                group.track_focus(&focus).on_key_down(move |event, window, cx| {
                    // Keys for a control in a row (its action button) are that control's, not the
                    // group's: Enter on it presses it, without opening the row as well.
                    if !own.is_focused(window) {
                        return;
                    }
                    let at = (*keys.read(cx)).min(count.saturating_sub(1));
                    let next = keyboard::moves(event).map(|to| step(&clickable, at, to));
                    if let Some(next) = next {
                        cx.stop_propagation();
                        if next != at {
                            escaping.reset();
                        }
                        if let Some(scroll) = &follows {
                            scroll.scroll_to_item(next);
                        }
                        keys.update(cx, |active, cx| {
                            *active = next;
                            cx.notify();
                        });
                    } else if keyboard::activates(event)
                        && let Some(Some(handler)) = handlers.get(at)
                    {
                        cx.stop_propagation();
                        handler(&ClickEvent::default(), window, cx);
                    } else {
                        escaping.on_key(event, window, cx);
                    }
                })
            })
            .children(items);
        match scroll {
            Some((height, scroll)) => (div()
                .relative()
                .child(group.max_h(height).overflow_y_scroll().track_scroll(&scroll))
                .child(crate::navigation::rows_scrollbar(&scroll, rem)))
            .refine_style(&style)
            .into_any_element(),
            None => group.refine_style(&style).into_any_element(),
        }
    }
}

/// The scroll of the group `id`, kept with it: on its `chosen` item as it is first drawn.
fn scrolled_to(id: &ElementId, chosen: Option<usize>, window: &mut Window, cx: &mut App) -> ScrollHandle {
    let scroll = window.use_keyed_state((id.clone(), "scroll"), cx, move |_, _| {
        let scroll = ScrollHandle::new();
        if let Some(chosen) = chosen {
            scroll.scroll_to_item(chosen);
        }
        scroll
    });
    scroll.read(cx).clone()
}

/// Where a move `to` from `at` lands among the `clickable` places; at an end, it stays.
fn step(clickable: &[usize], at: usize, to: keyboard::Move) -> usize {
    let next = match to {
        keyboard::Move::Previous => clickable.iter().rev().find(|&&place| place < at),
        keyboard::Move::Next => clickable.iter().find(|&&place| place > at),
        keyboard::Move::First => clickable.first(),
        keyboard::Move::Last => clickable.last(),
    };
    next.copied().unwrap_or(at)
}

impl Styled for ItemGroup {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl std::fmt::Debug for ItemGroup {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ItemGroup")
            .field("id", &self.id)
            .field("items", &self.items.len())
            .finish_non_exhaustive()
    }
}

impl crate::ListOption for Item {
    fn position(mut self, position: usize, count: usize) -> Self {
        self.position = Some((position, count));
        self
    }
}

/// What an [`Item::title_tip`] says, and its title not cut, which it is measured against.
struct TitleTip {
    text: SharedString,
    natural: ElementBuilder,
    shown: bool,
}

/// Draws an element: what is measured, not cut.
type ElementBuilder = Rc<dyn Fn(&mut Window, &mut App) -> AnyElement>;

/// Builds a value, given whether the keyboard is on its item and the [`Escape`] of its keys.
type ValueBuilder = Box<dyn FnOnce(bool, Escape) -> AnyElement>;

/// The parts of an [`Item`] its tooltips go with: see [`Item::drawn_parts`].
struct Parts {
    ring: bool,
    content: Div,
    value: Option<AnyElement>,
    escape: Option<Escape>,
    measure: Option<AnyElement>,
}

/// What the tooltips of an [`Item`] share: see [`Item::tips`].
struct Tips {
    drawn: Drawn,
    escape: Escape,
    keyboard: bool,
}

impl Tips {
    /// A tooltip `id` saying `text` while its trigger is narrower than `whole`, over the item.
    fn tip(&self, id: ElementId, text: SharedString, whole: gpui_kit::Pixels) -> Tip {
        Tip::new(id, text, self.escape.clone())
            .when_narrower_than(whole)
            .keyboard(self.keyboard)
            .over(self.drawn.clone())
    }
}

/// Keeps where the item is drawn in `drawn`, for its tooltips to go over it.
fn measured(drawn: Drawn) -> impl IntoElement {
    gpui_kit::canvas(move |bounds, _, _| drawn.set(Some(bounds)), |_, (), _, _| {})
        .absolute()
        .inset_0()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_arrows_skip_the_items_nothing_happens_on() {
        let clickable = [0, 2, 3];
        assert_eq!(step(&clickable, 0, keyboard::Move::Next), 2, "item 1 does nothing");
        assert_eq!(step(&clickable, 2, keyboard::Move::Previous), 0);
        assert_eq!(step(&clickable, 3, keyboard::Move::Next), 3, "the last stays");
        assert_eq!(step(&clickable, 0, keyboard::Move::Previous), 0, "the first stays");
        assert_eq!(step(&clickable, 2, keyboard::Move::First), 0);
        assert_eq!(step(&clickable, 0, keyboard::Move::Last), 3);
    }
}
