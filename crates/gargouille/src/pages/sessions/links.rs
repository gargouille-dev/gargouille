//! The items linked to what a tab shows, on top of its page's margin: the item the tab is about
//! first, the items it links, then those a session's turns worked on (offered in a section
//! of their own, each linked or dismissed by the user, never linked by itself) and those linked
//! to the session. Choosing one shows it under the list, which does not move. A row opens its
//! item in a tab and in the browser and has its menu on hover and focus.

use std::rc::Rc;
use std::sync::Arc;

use gargouille_engine::Engine;
use gargouille_model::agent::{LinkFound, LinkState, SessionKey, SessionLink};
use gargouille_model::{ItemKey, ItemState, SourceIdentity};
use gargouille_ui::{
    Button, ButtonVariant, DropdownMenu, IconName, ItemMark, LinkedItem, LinkedItems, tokens::ControlSize,
};
use gpui_kit::{App, ElementId, Entity, SharedString, Window};

use crate::parts::item_menu::ItemMenu;
use crate::parts::tell::run;
use crate::state::{LiveItems, SessionModel};
use crate::text;

/// What opens an item: in the margin, or in its tab.
pub type OpenHandler = Rc<dyn Fn(&ItemKey, &mut Window, &mut App)>;

/// An item the margin lists before a session's links: the tab's own item, one it links.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed {
    /// The item.
    pub key: ItemKey,
    /// How it relates to the tab's item ("closes this"); none for the item itself.
    pub relation: Option<SharedString>,
}

/// The margin's lists: what a session's turns offered, the items listed.
pub struct Linked {
    /// The items a session's turns offered, each linked or dismissed by the user; none when
    /// there are none.
    pub offered: Option<LinkedItems>,
    /// The list of the items listed.
    pub linked: LinkedItems,
    /// The items listed, in their order.
    pub listed: Vec<ItemKey>,
    /// Those of them listed in sight: not folded under "Merged or closed".
    pub in_sight: Vec<ItemKey>,
}

impl Linked {
    /// Whether the list would hold only `own`, the item shown under it: nothing offered, nothing
    /// else listed. Also when nothing is listed at all (`own` of no configured source has no
    /// row), as the list would then show only its "none" line above the item.
    #[must_use]
    pub fn lists_only(&self, own: &ItemKey) -> bool {
        self.offered.is_none() && self.listed.iter().all(|listed| listed == own)
    }
}

impl std::fmt::Debug for Linked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Linked")
            .field("offered", &self.offered.is_some())
            .field("listed", &self.listed)
            .finish_non_exhaustive()
    }
}

/// What the rows of the margin's list need: how items are named and marked, which one is
/// shown, and what choosing or opening one does.
pub struct Margin<'a> {
    /// The engine: items' references, links and dismissals.
    pub engine: &'a Arc<Engine>,
    /// The items known: their kind, state and title, without reading them.
    pub live: &'a LiveItems,
    /// An item's source, for its mark; an item of no configured source is left out.
    pub source: &'a dyn Fn(&ItemKey) -> Option<SourceIdentity>,
    /// The item shown under the list.
    pub chosen: Option<&'a ItemKey>,
    /// Shows an item under the list.
    pub choose: &'a OpenHandler,
    /// Opens an item in its tab (from its menu).
    pub open: &'a OpenHandler,
}

impl std::fmt::Debug for Margin<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Margin")
            .field("chosen", &self.chosen)
            .finish_non_exhaustive()
    }
}

/// How an item came to the session, in words.
fn found_said(found: LinkFound) -> SharedString {
    text(match found {
        LinkFound::Named => "session.link.named",
        LinkFound::Pushed => "session.link.pushed",
        LinkFound::Opened => "session.link.opened",
        LinkFound::User => "session.link.user",
    })
}

/// Whether an item in `state` is over: it goes under "Merged or closed", folded.
fn over(state: ItemState) -> bool {
    matches!(state, ItemState::Merged | ItemState::Closed | ItemState::Done)
}

/// The items a margin lists, in its order: `first` (a tab's item, those it links), then the
/// items its session `links` (linked by the user), each once; only those of a source the app
/// knows (`known`). What [`Margin::linked_items`] draws, and what a click on an item named
/// elsewhere shows there.
pub fn listed_in(first: &[Listed], links: &[SessionLink], known: impl Fn(&ItemKey) -> bool) -> Vec<ItemKey> {
    let mut listed: Vec<ItemKey> = Vec::new();
    let linked = links
        .iter()
        .filter(|link| link.state == LinkState::Linked)
        .map(|link| &link.item);
    for key in first.iter().map(|item| &item.key).chain(linked) {
        if known(key) && !listed.contains(key) {
            listed.push(key.clone());
        }
    }
    listed
}

