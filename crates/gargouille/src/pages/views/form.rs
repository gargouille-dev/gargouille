//! Making a view, or editing one, in a dialog (the mockup's "New view"): its name, the feeds it
//! reads, what it keeps of them (filters chosen from a menu, shown as tags), how a list of it is
//! grouped, whether it shows as a list or as a board (when a board feed gives the columns), and
//! the group of the Views place it is listed in; under them, how many items it would keep now.

use std::rc::Rc;
use std::sync::Arc;

use gargouille_engine::{Display, Engine, GroupBy, InboxRow, ViewChoices, ViewDefinition, ViewId, ViewQuery};
use gargouille_model::{Care, ItemState, ItemType, Reason, SourceIdentity};
use gargouille_ui::tokens::{ControlSize, Space, Width};
use gargouille_ui::{
    Alert, AlertVariant, Button, ButtonVariant, Checkbox, Dialog, DropdownMenu, Field, IconName, IndexPath, Input,
    InputEvent, InputState, Label, Menu, MenuItem, SearchableListItem, SearchableVec, Select, SelectEvent, SelectState,
    SourceMark, Tag, Toggle, ToggleGroup, close_dialog, open_dialog,
};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, ElementId, Entity, Focusable as _, Role, SharedString, Subscription, Task,
    TestSupportExt as _, WeakEntity, Window, div,
};

use super::page::grouped;
use crate::{Setup, text};

/// What is done with a view once the dialog stored it: the shell opens it.
pub type FormDone = Rc<dyn Fn(ViewId, &mut Window, &mut App)>;

/// The types a view can keep, in the order the filter menu offers them.
const TYPES: [ItemType; 9] = [
    ItemType::PullRequest,
    ItemType::MergeRequest,
    ItemType::Issue,
    ItemType::Ticket,
    ItemType::Discussion,
    ItemType::Advisory,
    ItemType::Release,
    ItemType::Milestone,
    ItemType::Commit,
];

/// The states, in the order the filter menu offers them.
const STATES: [ItemState; 6] = [
    ItemState::Open,
    ItemState::Draft,
    ItemState::Merged,
    ItemState::Closed,
    ItemState::Done,
    ItemState::Unknown,
];

/// Why a feed brings an item, in the order the filter menu offers them.
const REASONS: [Reason; 14] = [
    Reason::ReviewRequested,
    Reason::Assigned,
    Reason::Author,
    Reason::Mention,
    Reason::TeamMention,
    Reason::Comment,
    Reason::StateChange,
    Reason::CiFailed,
    Reason::SecurityAlert,
    Reason::ApprovalRequired,
    Reason::Unmergeable,
    Reason::Subscribed,
    Reason::Watching,
    Reason::Other,
];

/// Whether an item needs the user, in order.
const CARES: [Care; 3] = [Care::NeedsMe, Care::Later, Care::Dismissed];

/// A choice whose label is not its value.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Choice {
    value: SharedString,
    title: SharedString,
}

impl SearchableListItem for Choice {
    type Value = SharedString;

    fn title(&self) -> SharedString {
        self.title.clone()
    }

    fn value(&self) -> &SharedString {
        &self.value
    }
}

/// The value of "In" that asks for a new group.
const NEW_PLACE: &str = "\u{0}new";

/// A feed to check, as the dialog says it.
struct FeedShown {
    id: String,
    /// `connection · name`.
    label: SharedString,
    source: Option<SourceIdentity>,
    board: bool,
}

