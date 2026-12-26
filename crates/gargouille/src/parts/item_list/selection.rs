//! Several items chosen at once in a list, the inbox's or a view's
//! ([`GroupedList::multi_select`](gargouille_ui::GroupedList::multi_select)): what to do with
//! them all, from the bar floating over the list's foot while two or more are chosen, or from the
//! menu of one of them. Start a session with them ([`StartWith`]), move them to one of the inbox's
//! groups (only those the inbox holds: a view's list is no place for them), mark them done.
//!
//! The list's owner keeps the choice ([`Choice`]), by row key: a filter hiding some of them keeps
//! them chosen (the bar says how many are hidden), only an item gone from the list drops out.

use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;

use gargouille_engine::Engine;
use gargouille_model::ItemKey;
use gargouille_ui::tokens::ControlSize;
use gargouille_ui::{Button, ButtonVariant, DropdownMenu, IconName, Menu, MenuItem, SelectionBar};
use gpui_kit::{App, SharedString, Window};

use crate::parts::tell::run;
use crate::state::{Group, move_to, moves};
use crate::text;

/// The user asked to start one session with these items, chosen together, in their list's order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartWith(pub Vec<ItemKey>);

/// An item chosen: where the inbox holds it (`None`: it does not, an item of a view's list only),
/// and whether it is marked done.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ChosenItem {
    pub(crate) key: ItemKey,
    pub(crate) group: Option<Group>,
    pub(crate) done: bool,
}

type Handler = Rc<dyn Fn(&mut Window, &mut App)>;

/// The rows chosen together in a list, by row key (an item key's text, or a view's group and
/// item: [`item_of`]), its owner's: what it gives the list (those shown), what is known of their
/// items, how many a filter hides. Resolved when the rows or the choice change, never in
/// `render`.
#[derive(Debug, Default)]
pub(crate) struct Choice {
    /// Every row key chosen, in the list's order, filtered or not.
    keys: Vec<SharedString>,
    /// Those the list shows, in its order: what it is given.
    shown: Rc<[SharedString]>,
    /// All of them, to tell a row chosen.
    set: HashSet<SharedString>,
    /// Their items, each once, in order.
    items: Vec<ChosenItem>,
    /// How many are hidden by a filter.
    hidden: usize,
}

/// The item of row key `key`: an item key's text, after a view's group (`group\u{1f}item`).
pub(crate) fn item_of(key: &str) -> Option<ItemKey> {
    key.rsplit('\u{1f}').next()?.parse().ok()
}

impl Choice {
    /// The rows chosen that the list shows, by key: what it is given.
    pub(crate) fn shown(&self) -> Rc<[SharedString]> {
        Rc::clone(&self.shown)
    }

    /// The items of the rows chosen, to resolve them by.
    pub(crate) fn wanted(&self) -> HashSet<ItemKey> {
        self.keys.iter().filter_map(|key| item_of(key)).collect()
    }

    /// Whether row `key` is chosen.
    pub(crate) fn contains(&self, key: &str) -> bool {
        self.set.contains(key)
    }

    /// The items chosen, each once, in order.
    pub(crate) fn items(&self) -> &[ChosenItem] {
        &self.items
    }

    /// What the list says is chosen among the rows it shows (`shown`): those it hides stay; none
    /// clears them all (Escape, ×, a plain click). Whether that changed anything; then
    /// [`Choice::resolve`] puts them in order.
    pub(crate) fn set(&mut self, shown: &[SharedString]) -> bool {
        let keys: Vec<SharedString> = if shown.is_empty() {
            Vec::new()
        } else {
            let listed: HashSet<&SharedString> = self.shown.iter().collect();
            let hidden = self
                .keys
                .iter()
                .filter(|key| !listed.contains(key) && !shown.contains(key));
            shown.iter().chain(hidden).cloned().collect()
        };
        let changed = keys != self.keys;
        self.set = keys.iter().cloned().collect();
        self.keys = keys;
        changed
    }

