//! The inbox's list, in the Inbox place: the engine's items in groups that fold, by care (Needs
//! me, Later, Done), as the Agents place groups its sessions; choosing one opens it in a tab
//! ([`OpenItem`]). Without a connection, its empty state offers to add one ([`AddConnection`]).
//! An item moves between the groups by hand, from its menu ([`crate::parts::item_menu`]) or with a key on the
//! row selected ([`MoveToNeedsMe`], [`MoveToLater`], [`ToggleDone`]).
//!
//! Several rows are chosen at once with Ctrl/Cmd+click, Shift+click or the keys (the kit's
//! multi-selection, by item key: they stay chosen as the inbox changes); while two or more are,
//! a bar over the list's foot, the menu of one of them and the row shortcuts act on them all:
//! start one session with them ([`StartWith`]), move them, mark them done.
//!
//! Its header's Filter opens a search field over the list ([`InboxView::toggle_search`]): what
//! is typed is the engine's search ([`gargouille_engine::Search`], the views' filter field
//! parses the same), free text and qualifiers such as `repo:`, `author:`, `reason:`, `is:` or
//! `from:`; the list shows what it finds, in the same groups, kept current as the inbox is.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use gargouille_engine::{Engine, Search};
use gargouille_model::{Care, ItemKey, SourceIdentity};
use gargouille_ui::tokens::{ControlSize, Space};
use gargouille_ui::{
    Button, ButtonVariant, Empty, GroupedList, IconName, InfoTip, Input, InputEvent, InputState, ItemRow, Label,
    ListBox, ListGroup,
};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, ElementId, Entity, EventEmitter, FocusHandle, Role, SharedString, Subscription,
    TestSupportExt as _, Window, div,
};

use crate::parts::item::OpenItem;
use crate::parts::item_list::{Choice, ChosenItem, Selection, StartWith, with_facts};
use crate::parts::item_menu::ItemMenu;
use crate::parts::tell::run;
use crate::state::{Bridge, GROUPS, Group, LiveQuery, Row, move_to, moves};
use crate::text;

gpui_kit::actions!(
    inbox,
    [
        /// Moves the row selected to Needs me, out of done.
        MoveToNeedsMe,
        /// Moves the row selected to Later, out of done.
        MoveToLater,
        /// Marks the row selected done, or not done when it is.
        ToggleDone
    ]
);

/// The key context of the inbox's list, where its row shortcuts apply.
pub const KEY_CONTEXT: &str = "Inbox";

/// Whether `row`, in `group`, is drawn quieter: what is marked done, and what was dismissed.
/// What is not for the user ([`Care::Dismissed`]) is in Done too, by care, but keeps its colour,
/// so the two stay apart.
fn muted(row: &Row, group: Group) -> bool {
    row.done || group == Group::Dismissed
}

/// Whether `group` starts open: what needs the user does; by care, what can wait too.
fn opens(group: Group, agent: bool) -> bool {
    match group {
        Group::NeedsMe => true,
        Group::Later => !agent,
        Group::Dismissed | Group::Done => false,
    }
}

/// What the (i) icon on Dismissed says: how many of its items the rules ruled out, and how.
fn by_rules_text(count: usize) -> String {
    if count == 1 {
        text("inbox.by_rules.one").to_string()
    } else {
        rust_i18n::t!("inbox.by_rules.other", count = count).into_owned()
    }
}

/// How many rows of a group are drawn at first, and how many more each "Show more" draws: the
/// list draws every row it holds, so a long group is drawn a page at a time.
pub const PAGE: usize = 100;

/// The user asked to add a connection, from an inbox that has none.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AddConnection;

/// The inbox searched: the field, and what it finds.
struct Searching {
    field: Entity<InputState>,
    /// What the field says, parsed.
    search: Search,
    /// What the list shows: the search's rows, or the inbox's while nothing is typed.
    shown: Option<Entity<LiveQuery>>,
    /// A search typed since, until its first read: the list keeps the last one meanwhile.
    pending: Option<Entity<LiveQuery>>,
    _field: Subscription,
    /// Following `shown`, and `pending`.
    following_shown: Option<Subscription>,
    following_pending: Option<Subscription>,
}