/// The dialog's state.
struct ViewForm {
    engine: Arc<Engine>,
    setup: Arc<Setup>,
    /// The view being edited; `None`: a new one.
    editing: Option<i64>,
    name: Entity<InputState>,
    choices: ViewChoices,
    /// Whether the feeds were read: until then, what it shows as is kept.
    choices_read: bool,
    feeds_shown: Vec<FeedShown>,
    /// The feeds checked.
    feeds: Vec<String>,
    /// The other filters.
    query: ViewQuery,
    group_by: Entity<SelectState<SearchableVec<Choice>>>,
    display: Display,
    place: Entity<SelectState<SearchableVec<Choice>>>,
    /// The new group's name, when "New group…" is chosen.
    new_place: Entity<InputState>,
    name_error: Option<SharedString>,
    place_error: Option<SharedString>,
    error: Option<SharedString>,
    /// How many items it would keep now, and how they group.
    preview: Option<SharedString>,
    previewing: Option<Task<()>>,
    /// Reading what the filters choose from.
    _choosing: Task<()>,
    saving: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl ViewForm {
    /// What the dialog says the view is.
    fn definition(&self, cx: &App) -> ViewDefinition {
        ViewDefinition {
            name: self.name.read(cx).value().trim().to_owned(),
            place: self.place_name(cx),
            query: ViewQuery {
                feeds: self.feeds.clone(),
                ..self.query.clone()
            },
            group_by: self.group_by_chosen(cx),
            display: display_to_store(self.display, self.choices_read, self.board_possible()),
        }
    }

    fn group_by_chosen(&self, cx: &App) -> GroupBy {
        let chosen = self.group_by.read(cx).selected_value().cloned().unwrap_or_default();
        GroupBy::ALL
            .into_iter()
            .find(|by| by.as_str() == chosen.as_ref())
            .unwrap_or_default()
    }

    /// Whether "New group…" is chosen.
    fn new_place_chosen(&self, cx: &App) -> bool {
        self.place
            .read(cx)
            .selected_value()
            .is_some_and(|value| value.as_ref() == NEW_PLACE)
    }

    /// The group it is listed in.
    fn place_name(&self, cx: &App) -> String {
        if self.new_place_chosen(cx) {
            return self.new_place.read(cx).value().trim().to_owned();
        }
        self.place
            .read(cx)
            .selected_value()
            .map_or_else(String::new, ToString::to_string)
    }

    /// Whether a feed checked is a board: then it can show as one.
    fn board_possible(&self) -> bool {
        self.feeds_shown
            .iter()
            .any(|feed| feed.board && self.feeds.contains(&feed.id))
    }

    fn toggle_feed(&mut self, id: &str, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.feeds.retain(|feed| feed != id);
        if on {
            self.feeds.push(id.to_owned());
        }
        self.changed(window, cx);
    }

    /// Something changed: what it would keep is read again.
    fn changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let definition = self.definition(cx);
        let board_possible = self.board_possible();
        let rows = self.engine.preview_view(definition.clone());
        let form = cx.entity().downgrade();
        self.previewing = Some(window.spawn(cx, async move |cx| {
            let Ok(rows) = rows.await else { return };
            let _ = cx.update(|window, cx| {
                let _ = form.update(cx, |form, cx| {
                    form.preview = Some(preview_text(&definition, board_possible, &rows));
                    cx.notify();
                });
                window.refresh();
            });
        }));
        cx.notify();
        window.refresh();
    }

    fn set_display(&mut self, display: Display, window: &mut Window, cx: &mut Context<Self>) {
        self.display = display;
        self.changed(window, cx);
    }

    /// Takes `value` into or out of the filter `filter` chooses.
    fn toggle(&mut self, filter: Filter, value: &str, window: &mut Window, cx: &mut Context<Self>) {
        fn flip<T: PartialEq + Clone>(list: &mut Vec<T>, value: T) {
            if let Some(at) = list.iter().position(|known| *known == value) {
                list.remove(at);
            } else {
                list.push(value);
            }
        }
        let query = &mut self.query;
        match filter {
            Filter::Source => flip(&mut query.sources, value.to_owned()),
            Filter::Container => flip(&mut query.containers, value.to_owned()),
            Filter::Type => {
                if let Some(found) = TYPES.into_iter().find(|known| known.as_str() == value) {
                    flip(&mut query.types, found);
                }
            }
            Filter::State => {
                if let Some(found) = STATES.into_iter().find(|known| known.as_str() == value) {
                    flip(&mut query.states, found);
                }
            }
            Filter::Author => flip(&mut query.authors, value.to_owned()),
            Filter::Bot => {
                let wanted = value == "bots";
                query.bot = (query.bot != Some(wanted)).then_some(wanted);
            }
            Filter::Label => flip(&mut query.labels, value.to_owned()),
            Filter::Reason => {
                if let Some(found) = REASONS.into_iter().find(|known| known.as_str() == value) {
                    flip(&mut query.reasons, found);
                }
            }
            Filter::Care => {
                if let Some(found) = CARES.into_iter().find(|known| known.as_str() == value) {
                    flip(&mut query.cares, found);
                }
            }
            Filter::Column => flip(&mut query.columns, value.to_owned()),
        }
        self.changed(window, cx);
    }

