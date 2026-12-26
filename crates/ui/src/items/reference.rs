use std::rc::Rc;

use gargouille_model::ItemKey;
use gpui_kit::StyleRefinement;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::{StyledExt as _, ThemeStyled as _};
use gpui_kit::prelude::*;
use gpui_kit::{App, ElementId, FontWeight, Pixels, Role, SharedString, TestSupportExt as _, Window, div};

use super::{ItemMark, StackBar, StateTag};
use crate::keyboard;
use crate::live::{self, ItemSnapshot};
use crate::theme::ActiveSurfaces as _;
use crate::tokens::{Radius, Space, Typography, TypographyExt as _};
use crate::{ContextMenu, Cut, HoverCard, Label};

/// How a reference too long for its place is cut: in its middle, so that both its owner and its
/// number show ("podman-desktop/ext…dashboard#1633"), the parts that tell items apart. It gives way
/// to the room left (`min_w_0`). Its owner says it whole in a tooltip and the accessible name.
pub(crate) fn cut_reference(reference: Label) -> Label {
    Cut::Middle.apply(reference)
}

/// What an item is, at a glance: its mark, reference and state over its title; then, when its
/// snapshot gives them, a line about where it stands and the bar of the changes it holds (a
/// stack's). The content of every item's [`HoverCard`].
#[derive(Debug, IntoElement)]
pub struct ItemCard {
    style: StyleRefinement,
    id: ElementId,
    item: ItemSnapshot,
}

impl ItemCard {
    /// The card of `item`.
    pub fn new(id: impl Into<ElementId>, item: ItemSnapshot) -> Self {
        Self {
            id: id.into(),
            item,
            style: StyleRefinement::default(),
        }
    }
}

impl RenderOnce for ItemCard {
    fn render(mut self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let style = std::mem::take(&mut self.style);

        let item = self.item;
        (div()
            .id(self.id.clone())
            .test_support()
            .role(Role::Group)
            .aria_label(item.summary())
            .flex()
            .flex_col()
            .gap(Space::Sm)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(Space::Sm)
                    .child(ItemMark::new(item.item_type, item.state, item.source))
                    .child(
                        Label::secondary(item.reference)
                            .id((self.id.clone(), "reference"))
                            .flex_1()
                            .truncate(),
                    )
                    .child(StateTag::new(
                        (self.id.clone(), "state"),
                        item.item_type,
                        item.state,
                        item.state_label,
                    )),
            )
            .child(
                Label::new(item.title)
                    .id((self.id.clone(), "title"))
                    .font_weight(FontWeight::MEDIUM),
            )
            .children(item.detail.map(|detail| {
                Label::secondary(detail)
                    .id((self.id.clone(), "detail"))
                    .typography(Typography::Sm)
            }))
            .children(
                item.progress
                    .map(|progress| StackBar::new((self.id, "progress"), progress)),
            ))
        .refine_style(&style)
    }
}

impl Styled for ItemCard {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

/// An item named in a text, as it is now: its icon in its state's colour, its source's mark at
/// the icon's corner ([`ItemMark`]), and its reference. A pull request merged
/// while the text is on screen turns purple there. Opens the item on click, shows its
/// [`ItemCard`] on hover and its menu on right click, like every item of the app.
///
/// Written as a link, it says what the link points at in the item after the reference, muted
/// ("acme/widget#12 (comment)"), as the [resolver](crate::live::ReferenceResolver::link) words
/// it, and gives that link, as written, to what opens it and to its menu. Its card is the item's.
/// Without words of its link's, it says the item's own ([`ItemSnapshot::words`]: "(stack of 11)").
///
/// An item the [directory](crate::live::ItemDirectory) does not know stays the text it was.
#[derive(Debug, IntoElement)]
pub struct ItemChip {
    style: StyleRefinement,
    id: ElementId,
    key: ItemKey,
    text: SharedString,
    line: Option<(Pixels, Pixels)>,
    plain: bool,
}

impl ItemChip {
    /// `key`, written `text` where it was found: a reference, or a whole link.
    pub fn new(id: impl Into<ElementId>, key: ItemKey, text: impl Into<SharedString>) -> Self {
        Self {
            style: StyleRefinement::default(),
            id: id.into(),
            key,
            text: text.into(),
            line: None,
            plain: false,
        }
    }