/// The inbox's list.
pub struct InboxView {
    bridge: Entity<Bridge>,
    engine: Arc<Engine>,
    inbox: Entity<LiveQuery>,
    /// The search field, while it is open.
    searching: Option<Searching>,
    /// How many items of the whole inbox are in each group, searched or not: the counts of the
    /// header and the rail.
    totals: [usize; GROUPS],
    /// The sources' marks, by kind, for the rows.
    sources: Vec<SourceIdentity>,
    /// The rows of each group, as indices into the inbox's rows; computed when the inbox
    /// changes, never in `render`.
    groups: [Vec<usize>; GROUPS],
    /// Which groups are open; only their rows are drawn.
    open: [bool; GROUPS],
    /// How many rows of each group are drawn, newest first.
    shown: [usize; GROUPS],
    /// The items are sorted by the agent: a model briefs them.
    agent: bool,
    selected: Option<ItemKey>,
    /// The rows chosen together, by item key ([`ItemKey`]'s text): resolved when the inbox or
    /// the choice changes.
    choice: Choice,
    /// What can be done with them, while two or more are: built with the choice.
    selection: Option<Selection>,
    /// Each group's rows by key, in its order (all of them, drawn or not): what the choice
    /// holds; computed when the inbox changes.
    group_keys: [Rc<[SharedString]>; GROUPS],
    /// The list's: one tab stop whose arrows move the selection through the open groups.
    focus: FocusHandle,
    /// No connection is set up: the empty inbox offers to add one.
    no_connections: bool,
    /// Where the briefs stand, as the status says: the items whose brief the model is writing
    /// (queued or being written), and those whose brief failed, listed where the rules put them
    /// (#583). Their rows say so.
    briefs: BriefMarks,
    _inbox: Subscription,
    _status: Subscription,
}

/// What the inbox's rows say of their briefs.
#[derive(Debug, Default, PartialEq, Eq)]
struct BriefMarks {
    /// Queued or being written.
    writing: HashSet<ItemKey>,
    /// Failed: the rules placed the item.
    failed: HashSet<ItemKey>,
}

impl BriefMarks {
    fn of(briefs: &gargouille_engine::BriefsStatus) -> Self {
        Self {
            writing: briefs.being_briefed().cloned().collect(),
            failed: briefs.failed.iter().cloned().collect(),
        }
    }
}

impl std::fmt::Debug for InboxView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InboxView")
            .field("groups", &self.groups.each_ref().map(Vec::len))
            .field("open", &self.open)
            .field("selected", &self.selected)
            .finish_non_exhaustive()
    }
}

impl EventEmitter<OpenItem> for InboxView {}
impl EventEmitter<AddConnection> for InboxView {}
impl EventEmitter<StartWith> for InboxView {}

impl InboxView {
    /// The inbox of `bridge`; its rows show the mark of their source among `sources`. With
    /// `no_connections`, its empty state offers to add one.
    pub fn new(
        bridge: &Entity<Bridge>,
        sources: Vec<SourceIdentity>,
        no_connections: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        let (engine, inbox) = {
            let bridge = bridge.read(cx);
            (Arc::clone(bridge.engine()), bridge.inbox().clone())
        };
        let observe = cx.observe(&inbox, |view, _, cx| {
            view.regroup(cx);
            cx.notify();
        });
        let status = bridge.read(cx).status().clone();
        let briefs = BriefMarks::of(&status.read(cx).get().briefs);
        let status = cx.observe(&status, |view: &mut Self, status, cx| {
            let briefs = BriefMarks::of(&status.read(cx).get().briefs);
            if view.briefs != briefs {
                view.briefs = briefs;
                cx.notify();
            }
        });
        let mut view = Self {
            bridge: bridge.clone(),
            engine,
            inbox,
            searching: None,
            totals: [0; GROUPS],
            sources,
            groups: Default::default(),
            open: Group::ALL.map(|group| opens(group, false)),
            shown: [PAGE; GROUPS],
            agent: false,
            selected: None,
            choice: Choice::default(),
            selection: None,
            group_keys: Default::default(),
            focus: cx.focus_handle(),
            no_connections,
            briefs,
            _inbox: observe,
            _status: status,
        };
        view.regroup(cx);
        view
    }