    fn clear_filters(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.query = ViewQuery::default();
        self.changed(window, cx);
    }

    /// The filters set, each as the tag that shows it.
    fn tags(&self) -> Vec<(&'static str, SharedString)> {
        filter_summary(&self.query, &self.setup)
            .into_iter()
            .map(|(kind, said)| (kind, said.into()))
            .collect()
    }

    /// A source kind's name, as its brand writes it.
    fn source_name(&self, kind: &str) -> String {
        source_name(&self.setup, kind)
    }

    /// The filter menu: a submenu per filter that has something to choose, each value checked
    /// when it is chosen; then a way to take them all off.
    fn menu(form: &WeakEntity<Self>, cx: &App) -> Menu {
        let Some(entity) = form.upgrade() else {
            return Menu::new();
        };
        let state = entity.read(cx);
        let mut menu = Menu::new();
        for (filter, values) in state.filter_options() {
            if values.is_empty() {
                continue;
            }
            let submenu = values.into_iter().fold(Menu::new(), |submenu, (value, label, on)| {
                let form = form.clone();
                submenu.item(MenuItem::new(label).checked(on).on_click(move |_, window, cx| {
                    let _ = form.update(cx, |form, cx| form.toggle(filter, &value, window, cx));
                }))
            });
            menu = menu.submenu(filter.title(), Some(filter.icon()), submenu);
        }
        if state.query != ViewQuery::default() {
            let form = form.clone();
            menu =
                menu.separator()
                    .item(MenuItem::new(text("views.form.clear")).icon(IconName::Close).on_click(
                        move |_, window, cx| {
                            let _ = form.update(cx, |form, cx| form.clear_filters(window, cx));
                        },
                    ));
        }
        menu
    }

    /// Each filter, with what it can choose from: each value, its label, whether chosen.
    fn filter_options(&self) -> Vec<FilterOptions> {
        let (query, choices) = (&self.query, &self.choices);
        // What the feeds hold: chosen when the filter has it.
        let found = |values: &[String], chosen: &[String]| -> Vec<(String, SharedString, bool)> {
            values
                .iter()
                .map(|value| (value.clone(), value.clone().into(), chosen.contains(value)))
                .collect()
        };
        let authors = choices
            .authors
            .iter()
            .map(|(author, bot)| {
                let label = if *bot {
                    rust_i18n::t!("views.form.bot_author", author = author).into_owned()
                } else {
                    author.clone()
                };
                (author.clone(), label.into(), query.authors.contains(author))
            })
            .collect();
        let sources = choices
            .sources
            .iter()
            .map(|kind| {
                (
                    kind.clone(),
                    self.source_name(kind).into(),
                    query.sources.contains(kind),
                )
            })
            .collect();
        vec![
            (Filter::Source, sources),
            (Filter::Container, found(&choices.containers, &query.containers)),
            (
                Filter::Type,
                known(&TYPES, &query.types, ItemType::as_str, |name| {
                    text(&format!("views.type.{name}"))
                }),
            ),
            (
                Filter::State,
                known(&STATES, &query.states, ItemState::as_str, |name| {
                    text(&format!("state.{name}"))
                }),
            ),
            (Filter::Author, authors),
            (
                Filter::Bot,
                vec![
                    ("bots".to_owned(), text("views.form.bots"), query.bot == Some(true)),
                    (
                        "people".to_owned(),
                        text("views.form.no_bots"),
                        query.bot == Some(false),
                    ),
                ],
            ),
            (Filter::Label, found(&choices.labels, &query.labels)),
            (
                Filter::Reason,
                known(&REASONS, &query.reasons, Reason::as_str, |name| {
                    text(&format!("views.reason.{name}"))
                }),
            ),
            (
                Filter::Care,
                known(&CARES, &query.cares, Care::as_str, |name| {
                    text(&format!("views.group.care.{name}"))
                }),
            ),
            (Filter::Column, found(&choices.columns, &query.columns)),
        ]
    }
}