    /// Resolves the keys against the rows: `known` tells, given a chosen row's key and item, what
    /// is known of the item and the row's place in the whole list, filtered or not (`None`: gone,
    /// it drops out); `listed`
    /// whether the list shows the row now. The keys and items are put in the list's order.
    pub(crate) fn resolve(
        &mut self,
        known: impl Fn(&SharedString, &ItemKey) -> Option<(usize, ChosenItem)>,
        listed: impl Fn(&SharedString) -> bool,
    ) {
        let mut kept: Vec<(usize, SharedString, ChosenItem)> = self
            .keys
            .drain(..)
            .filter_map(|key| {
                let (at, item) = item_of(&key).and_then(|item| known(&key, &item))?;
                Some((at, key, item))
            })
            .collect();
        kept.sort_by_key(|(at, _, _)| *at);
        let mut items: Vec<ChosenItem> = Vec::with_capacity(kept.len());
        let (mut shown, mut hidden) = (Vec::new(), 0);
        for (_, key, item) in kept {
            if listed(&key) {
                shown.push(key.clone());
            } else {
                hidden += 1;
            }
            if !items.iter().any(|known| known.key == item.key) {
                items.push(item);
            }
            self.keys.push(key);
        }
        self.hidden = hidden;
        self.shown = shown.into();
        self.set = self.keys.iter().cloned().collect();
        self.items = items;
    }

    /// "3 selected", and how many a filter hides.
    pub(crate) fn said(&self) -> SharedString {
        let count = self.items.len();
        if self.hidden == 0 {
            rust_i18n::t!("selection.count", count = count).into_owned().into()
        } else {
            rust_i18n::t!("selection.count_hidden", count = count, hidden = self.hidden)
                .into_owned()
                .into()
        }
    }
}

/// What can be done with the items chosen in a list, from its bar or a chosen row's menu.
#[derive(Clone)]
pub(crate) struct Selection {
    engine: Arc<Engine>,
    items: Rc<[ChosenItem]>,
    /// How many are chosen, as the bar says it.
    said: SharedString,
    /// The inbox is sorted by the agent: its groups are named so.
    agent: bool,
    /// What ends the selection: clearing it, once its items moved or were marked done.
    clear: Handler,
    /// What starting a session with them does.
    start: Handler,
}

impl std::fmt::Debug for Selection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Selection")
            .field("items", &self.items)
            .finish_non_exhaustive()
    }
}

/// Where Move to… moves items, and the icon each move shows in a row's menu.
const MOVES: [(Group, IconName); 2] = [(Group::NeedsMe, IconName::Bell), (Group::Later, IconName::Clock)];

impl Selection {
    /// What `choice` holds, while two or more items are; the inbox's groups named as it is sorted
    /// (by the agent: `agent`). `clear` clears the selection, `start` starts a session with them
    /// ([`StartWith`]).
    pub(crate) fn of(
        engine: &Arc<Engine>,
        choice: &Choice,
        agent: bool,
        clear: impl Fn(&mut Window, &mut App) + 'static,
        start: impl Fn(&[ItemKey], &mut Window, &mut App) + 'static,
    ) -> Option<Self> {
        if choice.items().len() < 2 {
            return None;
        }
        let keys: Vec<ItemKey> = choice.items().iter().map(|item| item.key.clone()).collect();
        Some(Self {
            engine: Arc::clone(engine),
            items: choice.items().to_vec().into(),
            said: choice.said(),
            agent,
            clear: Rc::new(clear),
            start: Rc::new(move |window: &mut Window, cx: &mut App| start(&keys, window, cx)),
        })
    }

    /// How many are chosen.
    fn count(&self) -> usize {
        self.items.len()
    }

    /// Whether moving them to `to` changes one of them: one the inbox holds is elsewhere.
    fn moves_any(&self, to: Group) -> bool {
        self.items
            .iter()
            .any(|item| item.group.is_some_and(|group| moves(group, to, item.done)))
    }

    /// Whether one of them is not done yet.
    fn any_not_done(&self) -> bool {
        self.items.iter().any(|item| !item.done)
    }

