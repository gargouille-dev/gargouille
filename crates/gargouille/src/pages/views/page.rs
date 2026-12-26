//! A view's page, in its tab: the filter field over what the view keeps, as a list in groups
//! (at reading width) or as a board in the board feed's columns (wide), and the selected item
//! previewed in the margin: its head ("Start a session", "Open", × closing the preview), then
//! its description and details. In the list, several rows are chosen at once as in the inbox:
//! a bar over its foot starts one session with them ([`StartWith`]), moves those the inbox holds,
//! marks them done.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use gargouille_engine::{Engine, GroupBy, InboxRow, Search, ViewId, ViewInfo};
use gargouille_model::{Care, ItemKey, ItemState, SourceIdentity};
use gargouille_ui::theme::ActiveColors as _;
use gargouille_ui::tokens::{ControlSize, Radius, Space, Width};
use gargouille_ui::{
    Button, ButtonVariant, Card, Empty, GroupedList, IconName, Input, InputEvent, InputState, Item, ItemIcon, ItemMark,
    ItemRow, ItemVariant, Label, LabelTag, ListBox, ListGroup,
};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Div, ElementId, Entity, EventEmitter, FocusHandle, FontWeight, SharedString,
    Subscription, TestSupportExt as _, Window, div,
};

use crate::parts::item::ItemPanel;
use crate::parts::item_list::{Choice, ChosenItem, Selection, StartWith, with_facts};
use crate::parts::item_menu::ItemMenu;
use crate::state::{Bridge, ViewItem, ViewModel};
use crate::text;

/// What a click on an item's "Open" or "Start a session" does.
pub type ItemHandler = Rc<dyn Fn(&ItemKey, &mut Window, &mut App)>;

/// How many rows of a group, or cards of a column, are drawn at first, and how many more each
/// "more" draws.
const PAGE: usize = 100;

/// How many cards of a column are drawn at first.
const CARDS: usize = 10;

/// A group of a list, or a column of a board: its title, the items in it.
#[derive(Debug, Clone)]
pub(super) struct Part {
    /// Names it in ids, and keeps whether it is folded and how much of it is drawn.
    pub(super) key: SharedString,
    pub(super) title: SharedString,
    /// The items in it, as indices into the view's items.
    pub(super) members: Vec<usize>,
    /// Its rows' keys in the list's choice, by member ([`row_key`]).
    pub(super) row_keys: Rc<[SharedString]>,
    /// Its items are drawn quieter: drafts.
    muted: bool,
    /// A board's cards with no column.
    unplaced: bool,
}

/// The selected item, previewed in the margin: its head on top, its description and details
/// under it.
struct Preview {
    key: ItemKey,
    head: Entity<ItemPanel>,
    body: Entity<ItemPanel>,
}

/// A view's page.
pub struct ViewPage {
    bridge: Entity<Bridge>,
    engine: Arc<Engine>,
    model: Entity<ViewModel>,
    /// The sources' marks, by kind.
    sources: Vec<SourceIdentity>,
    /// A board feed's view: drawn in columns, unless shown as a list.
    board: bool,
    /// How a list of it is grouped (a board's list: by its columns).
    group_by: Option<GroupBy>,
    /// A view of the user's whose feeds were all removed: it keeps nothing, and says why.
    feeds_gone: bool,
    /// What the view is called: a board's name, in its cards' details.
    name: SharedString,
    /// A board's view shown as a list, its columns as groups.
    as_list: bool,
    filter: Entity<InputState>,
    /// What the filter field says, parsed as the inbox's search is.
    search: Search,
    /// The groups (or columns) as drawn: computed when the items or the filter change, never in
    /// `render`.
    parts: Vec<Part>,
    /// How many items show through the filter.
    shown: usize,
    /// The groups folded, by key.
    folded: HashMap<SharedString, bool>,
    /// How many items of each group or column are drawn, by whether it is a board's column and
    /// by key: a board and its list each draw their own page.
    drawn: HashMap<(bool, SharedString), usize>,
    /// The list's focus; each column's, by key.
    focus: FocusHandle,
    columns: HashMap<SharedString, FocusHandle>,
    selected: Option<Preview>,
    /// Where the selected item was chosen in the list (its group's key, its row): an item in
    /// several groups (by label) is selected there only.
    chosen_at: Option<(SharedString, usize)>,
    /// The list's rows chosen together, by key ([`row_key`]: an item in several groups is
    /// chosen in one): resolved when the items, the filter, the inbox or the choice change.
    choice: Choice,
    /// What can be done with them, while two or more items are: built with the choice.
    selection: Option<Selection>,
    on_open: ItemHandler,
    on_start: ItemHandler,
    _subscriptions: [Subscription; 4],
}