/// Every value of `all`: its name, its label, whether among `chosen`.
fn known<T: Copy + PartialEq>(
    all: &[T],
    chosen: &[T],
    name: impl Fn(T) -> &'static str,
    label: impl Fn(&str) -> SharedString,
) -> Vec<(String, SharedString, bool)> {
    all.iter()
        .map(|value| (name(*value).to_owned(), label(name(*value)), chosen.contains(value)))
        .collect()
}

/// A filter, with each value it can choose: the value, its label, whether chosen.
type FilterOptions = (Filter, Vec<(String, SharedString, bool)>);

/// A filter of the menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Filter {
    Source,
    Container,
    Type,
    State,
    Author,
    Bot,
    Label,
    Reason,
    Care,
    Column,
}

impl Filter {
    fn title(self) -> SharedString {
        text(match self {
            Self::Source => "views.form.filter.source",
            Self::Container => "views.form.filter.container",
            Self::Type => "views.form.filter.type",
            Self::State => "views.form.filter.state",
            Self::Author => "views.form.filter.author",
            Self::Bot => "views.form.filter.bot",
            Self::Label => "views.form.filter.label",
            Self::Reason => "views.form.filter.reason",
            Self::Care => "views.form.filter.care",
            Self::Column => "views.form.filter.column",
        })
    }

    /// Its name in ids.
    fn slug(self) -> &'static str {
        match self {
            Self::Source => "source",
            Self::Container => "container",
            Self::Type => "type",
            Self::State => "state",
            Self::Author => "author",
            Self::Bot => "bot",
            Self::Label => "label",
            Self::Reason => "reason",
            Self::Care => "care",
            Self::Column => "column",
        }
    }

    fn icon(self) -> IconName {
        match self {
            Self::Source => IconName::Globe,
            Self::Container => IconName::FolderGit2,
            Self::Type => IconName::GitPullRequest,
            Self::State => IconName::CircleDot,
            Self::Author => IconName::CircleUser,
            Self::Bot => IconName::Bot,
            Self::Label => IconName::Tag,
            Self::Reason => IconName::Inbox,
            Self::Care => IconName::Bell,
            Self::Column => IconName::LayoutDashboard,
        }
    }
}

/// A source kind's name, as its brand writes it.
fn source_name(setup: &Setup, kind: &str) -> String {
    setup
        .kind(kind)
        .map_or_else(|| kind.to_owned(), |known| known.identity().name.to_owned())
}

/// What `query` keeps, but its feeds: a phrase per filter set ("Label: bug or ui"), each with
/// its filter's name in ids (`label`), in the filter menu's order.
#[must_use]
pub fn filter_summary(query: &ViewQuery, setup: &Setup) -> Vec<(&'static str, String)> {
    let mut said = Vec::new();
    let mut add = |filter: Filter, values: Vec<String>| {
        if !values.is_empty() {
            let values = values.join(&text("views.form.or"));
            said.push((
                filter.slug(),
                rust_i18n::t!("views.form.tag", filter = filter.title(), values = values).into_owned(),
            ));
        }
    };
    add(
        Filter::Source,
        query.sources.iter().map(|kind| source_name(setup, kind)).collect(),
    );
    add(Filter::Container, query.containers.clone());
    add(
        Filter::Type,
        query.types.iter().map(|t| type_name(*t).to_string()).collect(),
    );
    add(
        Filter::State,
        query
            .states
            .iter()
            .map(|state| text(&format!("state.{}", state.as_str())).to_string())
            .collect(),
    );
    add(Filter::Author, query.authors.clone());
    add(
        Filter::Bot,
        query
            .bot
            .map(|bot| text(if bot { "views.form.bots" } else { "views.form.no_bots" }).to_string())
            .into_iter()
            .collect(),
    );
    add(Filter::Label, query.labels.clone());
    add(
        Filter::Reason,
        query
            .reasons
            .iter()
            .map(|reason| text(&format!("views.reason.{}", reason.as_str())).to_string())
            .collect(),
    );
    add(
        Filter::Care,
        query
            .cares
            .iter()
            .map(|care| text(&format!("views.group.care.{}", care.as_str())).to_string())
            .collect(),
    );
    add(Filter::Column, query.columns.clone());
    said
}

/// A type's name, for the filter.
fn type_name(item_type: ItemType) -> SharedString {
    text(&format!("views.type.{}", item_type.as_str()))
}