    /// Only the chip: no click, hover card or menu. Inside a text being written, where a click
    /// places the caret.
    #[must_use]
    pub fn plain(mut self) -> Self {
        self.plain = true;
        self
    }

    /// Set in a line of text of `font_size` on `line_height`: as tall as the line, in its font.
    #[must_use]
    pub(crate) fn line(mut self, font_size: Pixels, line_height: Pixels) -> Self {
        self.line = Some((font_size, line_height));
        self
    }
}

impl RenderOnce for ItemChip {
    fn render(mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let style = std::mem::take(&mut self.style);

        let Some(item) = live::snapshot(&self.key, cx) else {
            return div().child(self.text).refine_style(&style).into_any_element();
        };
        // Read as the item is, while it draws. A link the resolver now reads as another item's
        // says nothing of this one.
        let shown = live::link(&self.text, cx).filter(|shown| shown.link.key == self.key);
        let (link, words) = shown.map_or((None, None), |shown| (Some(Rc::new(shown.link)), shown.words));
        let words = words.or_else(|| item.words.clone());
        let named: SharedString = match &words {
            Some(words) => format!("{} {words}", item.reference).into(),
            None => item.reference.clone(),
        };
        let hover = cx.theme().list_hover;
        let muted = cx.theme().muted_foreground;
        let surface = cx.surfaces().inline;
        let radius = Radius::Sm.get(cx);
        let open = (self.key.clone(), link.clone());
        let chip_id = ElementId::from((self.id.clone(), "chip"));
        // A link in a text: a tab stop of its own, Enter opens it. Plain, in a text being
        // written, it stays out of the tab order.
        let stop = (!self.plain).then(|| keyboard::tab_stop(&chip_id, window, cx));
        let chip = div()
            .id(chip_id)
            .test_support()
            // Plain, it is a picture of the item in a text being written: not a link.
            .role(if self.plain { Role::Label } else { Role::Link })
            .aria_label(item.summary_as(&named))
            .when(!self.plain, |chip| chip.cursor_pointer())
            .flex()
            .items_center()
            // Room for the source's mark, over its icon's corner.
            .gap(Space::Xs)
            .px(Space::Xxs)
            .rounded(radius)
            .bg(surface)
            .when(!self.plain, |chip| chip.hover(move |chip| chip.bg(hover)))
            .when(!self.plain, |chip| {
                chip.on_click(move |event, window, cx| {
                    // A link: a click or Enter follows it; Space is left to scroll.
                    if keyboard::clicks(Role::Link, event) {
                        live::open(&open.0, open.1.as_deref(), window, cx);
                    }
                })
            })
            .when_some(stop, |chip, (focus, ring)| {
                chip.track_focus(&focus)
                    .when(ring, |chip| chip.focus_ring_style(window, cx))
            })
            // As on rows, tabs and suggestions: what it is, and where it comes from.
            .child(ItemMark::new(item.item_type, item.state, item.source))
            .when_some(self.line, |chip, (font_size, line_height)| {
                chip.text_size(font_size).line_height(line_height)
            })
            .child(item.reference.clone())
            .when_some(words, |chip, words| chip.child(div().text_color(muted).child(words)));
        let chip = chip.refine_style(&style);
        if self.plain {
            return chip.into_any_element();
        }
        let menu = self.key;
        let card = item.clone();
        let card_id = self.id.clone();
        HoverCard::new(
            (self.id.clone(), "hover"),
            ContextMenu::new((self.id, "menu"), named, chip, move |window, cx| {
                live::menu(&menu, link.as_deref(), window, cx)
            }),
            move |_, _| ItemCard::new((card_id.clone(), "card"), card.clone()).into_any_element(),
        )
        .into_any_element()
    }
}

impl Styled for ItemChip {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}
