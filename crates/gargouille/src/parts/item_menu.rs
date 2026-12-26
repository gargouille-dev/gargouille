//! The menu of an item, the same wherever it is named: an inbox row, a view's, a linked item in
//! a margin, a chip or a reference in a text. One place decides its entries, so their labels and
//! order never drift between surfaces.

mod active;

use std::rc::Rc;
use std::sync::Arc;

use gargouille_engine::Engine;
use gargouille_model::ItemKey;
use gargouille_model::agent::{LinkState, SessionKey};
use gargouille_ui::{IconName, Menu, MenuItem};
use gpui_kit::{App, ClipboardItem, SharedString, Window};

pub use self::active::ActiveConversation;
use crate::parts::tell::run;
use crate::state::{Group, move_to, moves};
use crate::text;

/// What a menu offers about linking an item to the session the user is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Linking {
    /// Not in a session, or the item is one the tab is about (its own item, or the item its
    /// session is about): nothing to link or unlink.
    None,
    /// In a session that does not link the item.
    Link(SessionKey),
    /// In a session that links it.
    Unlink(SessionKey),
}

/// One line of an item's menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Entry {
    /// Shows the item in the app.
    Open,
    /// Opens its address in the browser.
    Browse,
    /// Copies its address.
    CopyLink,
    /// Links it to the session the user is in.
    Link(SessionKey),
    /// Unlinks it from that session.
    Unlink(SessionKey),
    /// Moves it to an inbox group.
    MoveTo(Group),
    /// Marks it done (`false`), or not done (`true`: it is).
    Done(bool),
}

/// The entries of an item's menu, in order: Open, Open in the browser and Copy link (when it has
/// an address on the web), Link or Unlink (in a session), then, when the inbox holds it, the moves
/// to the other groups (`group`: where it is), and Mark done, or not done when `done` (a list's
/// item the inbox does not hold may be done too).
#[must_use]
pub fn entries(has_url: bool, linking: Linking, group: Option<Group>, done: bool) -> Vec<Entry> {
    let mut entries = vec![Entry::Open];
    if has_url {
        entries.extend([Entry::Browse, Entry::CopyLink]);
    }
    match linking {
        Linking::None => {}
        Linking::Link(session) => entries.push(Entry::Link(session)),
        Linking::Unlink(session) => entries.push(Entry::Unlink(session)),
    }
    if let Some(group) = group {
        for to in [Group::NeedsMe, Group::Later] {
            if moves(group, to, done) {
                entries.push(Entry::MoveTo(to));
            }
        }
    }
    entries.push(Entry::Done(done));
    entries
}

/// What can be done with `key`, wherever it is shown. Open does `open`; Open in the browser and
/// Copy link are about its [`url`](Self::url); Link and Unlink go through the engine for the
/// session the user is in; the moves and Mark done as the inbox's (only for an item it holds:
/// `place`). The result of each shows through the bridge; a failure is told.
pub struct ItemMenu {
    engine: Arc<Engine>,
    key: ItemKey,
    group: Option<Group>,
    done: bool,
    agent_sorted: bool,
    url: Option<SharedString>,
    open: Opener,
}

impl std::fmt::Debug for ItemMenu {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ItemMenu")
            .field("key", &self.key)
            .finish_non_exhaustive()
    }
}

/// What shows the item in the app.
type Opener = Rc<dyn Fn(&mut Window, &mut App)>;

impl ItemMenu {
    /// The menu of `key`; `open` shows it in the app.
    pub fn new(engine: &Arc<Engine>, key: ItemKey, open: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        Self {
            engine: Arc::clone(engine),
            key,
            group: None,
            done: false,
            agent_sorted: false,
            url: None,
            open: Rc::new(open),
        }
    }

    /// The inbox's group of the item (`None`: the inbox does not hold it, a list's item alone is
    /// in none, [#418](https://github.com/gargouille-dev/gargouille/issues/418)), whether it is marked
    /// done, and whether the inbox is sorted by the agent.
    #[must_use]
    pub fn place(mut self, group: Option<Group>, done: bool, agent_sorted: bool) -> Self {
        self.group = group;
        self.done = done;
        self.agent_sorted = agent_sorted;
        self
    }

    /// Its address on the web, when it has one: the link that names it where the menu is asked,
    /// else its page. Only what a click may open (`common::links`).
    #[must_use]
    pub fn url(mut self, url: Option<SharedString>) -> Self {
        self.url = url;
        self
    }