/// How many items `definition` keeps now (`rows`), by its groups; that a board needs a board
/// feed, when none is checked.
fn preview_text(
    definition: &ViewDefinition,
    board_possible: bool,
    rows: &[gargouille_engine::ViewRow],
) -> SharedString {
    let facts: Vec<&InboxRow> = rows.iter().map(|row| &row.row).collect();
    let all: Vec<usize> = (0..facts.len()).collect();
    let groups: Vec<String> = grouped(definition.group_by, false, &facts, &all)
        .into_iter()
        .map(|part| {
            rust_i18n::t!(
                "views.form.preview.group",
                group = part.title,
                count = part.members.len()
            )
            .into_owned()
        })
        .collect();
    let groups = groups.join(&text("views.list_separator"));
    let count = facts.len();
    match (count, board_possible) {
        (0, true) => text("views.form.preview.none"),
        (0, false) => text("views.form.preview.none.no_board"),
        (_, true) => rust_i18n::t!("views.form.preview", count = count, groups = groups)
            .into_owned()
            .into(),
        (_, false) => rust_i18n::t!("views.form.preview.no_board", count = count, groups = groups)
            .into_owned()
            .into(),
    }
}

/// What the dialog opens on.
pub struct FormOpening {
    /// The groups the user's views are in, to choose from.
    pub places: Vec<String>,
    /// The view of the user's edited; `None`: a new one.
    pub editing: Option<i64>,
    /// What its fields say first (a view edited or duplicated); `None`: nothing yet.
    pub start: Option<ViewDefinition>,
    /// What is done with the view once stored.
    pub done: FormDone,
}

impl std::fmt::Debug for FormOpening {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FormOpening")
            .field("places", &self.places)
            .field("editing", &self.editing)
            .field("start", &self.start)
            .finish_non_exhaustive()
    }
}

/// The "Group by" choices, `by` chosen.
fn group_by_state(by: GroupBy, window: &mut Window, cx: &mut App) -> Entity<SelectState<SearchableVec<Choice>>> {
    cx.new(|cx| {
        let choices: Vec<Choice> = GroupBy::ALL
            .into_iter()
            .map(|by| Choice {
                value: by.as_str().into(),
                title: text(&format!("views.form.group.{}", by.as_str())),
            })
            .collect();
        let at = GroupBy::ALL
            .iter()
            .position(|known| *known == by)
            .or_else(|| GroupBy::ALL.iter().position(|known| *known == GroupBy::default()))
            .unwrap_or_default();
        SelectState::new(SearchableVec::new(choices), Some(IndexPath::new(at)), window, cx)
    })
}

/// The "In" choices: the groups `places` (and `place`, chosen), then a new group.
fn place_state(
    mut places: Vec<String>,
    place: &str,
    window: &mut Window,
    cx: &mut App,
) -> Entity<SelectState<SearchableVec<Choice>>> {
    if !places.iter().any(|known| known == place) {
        places.insert(0, place.to_owned());
    }
    let at = places.iter().position(|known| known == place).unwrap_or_default();
    cx.new(|cx| {
        let mut choices: Vec<Choice> = places
            .iter()
            .map(|place| Choice {
                value: place.clone().into(),
                title: place.clone().into(),
            })
            .collect();
        choices.push(Choice {
            value: NEW_PLACE.into(),
            title: text("views.form.new_place"),
        });
        SelectState::new(SearchableVec::new(choices), Some(IndexPath::new(at)), window, cx)
    })
}

/// The feeds as the dialog shows them: `connection · name`, their source's mark.
fn feeds_shown(setup: &Setup, choices: &ViewChoices, checked: &[String]) -> Vec<FeedShown> {
    // A feed it reads that is no longer configured: shown checked, so it can be let go.
    let removed = checked
        .iter()
        .filter(|id| !choices.feeds.iter().any(|choice| &choice.feed.id == *id))
        .map(|id| FeedShown {
            id: id.clone(),
            label: rust_i18n::t!("views.form.feed_removed", feed = id).into_owned().into(),
            source: None,
            board: false,
        });
    choices
        .feeds
        .iter()
        .map(|choice| {
            let kind = choice.kind.as_deref().and_then(|kind| setup.kind(kind));
            let label = choice.feed.name.clone().unwrap_or_else(|| {
                kind.and_then(|kind| {
                    kind.feed_kinds()
                        .iter()
                        .find(|known| known.id == choice.feed.kind)
                        .map(|known| known.label.to_owned())
                })
                .unwrap_or_else(|| choice.feed.kind.clone())
            });
            FeedShown {
                id: choice.feed.id.clone(),
                label: format!("{} · {label}", choice.feed.connection).into(),
                source: kind.map(|kind| kind.identity()),
                board: choice.board,
            }
        })
        .chain(removed)
        .collect()
}