    /// Moves those the inbox holds to `to`, out of done, through the engine; the selection ends.
    fn move_all(&self, to: Group, window: &mut Window, cx: &mut App) {
        for item in self.items.iter() {
            if item.group.is_some_and(|group| moves(group, to, item.done)) {
                run(move_to(&self.engine, item.key.clone(), to, item.done), window, cx);
            }
        }
        (self.clear)(window, cx);
    }

    /// Marks done those not done yet; the selection ends.
    fn mark_done(&self, window: &mut Window, cx: &mut App) {
        for item in self.items.iter().filter(|item| !item.done) {
            run(move_to(&self.engine, item.key.clone(), Group::Done, false), window, cx);
        }
        (self.clear)(window, cx);
    }

    /// What a row shortcut does to them all: moves them to `to`, or (Done) marks them done.
    pub(crate) fn apply(&self, to: Group, window: &mut Window, cx: &mut App) {
        match to {
            Group::Done => self.mark_done(window, cx),
            Group::NeedsMe | Group::Later | Group::Dismissed => self.move_all(to, window, cx),
        }
    }

    /// "Start a session with 3 items".
    fn start_label(&self) -> SharedString {
        rust_i18n::t!("selection.start", count = self.count())
            .into_owned()
            .into()
    }

    /// The bar over the list's foot, its ids under `id`: how many are chosen, the × clearing them;
    /// Move to… (the inbox's groups), Done, and Start a session with them, the primary, last.
    pub(crate) fn bar(&self, id: &str) -> SelectionBar {
        let count = self.said.clone();
        let clear = Rc::clone(&self.clear);
        let moving = self.clone();
        let move_menu = move |_: &mut Window, _: &mut App| {
            MOVES.iter().fold(Menu::new(), |menu, &(to, icon)| {
                let selection = moving.clone();
                menu.item(
                    MenuItem::new(text(to.label_key(selection.agent)))
                        .icon(icon)
                        .disabled(!selection.moves_any(to))
                        .on_click(move |_, window, cx| selection.move_all(to, window, cx)),
                )
            })
        };
        let (done, start) = (self.clone(), Rc::clone(&self.start));
        SelectionBar::new(SharedString::from(id.to_owned()), count)
            .on_clear(text("selection.clear"), move |_, window, cx| clear(window, cx))
            .action(DropdownMenu::new(
                Button::new(SharedString::from(format!("{id}-move")), text("selection.move")).size(ControlSize::Md),
                move_menu,
            ))
            .action(
                Button::new(SharedString::from(format!("{id}-done")), text("selection.done"))
                    .leading_icon(IconName::CircleCheck)
                    .size(ControlSize::Md)
                    .disabled(!self.any_not_done())
                    .on_click(move |_, window, cx| done.mark_done(window, cx)),
            )
            .primary(
                Button::new(SharedString::from(format!("{id}-start")), self.start_label())
                    .leading_icon(IconName::MessageSquarePlus)
                    .variant(ButtonVariant::Primary)
                    .size(ControlSize::Md)
                    .on_click(move |_, window, cx| start(window, cx)),
            )
    }

    /// The menu of a chosen row: what the bar offers, for them all.
    pub(crate) fn menu(&self) -> Menu {
        let start = Rc::clone(&self.start);
        let mut menu = Menu::new()
            .item(
                MenuItem::new(self.start_label())
                    .icon(IconName::MessageSquarePlus)
                    .on_click(move |_, window, cx| start(window, cx)),
            )
            .separator();
        for (to, icon) in MOVES {
            if self.moves_any(to) {
                let selection = self.clone();
                menu = menu.item(
                    MenuItem::new(to.move_label(self.agent))
                        .icon(icon)
                        .on_click(move |_, window, cx| selection.move_all(to, window, cx)),
                );
            }
        }
        let done = self.clone();
        menu.item(
            MenuItem::new(text("inbox.done"))
                .icon(IconName::Check)
                .disabled(!self.any_not_done())
                .on_click(move |_, window, cx| done.mark_done(window, cx)),
        )
    }
}