    /// The list it shows: what the search finds, or the whole inbox.
    #[must_use]
    pub fn live_query(&self) -> &Entity<LiveQuery> {
        self.searching
            .as_ref()
            .and_then(|searching| searching.shown.as_ref())
            .unwrap_or(&self.inbox)
    }

    /// Whether there is no connection: its empty state asks for one.
    #[must_use]
    pub fn no_connections(&self) -> bool {
        self.no_connections
    }

    /// Whether the search field is open.
    #[must_use]
    pub fn is_searching(&self) -> bool {
        self.searching.is_some()
    }

    /// Opens the search field, focused, or closes it: the whole inbox shows again.
    pub fn toggle_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.searching.take().is_none() {
            let field = cx.new(|cx| InputState::new(window, cx).placeholder(text("inbox.search")));
            field.update(cx, |field, cx| field.focus(window, cx));
            let subscription = cx.subscribe(&field, |view, field, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    let said = field.read(cx).value().to_string();
                    view.search(&said, cx);
                }
            });
            self.searching = Some(Searching {
                field,
                search: Search::default(),
                shown: None,
                pending: None,
                _field: subscription,
                following_shown: None,
                following_pending: None,
            });
        }
        self.regroup(cx);
        cx.notify();
    }

    /// Puts the focus in the search field, opened if it was not, its text selected (#809).
    pub fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.searching.is_none() {
            self.toggle_search(window, cx);
        }
        if let Some(searching) = &self.searching {
            searching.field.update(cx, |field, cx| {
                field.focus(window, cx);
                field.select_all(window, cx);
            });
        }
    }

    /// Searches the inbox for `said`: the engine reads what it finds, and keeps it current.
    /// Nothing typed (or only a qualifier being typed) shows the whole inbox.
    pub fn search(&mut self, said: &str, cx: &mut Context<Self>) {
        let search = Search::parse(said);
        let Some(searching) = self.searching.as_mut() else {
            return;
        };
        if searching.search == search {
            return;
        }
        searching.search = search.clone();
        if search.is_empty() {
            (searching.shown, searching.following_shown) = (None, None);
            (searching.pending, searching.following_pending) = (None, None);
        } else {
            let found = self.bridge.update(cx, |bridge, cx| bridge.search(search, cx));
            let observed = cx.observe(&found, |view, found, cx| {
                if let Some(searching) = view.searching.as_mut()
                    && searching.pending.as_ref() == Some(&found)
                    && found.read(cx).loaded()
                {
                    // Its first read: it replaces what the list showed.
                    searching.shown = searching.pending.take();
                    searching.following_shown = searching.following_pending.take();
                }
                view.regroup(cx);
                cx.notify();
            });
            searching.pending = Some(found);
            searching.following_pending = Some(observed);
        }
        self.regroup(cx);
        cx.notify();
    }

    /// Chooses `key`: it is selected, and opened in its tab ([`OpenItem`]).
    pub fn select(&mut self, key: ItemKey, cx: &mut Context<Self>) {
        self.set_selected(Some(key.clone()), cx);
        cx.emit(OpenItem(key));
    }

    /// Selects `key` without opening it: the list follows the active tab.
    pub fn set_selected(&mut self, key: Option<ItemKey>, cx: &mut Context<Self>) {
        if self.selected != key {
            self.selected = key;
            cx.notify();
        }
    }

    /// Opens or folds `group`.
    pub fn set_open(&mut self, group: Group, open: bool, cx: &mut Context<Self>) {
        let at = group.index();
        if self.open[at] != open {
            self.open[at] = open;
            cx.notify();
        }
    }

    /// Draws the next page of `group`'s rows.
    pub fn show_more(&mut self, group: Group, cx: &mut Context<Self>) {
        self.shown[group.index()] += PAGE;
        cx.notify();
    }

    /// What the place counts, in the whole inbox whatever is searched: sorted by the agent, what
    /// needs the user alone; by care, what is not done (what needs the user, and what can wait).
    #[must_use]
    pub fn count(&self) -> usize {
        if self.agent {
            self.totals[Group::NeedsMe.index()]
        } else {
            self.totals[Group::NeedsMe.index()] + self.totals[Group::Later.index()]
        }
    }

    /// How many items need the user, in the whole inbox.
    #[must_use]
    pub fn needs_me(&self) -> usize {
        self.totals[Group::NeedsMe.index()]
    }

    fn regroup(&mut self, cx: &mut Context<Self>) {
        let agent = self.inbox.read(cx).agent_sorted();
        let mut totals = [0; GROUPS];
        for row in self.inbox.read(cx).rows() {
            totals[Group::sorted(row, agent).index()] += 1;
        }
        self.totals = totals;
        let rows = self.live_query().read(cx).rows();
        let mut groups: [Vec<usize>; GROUPS] = Default::default();
        for (at, row) in rows.iter().enumerate() {
            groups[Group::sorted(row, agent).index()].push(at);
        }
        self.group_keys = groups.each_ref().map(|group| {
            group
                .iter()
                .filter_map(|&at| rows.get(at).map(|row| SharedString::from(row.key.to_string())))
                .collect()
        });
        self.groups = groups;
        if agent != self.agent {
            // Sorted anew: each group opens as it starts.
            self.agent = agent;
            for group in Group::order(true) {
                self.open[group.index()] = opens(*group, agent);
            }
        }
        self.rechoose(cx);
    }

    /// The items chosen together, in the list's order (those a filter hides after the others).
    #[must_use]
    pub fn chosen(&self) -> Vec<ItemKey> {
        self.choice.items().iter().map(|item| item.key.clone()).collect()
    }

    /// Chooses the rows `keys` ([`ItemKey`]'s text) among those shown, as the list says: those a
    /// filter hides stay chosen; none clears them all.
    pub fn set_chosen(&mut self, keys: &[SharedString], cx: &mut Context<Self>) {
        if self.choice.set(keys) {
            self.rechoose(cx);
            cx.notify();
        }
    }

    /// Chooses none: the selection ends.
    pub fn clear_chosen(&mut self, cx: &mut Context<Self>) {
        self.set_chosen(&[], cx);
    }

    /// Resolves the choice against the whole inbox (an item gone drops out; one the search hides
    /// stays) and builds what can be done with it.
    fn rechoose(&mut self, cx: &mut Context<Self>) {
        let agent = self.agent;
        let wanted = self.choice.wanted();
        // Each item's place in the whole inbox's list: its group's, then its own.
        let inbox = self.inbox.read(cx).rows();
        let known: HashMap<ItemKey, (usize, ChosenItem)> = inbox
            .iter()
            .enumerate()
            .filter(|(_, row)| wanted.contains(&row.key))
            .map(|(at, row)| {
                let group = Group::sorted(row, agent);
                let rank = Group::order(agent)
                    .iter()
                    .position(|shown| *shown == group)
                    .unwrap_or(GROUPS);
                let item = ChosenItem {
                    key: row.key.clone(),
                    group: Some(group),
                    done: row.done,
                };
                (row.key.clone(), (rank * inbox.len() + at, item))
            })
            .collect();
        let shown: HashSet<SharedString> = self
            .live_query()
            .read(cx)
            .rows()
            .iter()
            .filter(|row| wanted.contains(&row.key))
            .map(|row| SharedString::from(row.key.to_string()))
            .collect();
        self.choice
            .resolve(|_, item| known.get(item).cloned(), |key| shown.contains(key));
        let (clearing, starting) = (cx.entity().downgrade(), cx.entity().downgrade());
        self.selection = Selection::of(
            &self.engine,
            &self.choice,
            agent,
            move |_, cx| {
                let _ = clearing.update(cx, |view, cx| view.clear_chosen(cx));
            },
            move |items, _, cx| {
                let items = items.to_vec();
                let _ = starting.update(cx, |view, cx| view.begin_start(items, cx));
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

    /// How many items the list shows: every group's, folded or not.
    fn shown(&self) -> usize {
        self.groups.iter().map(Vec::len).sum()
    }

    /// Where the selected item is: its group's place in the list, and its place in it.
    fn selected_place(&self, rows: &[Row]) -> Option<(usize, usize)> {
        let selected = self.selected.as_ref()?;
        Group::order(self.agent).iter().enumerate().find_map(|(shown, group)| {
            self.groups[group.index()]
                .iter()
                .position(|&at| rows.get(at).is_some_and(|row| &row.key == selected))
                .map(|place| (shown, place))
        })
    }

    /// The item at `place` in the group at `shown` in the list, as the list holds it now.
    fn key_at(&self, shown: usize, place: usize, cx: &App) -> Option<ItemKey> {
        let group = Group::order(self.agent).get(shown)?;
        let at = *self.groups[group.index()].get(place)?;
        self.live_query().read(cx).rows().get(at).map(|row| row.key.clone())
    }

    /// Moves the row selected to `group` (Done: marks it done, or not done when it is), through
    /// the engine; the list follows through the bridge.
    /// While two or more rows are chosen, it moves them all instead.
    fn move_selected(&mut self, group: Group, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(selection) = self.selection.clone() {
            selection.apply(group, window, cx);
            return;
        }
        let Some(key) = self.selected.clone() else { return };
        let Some((from, done)) = self
            .live_query()
            .read(cx)
            .rows()
            .iter()
            .find(|row| row.key == key)
            .map(|row| (Group::sorted(row, self.agent), row.done))
        else {
            return;
        };
        if moves(from, group, done) {
            run(move_to(&self.engine, key, group, done), window, cx);
        }
    }

    fn render_row(&self, row: &Row, keyboard: bool, cx: &mut Context<Self>) -> ItemRow {
        let key = row.key.clone();
        let id: SharedString = format!("row-{}", row.key).into();
        let selected = self.selected.as_ref() == Some(&row.key);
        let source = self.sources.iter().find(|source| source.id == row.key.kind()).copied();
        let weak = cx.entity().downgrade();
        let (engine, group, done, agent) = (
            Arc::clone(&self.engine),
            Group::sorted(row, self.agent),
            row.done,
            self.agent,
        );
        let live = Rc::clone(self.bridge.read(cx).live());
        let menu_key = key.clone();
        // A row chosen with others: its menu acts on them all.
        let chosen = self
            .selection
            .clone()
            .filter(|_| self.choice.contains(id.strip_prefix("row-").unwrap_or_default()));
        with_facts(
            ItemRow::new(ElementId::Name(id.clone()), row.item_type, row.state, row.title.clone()),
            row,
            &id,
        )
        .when_some(source, ItemRow::source)
        .when(self.briefs.failed.contains(&row.key), |item| {
            item.failed(text("brief.failed_row"))
        })
        .when(self.briefs.writing.contains(&row.key), |item| {
            item.pending(text("brief.pending_row"))
        })
        .selected(selected)
        .highlighted(selected && keyboard)
        .muted(muted(row, group))
        .on_click(cx.listener(move |view, _, _, cx| view.select(key.clone(), cx)))
        .context_menu(move |window, cx| {
            if let Some(chosen) = &chosen {
                return chosen.menu();
            }
            let (view, open) = (weak.clone(), menu_key.clone());
            ItemMenu::new(&engine, menu_key.clone(), move |_, cx| {
                let _ = view.update(cx, |view, cx| view.select(open.clone(), cx));
            })
            .place(Some(group), done, agent)
            .url(live.web_url(&menu_key))
            .build(window, cx)
        })
    }
}

impl InboxView {
    /// `group`, its `rows` drawn (none when folded), "Show more" when some are not, and an (i)
    /// right after its count saying `ruled_out`: what the rules put there.
    fn render_group(
        &self,
        group: Group,
        rows: Vec<Row>,
        ruled_out: Option<String>,
        keyboard: bool,
        cx: &mut Context<Self>,
    ) -> ListGroup {
        let at = group.index();
        let count = self.groups[at].len();
        let open = self.open[at];
        let hidden = count.saturating_sub(self.shown[at]);
        let view = cx.entity();
        let more = (open && hidden > 0).then(|| {
            let label = rust_i18n::t!("inbox.more", count = hidden.min(PAGE)).into_owned();
            let view = view.clone();
            move |_: &mut Window, _: &mut App| {
                let view = view.clone();
                Button::new(
                    ElementId::Name(format!("inbox-group-{}-more", group.id()).into()),
                    label.clone(),
                )
                .variant(ButtonVariant::Ghost)
                .size(ControlSize::Sm)
                .on_click(move |_, _, cx| view.update(cx, |view, cx| view.show_more(group, cx)))
            }
        });
        // Only the rows in view are built, as they show; a folded group's are not.
        let part = ListGroup::new(
            ElementId::Name(format!("inbox-group-{}", group.id()).into()),
            text(group.label_key(self.agent)),
        )
        .count(count)
        .open(open)
        .on_toggle(cx.listener(move |view, open: &bool, _, cx| view.set_open(group, *open, cx)))
        .row_keys(Rc::clone(&self.group_keys[at]))
        .rows(rows.len(), move |at, _, cx| {
            view.update(cx, |view, cx| view.render_row(&rows[at], keyboard, cx))
        });
        // What the rules put there, said by an (i) right after the count: the keyboard reaches
        // it and shows its text, as hover and a click do; none of them folds the group.
        let part = match ruled_out {
            Some(said) => {
                let id = ElementId::Name(format!("inbox-group-{}-rules-info", group.id()).into());
                part.after_count(move |_, _| InfoTip::new(id.clone(), said.clone()))
            }
            None => part,
        };
        match more {
            Some(more) => part.trailing(more),
            None => part,
        }
    }
}

impl Render for InboxView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let list = self.render_list(window, cx);
        let Some(searching) = &self.searching else {
            return list.into_any_element();
        };
        let field = Input::new("inbox-search-input", &searching.field, text("inbox.search"))
            .leading_icon(IconName::Search)
            .trailing(Label::secondary(self.shown().to_string()).id("inbox-search-count"));
        div()
            .id("inbox-searching")
            .size_full()
            .flex()
            .flex_col()
            .child(
                // A search landmark, for assistive technology.
                div()
                    .id("inbox-search")
                    .test_support()
                    .role(Role::Search)
                    .aria_label(text("inbox.search.landmark"))
                    .flex_shrink_0()
                    // Inset on every side, as the kit lays out a focused search at the top of
                    // its panel: the panel's content scrolls and cuts what passes its top edge,
                    // the field's focus ring included.
                    .px(Space::Sm)
                    .py(Space::Xs)
                    .child(field),
            )
            .child(div().flex_1().min_h_0().child(list))
            .into_any_element()
    }
}