impl ViewForm {
    /// The dialog's state, as `start` says; what the filters choose from is read meanwhile.
    fn new(
        engine: &Arc<Engine>,
        setup: &Arc<Setup>,
        editing: Option<i64>,
        start: ViewDefinition,
        places: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let name = cx.new(|cx| InputState::new(window, cx).default_value(start.name.clone()));
        let group_by = group_by_state(start.group_by, window, cx);
        let place = place_state(places, &start.place, window, cx);
        let new_place = cx.new(|cx| InputState::new(window, cx).placeholder(text("views.form.new_place.placeholder")));
        let subscriptions = vec![
            cx.subscribe_in(&name, window, |form: &mut Self, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::Change) && form.name_error.is_some() {
                    form.name_error = None;
                    cx.notify();
                    window.refresh();
                }
            }),
            cx.subscribe_in(
                &group_by,
                window,
                |form: &mut Self, _, event: &SelectEvent<SearchableVec<Choice>>, window, cx| {
                    if matches!(event, SelectEvent::Confirm(_)) {
                        form.changed(window, cx);
                    }
                },
            ),
            cx.subscribe_in(
                &place,
                window,
                |form: &mut Self, _, event: &SelectEvent<SearchableVec<Choice>>, window, cx| {
                    if matches!(event, SelectEvent::Confirm(_)) {
                        form.place_error = None;
                        if form.new_place_chosen(cx) {
                            let focus = form.new_place.read(cx).focus_handle(cx);
                            window.focus(&focus, cx);
                        }
                        cx.notify();
                        window.refresh();
                    }
                },
            ),
        ];
        // What the filters choose from: read once, then what it keeps.
        let read = engine.view_choices();
        let choosing = cx.spawn_in(window, async move |form, cx| {
            let read = read.await;
            let _ = form.update_in(cx, |form, window, cx| {
                match read {
                    Ok(choices) => {
                        form.choices = choices;
                        form.choices_read = true;
                    }
                    Err(error) => {
                        tracing::warn!("cannot read what a view chooses from: {error}");
                        form.error = Some(text("views.form.choices_failed"));
                    }
                }
                form.feeds_shown = feeds_shown(&form.setup, &form.choices, &form.feeds);
                form.changed(window, cx);
            });
        });
        Self {
            engine: Arc::clone(engine),
            setup: Arc::clone(setup),
            editing,
            name,
            choices: ViewChoices::default(),
            choices_read: false,
            feeds_shown: Vec::new(),
            feeds: start.query.feeds.clone(),
            query: ViewQuery {
                feeds: Vec::new(),
                ..start.query
            },
            group_by,
            display: start.display,
            place,
            new_place,
            name_error: None,
            place_error: None,
            error: None,
            preview: None,
            previewing: None,
            _choosing: choosing,
            saving: None,
            _subscriptions: subscriptions,
        }
    }
}

/// Opens the dialog as `opening` says: a new view, or a view of the user's edited.
pub fn open_view_form(
    engine: &Arc<Engine>,
    setup: &Arc<Setup>,
    opening: FormOpening,
    window: &mut Window,
    cx: &mut App,
) {
    let FormOpening {
        places,
        editing,
        start,
        done,
    } = opening;
    let start = start.unwrap_or_else(|| ViewDefinition {
        name: String::new(),
        place: places
            .first()
            .cloned()
            .unwrap_or_else(|| text("views.form.default_place").to_string()),
        query: ViewQuery::default(),
        group_by: GroupBy::State,
        display: Display::List,
    });
    let form = cx.new(|cx| ViewForm::new(engine, setup, editing, start, places, window, cx));
    let editing = editing.is_some();
    let name = form.read(cx).name.clone();
    open_dialog(window, cx, move |_, cx| {
        let (body, submit_form, done) = (form.clone(), form.clone(), Rc::clone(&done));
        let action = match (editing, form.read(cx).saving.is_some()) {
            (_, true) => "views.form.saving",
            (true, false) => "views.form.save",
            (false, false) => "views.form.create",
        };
        Dialog::new(text(if editing {
            "views.form.edit_title"
        } else {
            "views.form.title"
        }))
        .width(Width::Sheet)
        .body(move |_, cx| render(&body, cx))
        .action(text("dialog.cancel"), false, |_, _, _| {})
        .checked_action(text(action), true, move |_, window, cx| {
            submit(&submit_form, Rc::clone(&done), window, cx);
            false
        })
    });
    let focus = name.read(cx).focus_handle(cx);
    window.focus(&focus, cx);
}