impl std::fmt::Debug for ViewPage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ViewPage")
            .field("board", &self.board)
            .field("as_list", &self.as_list)
            .field("shown", &self.shown)
            .field("selected", &self.selected.as_ref().map(|preview| &preview.key))
            .finish_non_exhaustive()
    }
}

impl EventEmitter<StartWith> for ViewPage {}

/// The key of item `item`'s row in group `part` of the list: what its choice holds, the same
/// from one frame to the next as long as it stays in that group.
fn row_key(part: &str, item: &ItemKey) -> SharedString {
    format!("{part}\u{1f}{item}").into()
}

impl ViewPage {
    /// The page of view `info`, read from `bridge`; its preview's "Open" does `on_open`, its
    /// "Start a session" `on_start`.
    pub fn new(
        bridge: Entity<Bridge>,
        info: &ViewInfo,
        sources: Vec<SourceIdentity>,
        on_open: ItemHandler,
        on_start: ItemHandler,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let model = bridge.update(cx, |bridge, cx| bridge.open_view(info.id.clone(), cx));
        let engine = Arc::clone(bridge.read(cx).engine());
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder(text("views.filter")));
        let list = bridge.read(cx).views().clone();
        let subscriptions = [
            // A view of the user's edited: its name, grouping and display follow.
            cx.observe(&list, |page, list, cx| {
                let id = page.id(cx);
                if let Some(info) = list.read(cx).get(&id).cloned() {
                    page.follow(&info, cx);
                }
            }),
            // Where the inbox holds the items chosen, and whether they are done, as it says.
            cx.observe(&bridge.read(cx).inbox().clone(), |page, _, cx| page.rechoose(cx)),
            cx.observe(&model, |page, _, cx| {
                page.regroup(cx);
                page.refresh_facts(cx);
                cx.notify();
            }),
            cx.subscribe(&filter, |page, filter, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    page.search = Search::parse(&filter.read(cx).value());
                    page.regroup(cx);
                    cx.notify();
                }
            }),
        ];
        let mut page = Self {
            bridge,
            engine,
            model,
            sources,
            board: super::is_board(info),
            group_by: super::group_by(info),
            feeds_gone: super::feeds_gone(info),
            name: super::name(info),
            as_list: false,
            filter,
            search: Search::default(),
            parts: Vec::new(),
            shown: 0,
            folded: HashMap::new(),
            drawn: HashMap::new(),
            focus: cx.focus_handle(),
            columns: HashMap::new(),
            selected: None,
            chosen_at: None,
            choice: Choice::default(),
            selection: None,
            on_open,
            on_start,
            _subscriptions: subscriptions,
        };
        page.regroup(cx);
        page
    }

    /// Follows what view `info` is now: its name, grouping and display.
    fn follow(&mut self, info: &ViewInfo, cx: &mut Context<Self>) {
        let (board, group_by, name) = (super::is_board(info), super::group_by(info), super::name(info));
        let feeds_gone = super::feeds_gone(info);
        if (self.board, self.group_by, &self.name, self.feeds_gone) != (board, group_by, &name, feeds_gone) {
            self.board = board;
            self.feeds_gone = feeds_gone;
            self.group_by = group_by;
            self.name = name;
            self.regroup(cx);
            cx.notify();
        }
    }

    /// Which view it shows.
    #[must_use]
    pub fn id(&self, cx: &App) -> ViewId {
        self.model.read(cx).id().clone()
    }

    /// Whether it is drawn as a board: wide, in columns.
    #[must_use]
    pub fn shows_board(&self) -> bool {
        self.board && !self.as_list
    }

    /// Whether it is a board feed's view, which can be shown as a list.
    #[must_use]
    pub fn is_board(&self) -> bool {
        self.board
    }

    /// Shows a board's view as a list (`as_list`), or as its board.
    pub fn show_as_list(&mut self, as_list: bool, cx: &mut Context<Self>) {
        if self.board && self.as_list != as_list {
            self.as_list = as_list;
            self.regroup(cx);
            cx.notify();
        }
    }

    /// The selected item's preview, for the margin: its head, then its description and details.
    #[must_use]
    pub fn preview(&self) -> Option<(&ItemKey, &Entity<ItemPanel>, &Entity<ItemPanel>)> {
        self.selected
            .as_ref()
            .map(|preview| (&preview.key, &preview.head, &preview.body))
    }

    /// The item selected, if one is.
    #[must_use]
    pub fn selected(&self) -> Option<&ItemKey> {
        self.selected.as_ref().map(|preview| &preview.key)
    }

    /// Whether `item` shows through the filter: it matches the search typed (free text in its
    /// title, reference or labels; qualifiers such as `author:` or `is:draft`).
    fn passes(&self, item: &ViewItem) -> bool {
        self.search.is_empty() || self.search.matches(&item.facts, &item.row.reference)
    }

    /// Puts the items that show through the filter in their groups, or their columns.
    fn regroup(&mut self, cx: &mut Context<Self>) {
        let model = self.model.read(cx);
        let items = model.items();
        let passing: Vec<usize> = (0..items.len()).filter(|&at| self.passes(&items[at])).collect();
        self.shown = passing.len();
        let parts = self.parts_of(&passing, cx);
        if self.shows_board() {
            for part in &parts {
                if !self.columns.contains_key(&part.key) {
                    self.columns.insert(part.key.clone(), cx.focus_handle());
                }
            }
        }
        let items = self.model.read(cx).items();
        self.parts = parts
            .into_iter()
            .map(|part| Part {
                row_keys: part
                    .members
                    .iter()
                    .filter_map(|&at| items.get(at).map(|item| row_key(&part.key, &item.row.key)))
                    .collect(),
                ..part
            })
            .collect();
        self.rechoose(cx);
    }

    /// The groups (or columns) of the view's items at `members`, as drawn.
    fn parts_of(&self, members: &[usize], cx: &App) -> Vec<Part> {
        let model = self.model.read(cx);
        let items = model.items();
        match self.group_by {
            Some(by) if !self.board => {
                let rows: Vec<&InboxRow> = items.iter().map(|item| &item.facts).collect();
                grouped(by, *model.id() == ViewId::ReviewRequests, &rows, members)
            }
            _ => columns(items, members),
        }
    }

    /// The items whose rows are chosen together, in the list's order, each once (those the
    /// filter hides after the others).
    #[must_use]
    pub fn chosen(&self, _: &App) -> Vec<ItemKey> {
        self.choice.items().iter().map(|item| item.key.clone()).collect()
    }

    /// Chooses the rows `keys` among those shown, as the list says: those the filter hides stay
    /// chosen; none clears them all.
    fn set_chosen(&mut self, keys: &[SharedString], cx: &mut Context<Self>) {
        if self.choice.set(keys) {
            self.rechoose(cx);
            cx.notify();
        }
    }

    /// Chooses none: the selection ends.
    pub fn clear_chosen(&mut self, cx: &mut Context<Self>) {
        self.set_chosen(&[], cx);
    }

    /// Resolves the choice against the view's items (an item gone drops out; one the filter
    /// hides stays), where the inbox holds them, and builds what can be done with it.
    fn rechoose(&mut self, cx: &mut Context<Self>) {
        let wanted = self.choice.wanted();
        let (model, live) = (self.model.read(cx), self.bridge.read(cx).live());
        // Each row's place in the list, filtered or not.
        let all: Vec<usize> = (0..model.items().len()).collect();
        let order: HashMap<SharedString, usize> = if self.search.is_empty() || wanted.is_empty() {
            HashMap::new()
        } else {
            self.parts_of(&all, cx)
                .iter()
                .flat_map(|part| {
                    part.members
                        .iter()
                        .filter_map(|&at| model.items().get(at))
                        .filter(|item| wanted.contains(&item.row.key))
                        .map(|item| row_key(&part.key, &item.row.key))
                })
                .enumerate()
                .map(|(at, key)| (key, at))
                .collect()
        };
        let shown_order: HashMap<&SharedString, usize> = self
            .parts
            .iter()
            .flat_map(|part| part.row_keys.iter())
            .enumerate()
            .map(|(at, key)| (key, at))
            .collect();
        let known: HashMap<ItemKey, ChosenItem> = model
            .items()
            .iter()
            .filter(|item| wanted.contains(&item.row.key))
            .map(|item| {
                let key = item.row.key.clone();
                let chosen = ChosenItem {
                    key: key.clone(),
                    group: live.place(&key).map(|(group, _)| group),
                    done: item.row.done,
                };
                (key, chosen)
            })
            .collect();
        let place = |row: &SharedString| order.get(row).or_else(|| shown_order.get(row)).copied();
        let shown: HashSet<SharedString> = self
            .parts
            .iter()
            .flat_map(|part| part.row_keys.iter())
            .filter(|key| self.choice.contains(key))
            .cloned()
            .collect();
        let agent = self.bridge.read(cx).inbox().read(cx).agent_sorted();
        self.choice.resolve(
            |row, item| Some((place(row).unwrap_or(usize::MAX), known.get(item)?.clone())),
            |key| shown.contains(key),
        );
        let (clearing, starting) = (cx.entity().downgrade(), cx.entity().downgrade());
        self.selection = Selection::of(
            &self.engine,
            &self.choice,
            agent,
            move |_, cx| {
                let _ = clearing.update(cx, |page, cx| page.clear_chosen(cx));
            },
            move |items, _, cx| {
                let items = items.to_vec();
                let _ = starting.update(cx, |page, cx| page.begin_start(items, cx));
            },
        );
    }

    /// The user asked to start a session with `items`: its draft opens ([`StartWith`]), the
    /// selection ends.
    fn begin_start(&mut self, items: Vec<ItemKey>, cx: &mut Context<Self>) {
        self.clear_chosen(cx);
        cx.emit(StartWith(items));
        cx.notify();
    }

    /// Selects `key`: it is previewed in the margin.
    pub fn select(&mut self, key: ItemKey, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected().is_some_and(|selected| selected == &key) {
            return;
        }
        let facts = self.facts(&key, cx);
        let model = self.bridge.update(cx, |bridge, cx| bridge.open(key.clone(), cx));
        let source = self.source_of(&key);
        let (open, start) = (Rc::clone(&self.on_open), Rc::clone(&self.on_start));
        let close = cx.entity().downgrade();
        let head = {
            let (bridge, model) = (self.bridge.clone(), model.clone());
            let (open, start) = (Rc::clone(&open), Rc::clone(&start));
            cx.new(|cx| {
                ItemPanel::new(bridge, model, source, window, cx)
                    .on_start_session(move |key, window, cx| start(key, window, cx))
                    .on_reference(move |key, window, cx| open(key, window, cx))
                    .preview_head(move |_, cx| {
                        let _ = close.update(cx, |page, cx| page.close_preview(cx));
                    })
            })
        };
        let body = {
            let bridge = self.bridge.clone();
            cx.new(|cx| ItemPanel::new(bridge, model, source, window, cx).preview_body(facts))
        };
        self.selected = Some(Preview { key, head, body });
        cx.notify();
    }

    /// The preview says what the view knows of its item now: its column moves with its card.
    fn refresh_facts(&mut self, cx: &mut Context<Self>) {
        let Some(preview) = &self.selected else { return };
        let facts = self.facts(&preview.key, cx);
        preview.body.update(cx, |body, cx| body.set_view_facts(facts, cx));
    }

    /// Closes the preview: nothing is selected.
    pub fn close_preview(&mut self, cx: &mut Context<Self>) {
        if self.selected.take().is_some() {
            cx.notify();
        }
    }

    /// What the view knows of `key`, for its preview's details: why it is there, its column.
    fn facts(&self, key: &ItemKey, cx: &App) -> Vec<(SharedString, SharedString)> {
        let model = self.model.read(cx);
        let Some(item) = model.items().iter().find(|item| &item.row.key == key) else {
            return Vec::new();
        };
        let mut facts = Vec::new();
        if let Some(why) = item.why {
            facts.push((text("views.fact.why"), text(&format!("views.reason.{why}"))));
        }
        if let Some(card) = &item.card {
            let column = card
                .status
                .clone()
                .map_or_else(|| text("views.board.no_status"), Into::into);
            facts.push((text("views.fact.column"), column));
            facts.push((text("views.fact.board"), self.name.clone()));
        }
        facts
    }

    fn source_of(&self, key: &ItemKey) -> Option<SourceIdentity> {
        self.sources.iter().find(|source| source.id == key.kind()).copied()
    }

    /// Opens or folds the group `key`.
    fn set_open(&mut self, key: &SharedString, open: bool, cx: &mut Context<Self>) {
        self.folded.insert(key.clone(), !open);
        cx.notify();
    }

    /// Draws more of the group or column `key`.
    fn show_more(&mut self, key: &SharedString, more: usize, cx: &mut Context<Self>) {
        let first = if self.shows_board() { CARDS } else { PAGE };
        *self.drawn.entry((self.shows_board(), key.clone())).or_insert(first) += more;
        cx.notify();
    }

    /// How many of part `key`'s items are drawn.
    fn drawn(&self, key: &SharedString) -> usize {
        let first = if self.shows_board() { CARDS } else { PAGE };
        self.drawn
            .get(&(self.shows_board(), key.clone()))
            .copied()
            .unwrap_or(first)
    }

    /// The item at `index` of the view's items.
    fn key_at(&self, index: usize, cx: &App) -> Option<ItemKey> {
        self.model.read(cx).items().get(index).map(|item| item.row.key.clone())
    }

    /// The filter field, as wide as what it narrows: how many items show at its end.
    fn render_filter(&self) -> Input {
        Input::new("view-filter-input", &self.filter, text("views.filter"))
            .leading_icon(IconName::Search)
            .trailing(Label::secondary(self.shown.to_string()).id("view-filter-count"))
    }

    fn mark(&self, item: &ViewItem) -> AnyElement {
        match self.source_of(&item.row.key) {
            Some(source) => ItemMark::new(item.row.item_type, item.row.state, source).into_any_element(),
            None => ItemIcon::new(item.row.item_type, item.row.state).into_any_element(),
        }
    }

    /// `item`'s row at `place`; `chosen`, what can be done with the rows chosen when it is one of
    /// them: its menu acts on them all.
    fn render_row(
        &self,
        item: &ViewItem,
        (muted, keyboard, selected): (bool, bool, bool),
        place: (SharedString, usize),
        chosen: Option<Selection>,
        cx: &mut Context<Self>,
    ) -> ItemRow {
        let key = item.row.key.clone();
        let id = format!("view-row-{key}");
        let source = self.source_of(&key);
        let agent = self.bridge.read(cx).inbox().read(cx).agent_sorted();
        let (engine, done, menu_key) = (Arc::clone(&self.engine), item.row.done, key.clone());
        let live = Rc::clone(self.bridge.read(cx).live());
        let on_open = Rc::clone(&self.on_open);
        with_facts(
            ItemRow::new(
                ElementId::Name(id.clone().into()),
                item.row.item_type,
                item.row.state,
                item.row.title.clone(),
            ),
            &item.row,
            &id,
        )
        .when_some(source, ItemRow::source)
        .selected(selected)
        .highlighted(selected && keyboard)
        .muted(muted || item.row.done)
        .on_click(cx.listener(move |page, _, window, cx| {
            page.chosen_at = Some(place.clone());
            page.select(key.clone(), window, cx);
            cx.notify();
        }))
        .context_menu(move |window, cx| {
            if let Some(chosen) = &chosen {
                return chosen.menu();
            }
            let (on_open, open) = (Rc::clone(&on_open), menu_key.clone());
            // The inbox's group, when it holds the item: a list's item alone is in none (#418).
            let group = live.place(&menu_key).map(|(group, _)| group);
            // Open opens its tab, as the inbox's does.
            ItemMenu::new(&engine, menu_key.clone(), move |window, cx| {
                on_open(&open, window, cx);
            })
            .place(group, done, agent)
            .url(live.web_url(&menu_key))
            .build(window, cx)
        })
    }

    /// Where the selected item was chosen, while it is still there.
    fn chosen_place(&self, cx: &App) -> Option<&(SharedString, usize)> {
        self.chosen_at.as_ref().filter(|(part, row)| {
            self.parts
                .iter()
                .find(|known| &known.key == part)
                .and_then(|known| known.members.get(*row))
                .and_then(|&at| self.key_at(at, cx))
                .is_some_and(|key| self.selected() == Some(&key))
        })
    }

    /// The items the keys go through, by group: the open groups' rows drawn.
    fn key_places(&self) -> Vec<Vec<usize>> {
        self.parts
            .iter()
            .map(|part| {
                if self.folded.get(&part.key).copied().unwrap_or(false) {
                    Vec::new()
                } else {
                    part.members.iter().take(self.drawn(&part.key)).copied().collect()
                }
            })
            .collect()
    }

    /// The list: its groups that fold, each drawn a page at a time.
    fn render_list(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let keyboard = ListBox::shows_focus(&self.focus, window);
        let items: Vec<ViewItem> = {
            // Only the rows drawn are copied: the open groups', up to their page.
            let model = self.model.read(cx);
            let all = model.items();
            self.parts
                .iter()
                .filter(|part| !self.folded.get(&part.key).copied().unwrap_or(false))
                .flat_map(|part| part.members.iter().take(self.drawn(&part.key)))
                .filter_map(|&at| all.get(at).cloned())
                .collect()
        };
        let mut drawn = items.iter();
        // Where the selection shows: where it was chosen, else its first copy.
        let chosen = self.chosen_place(cx);
        let mut selected: Option<(usize, usize)> = None;
        let selection = self.selection.clone();
        let mut list = GroupedList::new("view-list", text("views.list_label"));
        for (at, part) in self.parts.iter().enumerate() {
            let open = !self.folded.get(&part.key).copied().unwrap_or(false);
            let count = part.members.len();
            let rows: Vec<ViewItem> = if open {
                drawn
                    .by_ref()
                    .take(count.min(self.drawn(&part.key)))
                    .enumerate()
                    .map(|(row, item)| {
                        let here = match chosen {
                            Some((chosen_part, chosen_row)) => *chosen_part == part.key && *chosen_row == row,
                            None => selected.is_none() && self.selected() == Some(&item.row.key),
                        };
                        if here {
                            selected = Some((at, row));
                        }
                        item.clone()
                    })
                    .collect()
            } else {
                Vec::new()
            };
            // Built as they show: only the rows in view.
            let (page, muted, part_key) = (cx.entity(), part.muted, part.key.clone());
            let shown = selected.and_then(|(group, row)| (group == at).then_some(row));
            let build_rows = rows.len();
            let (selection, row_keys) = (selection.clone(), Rc::clone(&part.row_keys));
            let row = move |row: usize, _: &mut Window, cx: &mut App| {
                let place = (part_key.clone(), row);
                page.update(cx, |page, cx| {
                    let one_of = row_keys.get(row).is_some_and(|key| page.choice.contains(key));
                    let selection = selection.clone().filter(|_| one_of);
                    page.render_row(&rows[row], (muted, keyboard, shown == Some(row)), place, selection, cx)
                })
            };
            let hidden = count.saturating_sub(self.drawn(&part.key));
            let key = part.key.clone();
            let mut group = ListGroup::new(
                ElementId::Name(format!("view-group-{}", part.key).into()),
                part.title.clone(),
            )
            .count(count)
            .open(open)
            .on_toggle(cx.listener({
                let key = key.clone();
                move |page, open: &bool, _, cx| page.set_open(&key, *open, cx)
            }))
            .row_keys(Rc::clone(&part.row_keys))
            .rows(build_rows, row);
            if open && hidden > 0 {
                let more = hidden.min(PAGE);
                let (id, label, page) = (
                    ElementId::Name(format!("view-group-{}-more", part.key).into()),
                    rust_i18n::t!("inbox.more", count = more).into_owned(),
                    cx.entity(),
                );
                group = group.trailing(move |_, _| {
                    let (key, page) = (key.clone(), page.clone());
                    Button::new(id.clone(), label.clone())
                        .variant(ButtonVariant::Ghost)
                        .size(ControlSize::Sm)
                        .on_click(move |_, _, cx| page.update(cx, |page, cx| page.show_more(&key, more, cx)))
                });
            }
            list = list.group(group);
        }
        self.with_keys(list, selected, selection, cx)
    }

    /// `list`, its keys going through the open groups' rows drawn (`selected` the row selected),
    /// several of them chosen at once, the bar over its foot with `selection` while two are.
    fn with_keys(
        &self,
        list: GroupedList,
        selected: Option<(usize, usize)>,
        selection: Option<Selection>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // The keys go through the open groups' rows drawn.
        let part_keys: Vec<SharedString> = self.parts.iter().map(|part| part.key.clone()).collect();
        let places = self.key_places();
        list.keys(
            &self.focus,
            selected,
            cx.listener(move |page, &(group, row): &(usize, usize), window, cx| {
                let index = places.get(group).and_then(|members| members.get(row)).copied();
                if let Some(key) = index.and_then(|index| page.key_at(index, cx)) {
                    page.chosen_at = part_keys.get(group).map(|part| (part.clone(), row));
                    page.select(key, window, cx);
                    cx.notify();
                }
            }),
        )
        .multi_select(
            self.choice.shown(),
            cx.listener(|page, chosen: &[SharedString], _, cx| page.set_chosen(chosen, cx)),
        )
        .when_some(selection, |list, selection| {
            list.selection_bar(selection.bar("view-selection"))
        })
        .into_any_element()
    }

    /// A card of the board: the item's mark and reference, its title, its labels.
    fn render_card(&self, item: &ViewItem, cx: &mut Context<Self>) -> AnyElement {
        let key = item.row.key.clone();
        let id = format!("view-card-{key}");
        let selected = self.selected() == Some(&key);
        let primary = cx.colors().primary;
        let labels = item.labels.iter().enumerate().map(|(at, (name, color))| {
            // A label longer than the card is cut at its edge (#452). Stopgap: remove once
            // `LabelTag` ellipsizes its name itself (#461).
            LabelTag::new(
                ElementId::Name(format!("{id}-label-{at}").into()),
                name.clone(),
                crate::parts::item::label_color(color.as_deref()),
            )
            .max_w_full()
            .overflow_hidden()
        });
        let card =
            Card::new(ElementId::Name(format!("{id}-card").into()))
                .label(item.row.title.clone())
                .p(Space::Md)
                .gap(Space::Xs)
                .when(selected, |card| card.border_color(primary))
                .child(row().gap(Space::Xs).child(self.mark(item)).child(
                    Label::secondary(item.row.reference.clone()).id(ElementId::Name(format!("{id}-ref").into())),
                ))
                .child(Label::new(item.row.title.clone()).id(ElementId::Name(format!("{id}-title").into())))
                .when(!item.labels.is_empty(), |card| {
                    card.child(row().flex_wrap().gap(Space::Xs).children(labels))
                });
        div()
            .id(ElementId::Name(id.into()))
            .test_support()
            .cursor_pointer()
            .on_click(cx.listener(move |page, _, window, cx| page.select(key.clone(), window, cx)))
            .child(card)
            .into_any_element()
    }

    /// The board: a column per column of the board feed, in its order, the cards with no column
    /// folded in a narrow one at the end.
    fn render_board(&self, cx: &mut Context<Self>) -> AnyElement {
        let items: Vec<ViewItem> = self.model.read(cx).items().to_vec();
        let mut board = row().items_start().gap(Space::Md).min_w_0();
        for part in &self.parts {
            if part.unplaced {
                let surface = Item::new(ElementId::Name(format!("view-column-{}", part.key).into()))
                    .variant(ItemVariant::Muted)
                    .label(part.title.clone())
                    .title(part.title.clone())
                    .description(text("views.board.unplaced"))
                    .action(Label::secondary(part.members.len().to_string()).id("view-column-none-count"))
                    .flex_shrink_0()
                    .w(Width::Sidebar)
                    .rounded(Radius::Lg.get(cx));
                board = board.child(surface);
                continue;
            }
            let focus = self.columns.get(&part.key).cloned();
            let drawn = self.drawn(&part.key);
            let cards: Vec<AnyElement> = part
                .members
                .iter()
                .take(drawn)
                .filter_map(|&at| items.get(at))
                .map(|item| self.render_card(item, cx))
                .collect();
            let selected = part
                .members
                .iter()
                .take(drawn)
                .position(|&at| items.get(at).is_some_and(|item| self.selected() == Some(&item.row.key)));
            let members: Vec<usize> = part.members.iter().take(drawn).copied().collect();
            let mut cards_list = ListBox::new(
                ElementId::Name(format!("view-column-{}-cards", part.key).into()),
                part.title.clone(),
            )
            .count(cards.len())
            .selected(selected)
            .on_select(cx.listener(move |page, at: &usize, window, cx| {
                if let Some(key) = members.get(*at).and_then(|&index| page.key_at(index, cx)) {
                    page.select(key, window, cx);
                }
            }))
            .flex()
            .flex_col()
            .gap(Space::Sm)
            .children(cards);
            if let Some(focus) = &focus {
                cards_list = cards_list.focus(focus);
            }
            let hidden = part.members.len().saturating_sub(drawn);
            let key = part.key.clone();
            let column = div()
                .id(ElementId::Name(format!("view-column-{}", part.key).into()))
                .test_support()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(Space::Sm)
                .child(
                    row()
                        .gap(Space::Xs)
                        .child(
                            Label::new(part.title.clone())
                                .id(ElementId::Name(format!("view-column-{}-title", part.key).into()))
                                .font_weight(FontWeight::SEMIBOLD),
                        )
                        .child(
                            Label::secondary(part.members.len().to_string())
                                .id(ElementId::Name(format!("view-column-{}-count", part.key).into())),
                        ),
                )
                .child(cards_list)
                .when(hidden > 0, |column| {
                    column.child(
                        Button::new(
                            ElementId::Name(format!("view-column-{}-more", part.key).into()),
                            rust_i18n::t!("views.board.more", count = hidden).into_owned(),
                        )
                        .variant(ButtonVariant::Ghost)
                        .size(ControlSize::Sm)
                        .on_click(cx.listener(move |page, _, _, cx| page.show_more(&key, CARDS, cx))),
                    )
                });
            board = board.child(column);
        }
        board.into_any_element()
    }

    /// What it says when it keeps nothing, or the filter lets nothing through.
    fn render_empty(&self, cx: &App) -> Option<Empty> {
        let model = self.model.read(cx);
        if let Some(error) = model.error() {
            return Some(
                Empty::new("view-error", IconName::CircleAlert, text("views.error")).description(error.clone()),
            );
        }
        if self.feeds_gone {
            return Some(
                Empty::new(
                    "view-feeds-gone",
                    IconName::CircleAlert,
                    text("views.page.feeds_gone.title"),
                )
                .description(text("views.page.feeds_gone.description")),
            );
        }
        if !model.loaded() {
            return Some(Empty::new(
                "view-loading",
                IconName::LayoutDashboard,
                text("views.loading"),
            ));
        }
        if model.items().is_empty() {
            return Some(
                Empty::new("view-empty", IconName::LayoutDashboard, text("views.page.empty.title"))
                    .description(text("views.page.empty.description")),
            );
        }
        (self.shown == 0).then(|| {
            Empty::new("view-none-match", IconName::Search, text("views.page.no_match.title"))
                .description(text("views.page.no_match.description"))
        })
    }
}