impl InboxView {
    /// What the list says when it has nothing to show: no connection, nothing yet, loading, or
    /// nothing the search finds; `None` when it has rows.
    fn render_empty(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let inbox = self.inbox.read(cx);
        if inbox.rows().is_empty() && self.no_connections {
            return Some(
                div()
                    .id("inbox")
                    .size_full()
                    .child(
                        Empty::new(
                            "inbox-no-connections",
                            IconName::Inbox,
                            text("inbox.no_connections.title"),
                        )
                        .description(text("inbox.no_connections.description"))
                        .action(
                            Button::new("inbox-add-connection", text("settings.add.open"))
                                .variant(ButtonVariant::Primary)
                                .leading_icon(IconName::Plus)
                                .on_click(cx.listener(|_, _, _, cx| cx.emit(AddConnection))),
                        ),
                    )
                    .into_any_element(),
            );
        }
        if inbox.rows().is_empty() {
            let (id, title, description) = if inbox.loaded() {
                (
                    "inbox-empty",
                    text("inbox.empty.title"),
                    text("inbox.empty.description"),
                )
            } else {
                ("inbox-loading", text("inbox.loading"), SharedString::default())
            };
            return Some(
                div()
                    .id("inbox")
                    .size_full()
                    .child(Empty::new(id, IconName::Inbox, title).description(description))
                    .into_any_element(),
            );
        }
        let inbox = self.live_query().read(cx);
        if inbox.rows().is_empty() {
            return Some(
                div()
                    .id("inbox")
                    .size_full()
                    .child(
                        Empty::new("inbox-no-match", IconName::Search, text("inbox.no_match.title"))
                            .description(text("inbox.no_match.description")),
                    )
                    .into_any_element(),
            );
        }
        None
    }