/// Stores the view as the dialog says; closes it once stored and hands the view to `done`, or
/// says what is wrong where it belongs.
fn submit(form: &Entity<ViewForm>, done: FormDone, window: &mut Window, cx: &mut App) {
    let (definition, editing, engine, new_place) = {
        let state = form.read(cx);
        if state.saving.is_some() {
            return;
        }
        (
            state.definition(cx),
            state.editing,
            Arc::clone(&state.engine),
            state.new_place_chosen(cx),
        )
    };
    let name_error = definition.name.is_empty().then(|| text("views.form.no_name"));
    let place_error = (new_place && definition.place.is_empty()).then(|| text("views.form.no_place"));
    if name_error.is_some() || place_error.is_some() {
        form.update(cx, |form, cx| {
            form.name_error = name_error;
            form.place_error = place_error;
            cx.notify();
        });
        window.refresh();
        return;
    }
    let weak = form.downgrade();
    let task = window.spawn(cx, async move |cx| {
        let stored = match editing {
            Some(id) => engine
                .edit_view(id, definition)
                .await
                .map(|found| found.then_some(ViewId::Saved(id))),
            None => engine.add_view(definition).await.map(Some),
        };
        let _ = cx.update(|window, cx| {
            let _ = weak.update(cx, |form, cx| {
                form.saving = None;
                match &stored {
                    Ok(Some(_)) => {}
                    Ok(None) => form.error = Some(text("views.form.gone")),
                    Err(error) => {
                        tracing::warn!("cannot store the view: {error}");
                        form.error = Some(text(match error {
                            gargouille_engine::Error::View(_) => "views.form.invalid",
                            _ => "views.form.not_saved",
                        }));
                    }
                }
                cx.notify();
            });
            if let Ok(Some(id)) = stored {
                close_dialog(window, cx);
                done(id, window, cx);
            }
            window.refresh();
        });
    });
    form.update(cx, |form, cx| {
        form.name_error = None;
        form.place_error = None;
        form.error = None;
        form.saving = Some(task);
        cx.notify();
    });
    window.refresh();
}

/// The display stored, `chosen` in the dialog: a list when no board feed is checked, once the
/// feeds are `known`.
fn display_to_store(chosen: Display, known: bool, board_possible: bool) -> Display {
    if known && !board_possible {
        Display::List
    } else {
        chosen
    }
}

/// One beside the other, centred on the cross axis.
fn row() -> gpui_kit::Div {
    div().flex().items_center()
}

/// The feeds to check, each with its source's mark.
fn render_feeds(state: &ViewForm, weak: &WeakEntity<ViewForm>) -> gpui_kit::Div {
    state
        .feeds_shown
        .iter()
        .fold(div().flex().flex_col().gap(Space::Xs), |list, feed| {
            let (form, id) = (weak.clone(), feed.id.clone());
            list.child(
                row()
                    .gap(Space::Sm)
                    .child(
                        Checkbox::new(
                            ElementId::Name(format!("view-form-feed-{}", feed.id).into()),
                            feed.label.clone(),
                        )
                        .checked(state.feeds.contains(&feed.id))
                        .on_change(move |on, window, cx| {
                            let _ = form.update(cx, |form, cx| form.toggle_feed(&id, *on, window, cx));
                        }),
                    )
                    .children(feed.source.map(|source| {
                        SourceMark::new(
                            ElementId::Name(format!("view-form-feed-mark-{}", feed.id).into()),
                            source,
                        )
                    })),
            )
        })
}