/// One beside the other, centred on the cross axis.
fn row() -> Div {
    div().flex().items_center()
}

/// A list's groups, of the `rows` `passing` the filter, as `by` puts them: in the order each
/// group is first met, but for an order of their own (state, care, the user's and the bots'
/// last); `review`: the open ones are ready for review.
pub(super) fn grouped(by: GroupBy, review: bool, rows: &[&InboxRow], passing: &[usize]) -> Vec<Part> {
    let mut parts: Vec<Part> = Vec::new();
    let mut put = |key: String, title: SharedString, muted: bool, at: usize| {
        let key: SharedString = key.into();
        match parts.iter_mut().find(|part| part.key == key) {
            Some(part) => part.members.push(at),
            None => parts.push(Part {
                row_keys: Rc::from([]),
                key,
                title,
                members: vec![at],
                muted,
                unplaced: false,
            }),
        }
    };
    for &at in passing {
        let row = rows[at];
        let item = &row.item;
        match by {
            GroupBy::State => {
                let (key, title) = match item.state {
                    ItemState::Open | ItemState::Unknown => (
                        "ready",
                        text(if review {
                            "views.group.ready"
                        } else {
                            "views.group.open"
                        }),
                    ),
                    ItemState::Draft => ("drafts", text("views.group.drafts")),
                    state => (state.as_str(), text(&format!("state.{}", state.as_str()))),
                };
                put(key.to_owned(), title, item.state == ItemState::Draft, at);
            }
            GroupBy::Care => put(
                row.care.as_str().to_owned(),
                text(&format!("views.group.care.{}", row.care.as_str())),
                row.care == Care::Dismissed,
                at,
            ),
            GroupBy::Container => {
                let path = gargouille_engine::container(&item.key).path;
                put(format!("container-{path}"), path.into(), false, at);
            }
            GroupBy::Author => {
                if row.by_me {
                    put("yours".to_owned(), text("views.group.yours"), false, at);
                } else if item.author_is_bot {
                    put("bots".to_owned(), text("views.group.bots"), true, at);
                } else {
                    match &item.author {
                        Some(author) => put(format!("author-{author}"), author.clone().into(), false, at),
                        None => put("no-author".to_owned(), text("views.group.no_author"), false, at),
                    }
                }
            }
            GroupBy::Label => {
                if item.labels.is_empty() {
                    put("no-label".to_owned(), text("views.group.no_label"), false, at);
                }
                for label in &item.labels {
                    put(format!("label-{}", label.name), label.name.clone().into(), false, at);
                }
            }
            GroupBy::Reason => {
                let why = row.why_name().unwrap_or("other");
                put(format!("why-{why}"), text(&format!("views.reason.{why}")), false, at);
            }
        }
    }
    // Some ways have an order of their own.
    let rank = |key: &str| -> usize {
        match by {
            GroupBy::State => ["ready", "drafts", "merged", "closed", "done"]
                .iter()
                .position(|known| *known == key)
                .unwrap_or(usize::MAX),
            GroupBy::Care => ["needs_me", "later", "dismissed"]
                .iter()
                .position(|known| *known == key)
                .unwrap_or(usize::MAX),
            GroupBy::Author => match key {
                "yours" => 0,
                "bots" => 2,
                _ => 1,
            },
            GroupBy::Label => usize::from(key == "no-label"),
            GroupBy::Container | GroupBy::Reason => 0,
        }
    };
    // Stable: the others keep the order they were met in.
    parts.sort_by_key(|part| rank(&part.key));
    parts
}