    /// The menu, as it is now: linking depends on the session the user is in, in `window`.
    #[must_use]
    pub fn build(self, window: &Window, cx: &App) -> Menu {
        let linking = match ActiveConversation::now(window, cx) {
            None => Linking::None,
            Some(active) if active.own.contains(&self.key) => Linking::None,
            Some(ActiveConversation {
                key: session, model, ..
            }) => {
                let linked = model
                    .read(cx)
                    .links()
                    .iter()
                    .any(|link| link.item == self.key && link.state == LinkState::Linked);
                if linked {
                    Linking::Unlink(session)
                } else {
                    Linking::Link(session)
                }
            }
        };
        let wanted = entries(self.url.is_some(), linking, self.group, self.done);
        let mut menu = Menu::new();
        let mut inbox = false;
        for entry in wanted {
            // A line between the item's own actions and the inbox's.
            if matches!(entry, Entry::MoveTo(_) | Entry::Done(_)) && !inbox {
                menu = menu.separator();
                inbox = true;
            }
            menu = menu.item(self.line(entry));
        }
        menu
    }

    fn line(&self, entry: Entry) -> MenuItem {
        let (engine, key) = (Arc::clone(&self.engine), self.key.clone());
        match entry {
            Entry::Open => {
                let open = Rc::clone(&self.open);
                MenuItem::new(text("inbox.open"))
                    .icon(IconName::PanelRight)
                    .on_click(move |_, window, cx| open(window, cx))
            }
            Entry::Browse => browse(self.url.clone().unwrap_or_default()),
            Entry::CopyLink => copy_link(self.url.clone().unwrap_or_default()),
            Entry::Link(session) => MenuItem::new(text("item.link_to_session"))
                .icon(IconName::Link)
                .on_click(move |_, window, cx| run(engine.link_item(session, key.clone()), window, cx)),
            Entry::Unlink(session) => MenuItem::new(text("item.unlink_from_session"))
                .icon(IconName::Link)
                .on_click(move |_, window, cx| run(engine.dismiss_link(session, key.clone()), window, cx)),
            Entry::MoveTo(to) => {
                let done = self.done;
                MenuItem::new(to.move_label(self.agent_sorted))
                    .icon(if to == Group::NeedsMe {
                        IconName::Bell
                    } else {
                        IconName::Clock
                    })
                    .on_click(move |_, window, cx| run(move_to(&engine, key.clone(), to, done), window, cx))
            }
            Entry::Done(done) => MenuItem::new(text(if done { "inbox.not_done" } else { "inbox.done" }))
                .icon(IconName::Check)
                .on_click(move |_, window, cx| {
                    run(move_to(&engine, key.clone(), Group::Done, done), window, cx);
                }),
        }
    }
}

/// Opens `url` in the browser: one entry for every menu that does, an item's header's too.
pub(crate) fn browse(url: SharedString) -> MenuItem {
    MenuItem::new(text("item.open"))
        .icon(IconName::ExternalLink)
        .on_click(move |_, _, cx| cx.open_url(&url))
}

/// Copies `url` as it is, as [`browse`] opens it.
pub(crate) fn copy_link(url: SharedString) -> MenuItem {
    MenuItem::new(text("item.copy_link"))
        .icon(IconName::Copy)
        .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(url.to_string())))
}

#[cfg(test)]
mod tests {
    use super::*;

    const HERE: SessionKey = SessionKey(7);

    #[test]
    fn an_item_held_by_no_inbox_nor_session_can_only_be_opened_and_marked_done() {
        assert_eq!(
            entries(false, Linking::None, None, false),
            [Entry::Open, Entry::Done(false)]
        );
    }

    #[test]
    fn open_in_the_browser_and_copy_link_need_an_address_on_the_web() {
        assert_eq!(
            entries(true, Linking::None, None, false),
            [Entry::Open, Entry::Browse, Entry::CopyLink, Entry::Done(false)]
        );
    }

    #[test]
    fn in_a_session_an_item_is_linked_or_unlinked() {
        assert!(entries(false, Linking::Link(HERE), None, false).contains(&Entry::Link(HERE)));
        let unlinked = entries(false, Linking::Unlink(HERE), None, false);
        assert!(unlinked.contains(&Entry::Unlink(HERE)));
        assert!(!unlinked.contains(&Entry::Link(HERE)));
    }

    #[test]
    fn the_inbox_moves_come_after_linking_and_only_to_other_groups() {
        assert_eq!(
            entries(true, Linking::Link(HERE), Some(Group::NeedsMe), false),
            [
                Entry::Open,
                Entry::Browse,
                Entry::CopyLink,
                Entry::Link(HERE),
                Entry::MoveTo(Group::Later),
                Entry::Done(false)
            ]
        );
    }

    #[test]
    fn an_item_marked_done_that_the_inbox_does_not_hold_can_be_marked_not_done() {
        assert_eq!(
            entries(false, Linking::None, None, true),
            [Entry::Open, Entry::Done(true)]
        );
    }
}