    /// The list, or what it says when it has nothing to show.
    fn render_list(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if let Some(empty) = self.render_empty(cx) {
            return empty;
        }
        let inbox = self.live_query().read(cx);
        let keyboard = ListBox::shows_focus(&self.focus, window);
        let selected = self.selected_place(inbox.rows());
        // Only the rows drawn are copied out of the list: the open groups', up to their page.
        let order = Group::order(self.agent);
        let drawn: Vec<Vec<Row>> = order
            .iter()
            .map(|&group| {
                let at = group.index();
                if self.open[at] {
                    self.groups[at]
                        .iter()
                        .take(self.shown[at])
                        .filter_map(|&row| inbox.rows().get(row).cloned())
                        .collect()
                } else {
                    Vec::new()
                }
            })
            .collect();
        // What the rules put in Dismissed, apart from what briefs did.
        let by_rules = self.groups[Group::Dismissed.index()]
            .iter()
            .filter(|&&at| inbox.rows().get(at).is_some_and(|row| row.care == Care::Dismissed))
            .count();
        let bar = self
            .selection
            .as_ref()
            .map(|selection| selection.bar("inbox-selection"));
        let mut grouped = GroupedList::new("inbox-rows", text("inbox.list"));
        for (&group, rows) in order.iter().zip(drawn) {
            let ruled_out = (group == Group::Dismissed && by_rules > 0).then(|| by_rules_text(by_rules));
            grouped = grouped.group(self.render_group(group, rows, ruled_out, keyboard, cx));
        }
        div()
            .id("inbox")
            .size_full()
            .key_context(KEY_CONTEXT)
            .on_action(cx.listener(|view, _: &MoveToNeedsMe, window, cx| {
                view.move_selected(Group::NeedsMe, window, cx);
            }))
            .on_action(cx.listener(|view, _: &MoveToLater, window, cx| {
                view.move_selected(Group::Later, window, cx);
            }))
            .on_action(cx.listener(|view, _: &ToggleDone, window, cx| {
                view.move_selected(Group::Done, window, cx);
            }))
            .child(
                grouped
                    .keys(
                        &self.focus,
                        selected,
                        cx.listener(|view, &(group, place): &(usize, usize), _, cx| {
                            if let Some(key) = view.key_at(group, place, cx) {
                                view.select(key, cx);
                            }
                        }),
                    )
                    .multi_select(
                        self.choice.shown(),
                        cx.listener(|view, chosen: &[SharedString], _, cx| view.set_chosen(chosen, cx)),
                    )
                    .when_some(bar, |list, bar| list.selection_bar(bar)),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use gargouille_model::{ItemState, ItemType};

    use super::*;

    fn row(care: Care, done: bool) -> Row {
        Row {
            key: ItemKey::change("fake", "example.com", "acme/widget", 1),
            title: "Change 1".into(),
            item_type: ItemType::PullRequest,
            state: ItemState::Open,
            care,
            reference: SharedString::default(),
            reason: None,
            author: None,
            author_picture: None,
            brief: None,
            time: (SharedString::default(), SharedString::default()),
            group: None,
            moved: false,
            done,
            url: None,
        }
    }

    #[test]
    fn the_rules_count_says_one_or_several() {
        assert_eq!(
            by_rules_text(1),
            "1 of these was ruled out automatically by Gargouille's rules (subscribed threads, bots, \
             closed items), no model asked"
        );
        assert_eq!(
            by_rules_text(3),
            "3 of these were ruled out automatically by Gargouille's rules (subscribed threads, \
             bots, closed items), no model asked"
        );
    }

    #[test]
    fn only_what_is_marked_done_is_muted() {
        let dismissed = row(Care::Dismissed, false);
        let done = row(Care::NeedsMe, true);
        assert_eq!((Group::of(&dismissed), Group::of(&done)), (Group::Done, Group::Done));
        assert!(
            !muted(&dismissed, Group::Done),
            "not for the user: in Done, its normal colour"
        );
        assert!(muted(&dismissed, Group::Dismissed), "dismissed: quieter");
        assert!(muted(&done, Group::Done), "marked done: quieter");
        assert!(
            muted(&row(Care::Dismissed, true), Group::Done),
            "a dismissed row marked done is muted"
        );
        assert!(!muted(&row(Care::NeedsMe, false), Group::NeedsMe));
        assert!(!muted(&row(Care::Later, false), Group::Later));
    }
}