impl Margin<'_> {
    /// The row of `key`: its mark, reference and title as known (`otherwise` when its title is
    /// not), and whether it is over. Chosen when it is shown, a click shows it. On hover and
    /// focus, it opens its item in a tab and in the browser (when it has a page on the web) and
    /// has its menu (⋯, the same as a right click).
    fn row(&self, key: &ItemKey, source: SourceIdentity, otherwise: SharedString, cx: &App) -> (LinkedItem, bool) {
        let known = self.live.item(key).map(|item| item.read(cx).clone());
        let (item_type, state, title) = match known {
            Some(item) => (item.item_type, item.state, item.title),
            None => (key.item_type(), ItemState::Unknown, otherwise),
        };
        let id: SharedString = format!("link-{key}").into();
        let reference: SharedString = self.engine.reference(key).into();
        let (choose, chosen) = (Rc::clone(self.choose), key.clone());
        let mut row = LinkedItem::new(
            ElementId::Name(id.clone()),
            ItemMark::new(item_type, state, source),
            reference.clone(),
            title,
        )
        .selected(self.chosen == Some(key))
        .on_click(move |_, window, cx| choose(&chosen, window, cx));
        // Its tab, one click away: the item shown under the list names itself only here.
        let (open, opened) = (Rc::clone(self.open), key.clone());
        row = row.hover_action(
            Button::icon(
                (ElementId::Name(id.clone()), "tab"),
                IconName::PanelRight,
                rust_i18n::t!("details.linked.tab", item = reference.as_str()).into_owned(),
            )
            .variant(ButtonVariant::Ghost)
            .size(ControlSize::Sm)
            .on_click(move |_, window, cx| open(&opened, window, cx)),
        );
        // Only a page on the web opens: never what another scheme would start.
        if let Some(url) = self.live.web_url(key) {
            row = row.hover_action(
                Button::icon(
                    (ElementId::Name(id.clone()), "browse"),
                    IconName::ExternalLink,
                    rust_i18n::t!("details.linked.browse", item = reference.as_str()).into_owned(),
                )
                .variant(ButtonVariant::Ghost)
                .size(ControlSize::Sm)
                .on_click(move |_, _, cx| cx.open_url(&url)),
            );
        }
        // The inbox's group, when it holds the item: one only linked is in none, as a view's.
        let (group, done) = self
            .live
            .place(key)
            .map_or((None, false), |(group, done)| (Some(group), done));
        let (engine, open, menu_key) = (Arc::clone(self.engine), Rc::clone(self.open), key.clone());
        let agent = self.live.agent_sorted();
        let url = self.live.web_url(key);
        let menu = Rc::new(move |window: &mut Window, cx: &mut App| {
            let (open, opened) = (Rc::clone(&open), menu_key.clone());
            ItemMenu::new(&engine, menu_key.clone(), move |window, cx| {
                open(&opened, window, cx);
            })
            .place(group, done, agent)
            .url(url.clone())
            .build(window, cx)
        });
        let more = Rc::clone(&menu);
        let row = row
            .hover_action(DropdownMenu::new(
                Button::icon(
                    (ElementId::Name(id), "more"),
                    IconName::Ellipsis,
                    rust_i18n::t!("details.linked.more", item = reference.as_str()).into_owned(),
                )
                .variant(ButtonVariant::Ghost)
                .size(ControlSize::Sm),
                move |window, cx| more(window, cx),
            ))
            .context_menu(move |window, cx| menu(window, cx));
        (row, over(state))
    }

    /// The list: `first` (the tab's item, those it links), then `session`'s linked items, those
    /// over folded under them; the items `session`'s turns offered, in a section of their own
    /// above it (each with Link and Dismiss: not links themselves, their buttons are what a
    /// click or a key does).
    pub fn linked_items(&self, first: &[Listed], session: Option<&Entity<SessionModel>>, cx: &App) -> Linked {
        let model = session.map(|session| session.read(cx));
        let links: &[SessionLink] = model.map_or(&[], |model| model.links());
        let listed = listed_in(first, links, |key| (self.source)(key).is_some());
        let (mut going, mut done): (Vec<LinkedItem>, Vec<LinkedItem>) = (Vec::new(), Vec::new());
        let mut in_sight = Vec::new();
        for key in &listed {
            let Some(source) = (self.source)(key) else {
                continue;
            };
            // One of `first` says how it relates; one only the session links, who found it.
            let of_first = first.iter().find(|item| &item.key == key);
            let said = match of_first {
                Some(_) => SharedString::default(),
                None => found_said(
                    links
                        .iter()
                        .find(|link| &link.item == key)
                        .map_or(LinkFound::User, |link| link.found),
                ),
            };
            let (row, is_over) = self.row(key, source, said, cx);
            let row = match of_first.and_then(|item| item.relation.as_ref()) {
                Some(relation) => row.relation(relation.clone()),
                None => row,
            };
            if !is_over {
                in_sight.push(key.clone());
            }
            if is_over { &mut done } else { &mut going }.push(row);
        }
        let mut offered = LinkedItems::new("linked-offered", text("session.link.offered"));
        let mut offered_keys: Vec<ItemKey> = Vec::new();
        for link in links {
            let Some(source) = (self.source)(&link.item) else {
                continue;
            };
            // Listed already (the tab's item links it): not offered again.
            if let (LinkState::Suggested, Some(model)) = (link.state, model)
                && !listed.contains(&link.item)
            {
                offered_keys.push(link.item.clone());
                offered = offered.item(self.offered(link, source, model.key()));
            }
        }
        let linked = going.into_iter().fold(
            LinkedItems::new("linked", text("details.linked")).empty(text("details.linked.none")),
            LinkedItems::item,
        );
        let linked = if done.is_empty() {
            linked
        } else {
            linked.done(text("details.linked.done"), done)
        };
        // Link all and Dismiss all once there are several: one has its own.
        let offered = match (offered_keys.len(), model) {
            (0, _) | (_, None) => None,
            (1, Some(_)) => Some(offered),
            (_, Some(model)) => Some(self.offer_actions(offered, offered_keys, model.key())),
        };
        Linked {
            offered,
            linked,
            listed,
            in_sight,
        }
    }

    /// In the offer's title: Link all and Dismiss all of `items` (several), each one write.
    fn offer_actions(&self, offered: LinkedItems, items: Vec<ItemKey>, session: SessionKey) -> LinkedItems {
        let count = items.len();
        let (to_link, to_dismiss) = (items.clone(), items);
        let (linking, dismissing) = (Arc::clone(self.engine), Arc::clone(self.engine));
        offered
            .action(
                Button::icon(
                    "linked-offered-link-all",
                    IconName::Link,
                    rust_i18n::t!("session.link.link_all", count = count).into_owned(),
                )
                .variant(ButtonVariant::Ghost)
                .size(ControlSize::Sm)
                .on_click(move |_, window, cx| {
                    run(linking.link_items(session, to_link.clone()), window, cx);
                }),
            )
            .action(
                Button::icon(
                    "linked-offered-dismiss-all",
                    IconName::Close,
                    rust_i18n::t!("session.link.dismiss_all", count = count).into_owned(),
                )
                .variant(ButtonVariant::Ghost)
                .size(ControlSize::Sm)
                .on_click(move |_, window, cx| {
                    run(dismissing.dismiss_links(session, to_dismiss.clone()), window, cx);
                }),
            )
    }

    /// An item `session`'s turns offered: Link and Dismiss.
    fn offered(&self, link: &SessionLink, source: SourceIdentity, session: SessionKey) -> LinkedItem {
        let name: SharedString = self.engine.reference(&link.item).into();
        let id = ElementId::Name(format!("link-{}", link.item).into());
        let (to_link, to_dismiss) = (link.item.clone(), link.item.clone());
        let (linking, dismissing) = (Arc::clone(self.engine), Arc::clone(self.engine));
        LinkedItem::new(
            id.clone(),
            ItemMark::new(link.item.item_type(), ItemState::Unknown, source),
            name.clone(),
            found_said(link.found),
        )
        .relation(text("session.link.suggested"))
        .action(
            Button::icon(
                (id.clone(), "link"),
                IconName::Link,
                rust_i18n::t!("session.link.link", item = name).into_owned(),
            )
            .variant(ButtonVariant::Ghost)
            .size(ControlSize::Sm)
            .on_click(move |_, window, cx| {
                run(linking.link_item(session, to_link.clone()), window, cx);
            }),
        )
        .action(
            Button::icon(
                (id, "dismiss"),
                IconName::Close,
                rust_i18n::t!("session.link.dismiss", item = name).into_owned(),
            )
            .variant(ButtonVariant::Ghost)
            .size(ControlSize::Sm)
            .on_click(move |_, window, cx| {
                run(dismissing.dismiss_link(session, to_dismiss.clone()), window, cx);
            }),
        )
    }
}