/// The filters set, as tags, then the menu choosing them.
fn render_filters(state: &ViewForm, weak: &WeakEntity<ViewForm>) -> gpui_kit::Div {
    let menu_form = weak.clone();
    state
        .tags()
        .into_iter()
        .fold(row().flex_wrap().gap(Space::Xs), |tags, (kind, said)| {
            tags.child(Tag::new(ElementId::Name(format!("view-form-tag-{kind}").into()), said).size(ControlSize::Sm))
        })
        .child(DropdownMenu::new(
            Button::new("view-form-filter", text("views.form.filter"))
                .leading_icon(IconName::Plus)
                .variant(ButtonVariant::Ghost)
                .size(ControlSize::Sm),
            move |_, cx| ViewForm::menu(&menu_form, cx),
        ))
}

/// List or board: a board when a board feed is checked.
fn render_show(state: &ViewForm, weak: &WeakEntity<ViewForm>) -> ToggleGroup {
    let board_possible = state.board_possible();
    let board = board_possible && state.display == Display::Board;
    let show_form = weak.clone();
    ToggleGroup::new("view-form-show", text("views.form.show"))
        .single(true)
        .segmented(true)
        .outline(true)
        .on_click(move |pressed: &Vec<bool>, window, cx| {
            let display = if pressed.get(1).copied().unwrap_or(false) {
                Display::Board
            } else {
                Display::List
            };
            let _ = show_form.update(cx, |form, cx| form.set_display(display, window, cx));
            window.refresh();
        })
        .child(Toggle::new("view-form-show-list", text("views.form.show.list")).checked(!board))
        .child(
            Toggle::new("view-form-show-board", text("views.form.show.board"))
                .checked(board)
                .disabled(!board_possible),
        )
}

fn render(form: &Entity<ViewForm>, cx: &App) -> AnyElement {
    let state = form.read(cx);
    let weak = form.downgrade();
    let (feeds, filters, show) = (
        render_feeds(state, &weak),
        render_filters(state, &weak),
        render_show(state, &weak),
    );
    let new_place = state.new_place_chosen(cx);
    div()
        .flex()
        .flex_col()
        .gap(Space::Lg)
        .child(
            Field::new("view-form-name", text("views.form.name"))
                .error(state.name_error.clone())
                .control(Input::new("view-form-name-input", &state.name, text("views.form.name"))),
        )
        .child(
            Field::new("view-form-from", text("views.form.from"))
                .description(text("views.form.from.description"))
                .control(feeds),
        )
        .child(Field::new("view-form-only", text("views.form.only")).control(filters))
        .child(
            row()
                .items_start()
                .gap(Space::Md)
                .child(
                    Field::new("view-form-group", text("views.form.group_by"))
                        .flex_1()
                        .control(Select::new(
                            "view-form-group-select",
                            &state.group_by,
                            text("views.form.group_by"),
                        )),
                )
                .child(Field::new("view-form-show-field", text("views.form.show")).control(show))
                .child(
                    Field::new("view-form-place", text("views.form.place"))
                        .flex_1()
                        .error(state.place_error.clone())
                        .control(
                            div()
                                .flex()
                                .flex_col()
                                .gap(Space::Sm)
                                .child(Select::new(
                                    "view-form-place-select",
                                    &state.place,
                                    text("views.form.place"),
                                ))
                                .when(new_place, |column| {
                                    column.child(Input::new(
                                        "view-form-place-input",
                                        &state.new_place,
                                        text("views.form.new_place.name"),
                                    ))
                                }),
                        ),
                ),
        )
        .children(
            state
                .preview
                .clone()
                .map(|said| Label::secondary(said).id("view-form-preview")),
        )
        .children(state.error.clone().map(|error| {
            // Found by its id and named by its words: the design system's alert is neither.
            div()
                .id("view-form-problem")
                .test_support()
                .role(Role::Alert)
                .aria_label(error.clone())
                .child(Alert::new("view-form-problem-alert", AlertVariant::Destructive, error))
        }))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_board_stays_a_board_until_the_feeds_are_known() {
        assert_eq!(
            display_to_store(Display::Board, false, false),
            Display::Board,
            "the feeds not read yet (or not read at all): as it was"
        );
        assert_eq!(display_to_store(Display::Board, true, true), Display::Board);
        assert_eq!(
            display_to_store(Display::Board, true, false),
            Display::List,
            "no board feed checked: a list"
        );
        assert_eq!(display_to_store(Display::List, true, true), Display::List);
    }
}