/// A board's columns, of the items `passing` the filter: in the board's order (where each
/// column's first card is), the cards with no column last.
fn columns(items: &[ViewItem], passing: &[usize]) -> Vec<Part> {
    let mut parts: Vec<Part> = Vec::new();
    let mut unplaced = Vec::new();
    for &at in passing {
        let Some(status) = items[at].card.as_ref().and_then(|card| card.status.clone()) else {
            unplaced.push(at);
            continue;
        };
        let title: SharedString = status.into();
        match parts.iter_mut().find(|part| part.title == title) {
            Some(part) => part.members.push(at),
            None => parts.push(Part {
                row_keys: Rc::from([]),
                // Its name, not its place: folding, paging and focus stay with the column when
                // the filter moves it.
                key: format!("status-{title}").into(),
                title,
                members: vec![at],
                muted: false,
                unplaced: false,
            }),
        }
    }
    if !unplaced.is_empty() {
        parts.push(Part {
            row_keys: Rc::from([]),
            key: "none".into(),
            title: text("views.board.no_status"),
            members: unplaced,
            muted: false,
            unplaced: true,
        });
    }
    parts
}

impl Render for ViewPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = match self.render_empty(cx) {
            Some(empty) => empty.into_any_element(),
            None if self.shows_board() => self.render_board(cx),
            None => self.render_list(window, cx),
        };
        div()
            .id("view-page")
            .test_support()
            .size_full()
            .flex()
            .flex_col()
            .gap(Space::Md)
            .p(Space::Md)
            .child(self.render_filter())
            .child(
                div()
                    .id("view-content")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(content),
            )
    }
}
