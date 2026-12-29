//! Views: queries over what the feeds bring, each kept by the app in its own tab.
//!
//! The built-in views keep the items by why a feed brought them ([`Reason`]): the reviews asked
//! of the user, what they wrote, what is assigned to them; open (or draft) and not marked done.
//! Each list feed the user configured (a feed whose kind says it is no event,
//! [`FeedKind::event`](gargouille_source::FeedKind::event): a search, an assigned list, a board)
//! is a view of its own: its items, the newest first; a board's
//! ([`FeedKind::board`](gargouille_source::FeedKind::board)) its cards in the board's order, each
//! with its column. A list feed's items are in views only, never in the inbox (#418). A
//! connection's default views (#420) are lists too, read through the feeds created with it.
//!
//! The user makes views of their own ([`ViewDefinition`]): the feeds one reads, the filters it
//! keeps what passes with ([`ViewQuery`]), how it groups ([`GroupBy`]) and shows ([`Display`])
//! them, stored as user data.

use std::collections::HashMap;
use std::sync::Arc;

use gargouille_model::{Care, ItemKey, ItemState, ItemType, Reason, Timestamp};
use gargouille_source::FeedConfig;
use gargouille_store::{EntryRow, NewView, StoredView};
use serde::{Deserialize, Serialize};

use crate::inbox::{self, InboxRow, merge};
use crate::{Error, Result, Shared};

/// Which view.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ViewId {
    /// The open changes whose review is asked of the user.
    ReviewRequests,
    /// What the user wrote, still open.
    Authored,
    /// What is assigned to the user, still open.
    Assigned,
    /// A list feed's items, by its id (a search, an assigned list).
    List(String),
    /// A board feed's cards, by its id.
    Board(String),
    /// A view the user made, by its id.
    Saved(i64),
}

impl ViewId {
    /// The built-in views, in the order they are listed.
    pub const BUILT_IN: [Self; 3] = [Self::ReviewRequests, Self::Authored, Self::Assigned];

    /// The reason a feed gives an item that a built-in view keeps; `None` for a feed's view.
    #[must_use]
    pub fn reason(&self) -> Option<Reason> {
        match self {
            Self::ReviewRequests => Some(Reason::ReviewRequested),
            Self::Authored => Some(Reason::Author),
            Self::Assigned => Some(Reason::Assigned),
            Self::List(_) | Self::Board(_) | Self::Saved(_) => None,
        }
    }

    /// The feed whose view it is, by its id; `None` for a built-in view.
    #[must_use]
    pub fn feed(&self) -> Option<&str> {
        match self {
            Self::List(feed) | Self::Board(feed) => Some(feed),
            Self::ReviewRequests | Self::Authored | Self::Assigned | Self::Saved(_) => None,
        }
    }
}

/// A view, as the Views place lists it.
#[derive(Debug, Clone, PartialEq)]
pub struct ViewInfo {
    /// Which.
    pub id: ViewId,
    /// For a list or a board, its feed: what it reads, through which connection, under which
    /// name.
    pub feed: Option<FeedConfig>,
    /// For a view the user made, what it is.
    pub saved: Option<ViewDefinition>,
    /// For a view the user made, the feeds it reads that are no longer configured.
    pub missing_feeds: Vec<String>,
    /// How many items it keeps now.
    pub count: usize,
    /// For a list its connection gives with no setup, that default view's id
    /// ([`gargouille_source::DefaultView::id`], #420): the user may hide it.
    pub default_view: Option<&'static str>,
}

/// Where an item is on a board.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoardCard {
    /// Its column, when the board placed it in one.
    pub status: Option<String>,
    /// That column's colour, as the source names it.
    pub color: Option<String>,
    /// Its place in the board's order.
    pub position: Option<u32>,
}

/// An item a view keeps.
#[derive(Debug, Clone, PartialEq)]
pub struct ViewRow {
    /// The item, as the inbox has it (merged across its feeds).
    pub row: InboxRow,
    /// Its card, in a board's view.
    pub card: Option<BoardCard>,
}

/// The list feeds of the configuration, in its order, each as its view: a board's, or a list's.
fn lists(shared: &Shared) -> Vec<(ViewId, FeedConfig)> {
    shared
        .sources
        .feeds
        .iter()
        .filter_map(|feed| {
            let kind = shared.feed_kind(feed)?;
            if kind.event {
                return None;
            }
            let id = if kind.board {
                ViewId::Board(feed.id.clone())
            } else {
                ViewId::List(feed.id.clone())
            };
            Some((id, feed.clone()))
        })
        .collect()
}

/// The board feeds of the configuration, in its order.
fn boards(shared: &Shared) -> Vec<FeedConfig> {
    lists(shared)
        .into_iter()
        .filter_map(|(id, feed)| matches!(id, ViewId::Board(_)).then_some(feed))
        .collect()
}

/// Why each item is in the feeds: every reason any of its entries gives.
fn reasons(entries: &[EntryRow]) -> HashMap<&ItemKey, Vec<Reason>> {
    let mut reasons: HashMap<&ItemKey, Vec<Reason>> = HashMap::new();
    for entry in entries {
        if let Some(reason) = entry.row.reason {
            reasons.entry(&entry.row.item.key).or_default().push(reason);
        }
    }
    reasons
}

/// Whether built-in view `id` keeps `row`, which its feeds bring for `reasons`: one of them is
/// the view's, and the item is still open (or a draft, or not known yet) and not marked done.
fn keeps(id: &ViewId, row: &InboxRow, reasons: Option<&Vec<Reason>>) -> bool {
    let Some(reason) = id.reason() else {
        return false;
    };
    !row.done && row.item.state.may_be_open() && reasons.is_some_and(|reasons| reasons.contains(&reason))
}

/// The items of list feed `feed` among `entries`, each with its item merged across its feeds
/// (`rows`), the newest first.
fn listed(feed: &str, entries: &[EntryRow], rows: &HashMap<ItemKey, InboxRow>) -> Vec<ViewRow> {
    entries
        .iter()
        .filter(|entry| entry.feed == feed)
        .filter_map(|entry| {
            Some(ViewRow {
                row: rows.get(&entry.row.item.key)?.clone(),
                card: None,
            })
        })
        .collect()
}

/// The cards of board feed `feed` among `entries`, each with its item merged across its feeds
/// (`rows`), in the board's order: by position, those without one last.
fn cards(feed: &str, entries: &[EntryRow], rows: &HashMap<ItemKey, InboxRow>) -> Vec<ViewRow> {
    let mut cards: Vec<ViewRow> = entries
        .iter()
        .filter(|entry| entry.feed == feed)
        .filter_map(|entry| {
            let row = rows.get(&entry.row.item.key)?.clone();
            Some(ViewRow {
                row,
                card: Some(BoardCard {
                    status: entry.row.board_status.clone(),
                    color: entry.row.board_color.clone(),
                    position: entry.row.position,
                }),
            })
        })
        .collect();
    // Stable: cards at the same place keep the newest first.
    cards.sort_by_key(|card| card.card.as_ref().and_then(|card| card.position).unwrap_or(u32::MAX));
    cards
}

/// The views with their counts: the built-in ones, then each list feed's (a board's too).
/// The views with their counts, of the feeds' `entries`, `rows` (those entries merged per item)
/// and the views the user made (`saved`), all read together.
pub(crate) fn list_of(
    shared: &Shared,
    entries: &[EntryRow],
    rows: &[InboxRow],
    saved: &[(i64, ViewDefinition)],
) -> Vec<ViewInfo> {
    let why = reasons(entries);
    let mut views: Vec<ViewInfo> = ViewId::BUILT_IN
        .into_iter()
        .map(|id| {
            let count = rows
                .iter()
                .filter(|row| keeps(&id, row, why.get(&row.item.key)))
                .count();
            ViewInfo {
                id,
                feed: None,
                saved: None,
                missing_feeds: Vec::new(),
                count,
                default_view: None,
            }
        })
        .collect();
    for (id, feed) in lists(shared) {
        let count = entries.iter().filter(|entry| entry.feed == feed.id).count();
        views.push(ViewInfo {
            id,
            default_view: shared.default_view(&feed).map(|view| view.id),
            feed: Some(feed),
            saved: None,
            missing_feeds: Vec::new(),
            count,
        });
    }
    let cards = Cards::new(shared, entries);
    for (id, definition) in saved {
        let count = kept(definition, &cards, rows).count();
        views.push(ViewInfo {
            id: ViewId::Saved(*id),
            feed: None,
            missing_feeds: cards.missing(&definition.query),
            saved: Some(definition.clone()),
            count,
            default_view: None,
        });
    }
    views
}

/// What view `id` keeps, in its order: the newest first for a built-in view and a list, the
/// board's order for a board. A list or a board that is not configured as such keeps nothing.
/// Of the feeds' `entries`, `merged` (those entries merged per item)
/// and the views the user made (`saved`), all read together; their pictures still to be found
/// ([`inbox::with_pictures`]).
pub(crate) fn rows_of(
    shared: &Shared,
    id: &ViewId,
    entries: &[EntryRow],
    merged: Vec<InboxRow>,
    saved: &[(i64, ViewDefinition)],
) -> Vec<ViewRow> {
    if let ViewId::Saved(saved_id) = id {
        let Some((_, definition)) = saved.iter().find(|(id, _)| id == saved_id) else {
            return Vec::new();
        };
        return kept_rows(definition, &Cards::new(shared, entries), &merged);
    }
    if let Some(feed) = id.feed() {
        if !lists(shared).iter().any(|(list, _)| list == id) {
            return Vec::new();
        }
        let rows = merged.into_iter().map(|row| (row.item.key.clone(), row)).collect();
        return match id {
            ViewId::Board(_) => cards(feed, entries, &rows),
            _ => listed(feed, entries, &rows),
        };
    }
    let why = reasons(entries);
    merged
        .into_iter()
        .filter(|row| keeps(id, row, why.get(&row.item.key)))
        .map(|row| ViewRow { row, card: None })
        .collect()
}

/// What a view of the user's keeps: an item passes when each filter given lets it (any of a
/// filter's values does); a filter left empty lets everything.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ViewQuery {
    /// The feeds it reads, by id; none: every feed.
    pub feeds: Vec<String>,
    /// The sources, by kind (`github`).
    pub sources: Vec<String>,
    /// The repositories or projects, as their source writes them (`acme/widget`, `KAFKA`).
    pub containers: Vec<String>,
    /// The types.
    pub types: Vec<ItemType>,
    /// The states.
    pub states: Vec<ItemState>,
    /// Who opened them.
    pub authors: Vec<String>,
    /// Whether their author is a bot; `None`: either.
    pub bot: Option<bool>,
    /// Their labels: one of them is enough.
    pub labels: Vec<String>,
    /// Why a feed brought them: one of their reasons is enough.
    pub reasons: Vec<Reason>,
    /// Whether they need the user.
    pub cares: Vec<Care>,
    /// A board's columns they are in.
    pub columns: Vec<String>,
}

/// How a view of the user's puts its items in groups.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GroupBy {
    /// Whether they need the user.
    Care,
    /// Their state: ready (or open), then drafts, then the others.
    #[default]
    State,
    /// Their repository or project.
    Container,
    /// Who opened them: the user's, then each author's, the bots' last.
    Author,
    /// Their labels: an item is in each of its labels' groups.
    Label,
    /// Why a feed brought them.
    Reason,
}

impl GroupBy {
    /// Every way, in the order the dialog offers them.
    pub const ALL: [Self; 6] = [
        Self::Care,
        Self::State,
        Self::Container,
        Self::Author,
        Self::Label,
        Self::Reason,
    ];

    /// Its name, as stored.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Care => "care",
            Self::State => "state",
            Self::Container => "container",
            Self::Author => "author",
            Self::Label => "label",
            Self::Reason => "reason",
        }
    }
}

/// How a view of the user's shows its items.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Display {
    /// A list, in groups.
    #[default]
    List,
    /// A board, in the columns of the board feeds it reads.
    Board,
}

/// A view the user made: its name, where it is listed, what it keeps, how it shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ViewDefinition {
    /// What it is called.
    pub name: String,
    /// The group of the Views place it is listed in.
    pub place: String,
    /// What it keeps.
    pub query: ViewQuery,
    /// How a list of it is grouped.
    pub group_by: GroupBy,
    /// A list, or a board.
    pub display: Display,
}

/// The version of a stored [`ViewDefinition`]: required, a later one is not read.
const DEFINITION_VERSION: u32 = 1;

/// A [`ViewDefinition`] as stored, but its name and place (columns of their own).
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Stored {
    version: u32,
    query: ViewQuery,
    group_by: GroupBy,
    display: Display,
}

impl ViewDefinition {
    /// A view `name`, listed in `place`, as `definition` (its stored JSON) says.
    ///
    /// # Errors
    ///
    /// When `definition` does not read, says no version, or a version this one does not know.
    pub fn from_stored(name: &str, place: &str, definition: &str) -> Result<Self> {
        let stored: Stored = serde_json::from_str(definition)
            .map_err(|error| Error::View(format!("{name:?} does not read: {error}")))?;
        if stored.version != DEFINITION_VERSION {
            return Err(Error::View(format!(
                "{name:?} is of version {}, this one reads {DEFINITION_VERSION}",
                stored.version
            )));
        }
        Ok(Self {
            name: name.to_owned(),
            place: place.to_owned(),
            query: stored.query,
            group_by: stored.group_by,
            display: stored.display,
        })
    }

    /// What is stored of it, but its name and place.
    ///
    /// # Panics
    ///
    /// Never: a definition is always JSON.
    #[must_use]
    pub fn to_stored(&self) -> String {
        serde_json::to_string(&Stored {
            version: DEFINITION_VERSION,
            query: self.query.clone(),
            group_by: self.group_by,
            display: self.display,
        })
        .expect("a definition is always JSON")
    }

    /// It, to store: its name and place trimmed, neither empty.
    fn to_new(&self) -> Result<NewView> {
        let (name, place) = (self.name.trim(), self.place.trim());
        if name.is_empty() {
            return Err(Error::View("a view needs a name".into()));
        }
        if place.is_empty() {
            return Err(Error::View(format!("{name:?} needs a group to be listed in")));
        }
        Ok(NewView {
            name: name.to_owned(),
            place: place.to_owned(),
            definition: self.to_stored(),
        })
    }
}

/// A feed a view can read.
#[derive(Debug, Clone, PartialEq)]
pub struct FeedChoice {
    /// The feed.
    pub feed: FeedConfig,
    /// The source kind of its connection (`github`).
    pub kind: Option<String>,
    /// Whether it is a board: a view reading it can show its columns.
    pub board: bool,
}

/// What a view's filters can choose from: what is configured and what the feeds hold now.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ViewChoices {
    /// The feeds, in the configuration's order.
    pub feeds: Vec<FeedChoice>,
    /// The sources' kinds of the connections, each once, in order.
    pub sources: Vec<String>,
    /// The repositories or projects, sorted.
    pub containers: Vec<String>,
    /// Who opened the items, and whether a bot, sorted by name.
    pub authors: Vec<(String, bool)>,
    /// The labels, sorted.
    pub labels: Vec<String>,
    /// The boards' columns, in the boards' order.
    pub columns: Vec<String>,
}

/// What the views the user made (`stored`) are, in the order they were made; one that does not
/// read is left out (and said in the log).
pub(crate) fn definitions(stored: Vec<StoredView>) -> Vec<(i64, ViewDefinition)> {
    stored
        .into_iter()
        .filter_map(
            |view| match ViewDefinition::from_stored(&view.name, &view.place, &view.definition) {
                Ok(definition) => Some((view.id, definition)),
                Err(error) => {
                    tracing::warn!("view {} is left out: {error}", view.id);
                    None
                }
            },
        )
        .collect()
}

/// Whether `row`, with its `card`, passes `query`.
fn passes(query: &ViewQuery, row: &InboxRow, card: Option<&BoardCard>) -> bool {
    fn any<T: PartialEq>(wanted: &[T], has: impl FnOnce(&[T]) -> bool) -> bool {
        wanted.is_empty() || has(wanted)
    }
    let item = &row.item;
    !row.done
        && any(&query.sources, |sources| {
            sources.iter().any(|kind| kind == item.key.kind())
        })
        && any(&query.containers, |containers| {
            containers.contains(&crate::container(&item.key).path)
        })
        && any(&query.types, |types| types.contains(&item.item_type))
        && any(&query.states, |states| states.contains(&item.state))
        && any(&query.authors, |authors| {
            item.author.as_ref().is_some_and(|author| authors.contains(author))
        })
        && query.bot.is_none_or(|bot| bot == item.author_is_bot)
        && any(&query.labels, |labels| {
            item.labels.iter().any(|label| labels.contains(&label.name))
        })
        && any(&query.reasons, |reasons| {
            row.reasons.iter().any(|reason| reasons.contains(reason))
        })
        && any(&query.cares, |cares| cares.contains(&row.care))
        && any(&query.columns, |columns| {
            card.and_then(|card| card.status.as_ref())
                .is_some_and(|status| columns.contains(status))
        })
}

/// Each board feed's cards, by item: what a view of the user's reading a board gives its items.
struct Cards<'a> {
    /// The board feeds configured.
    boards: Vec<String>,
    /// The feeds configured.
    configured: Vec<&'a str>,
    by_item: HashMap<&'a ItemKey, Vec<(&'a str, BoardCard)>>,
}

impl<'a> Cards<'a> {
    fn new(shared: &'a Shared, entries: &'a [EntryRow]) -> Self {
        let boards: Vec<String> = boards(shared).into_iter().map(|feed| feed.id).collect();
        let mut by_item: HashMap<&ItemKey, Vec<(&str, BoardCard)>> = HashMap::new();
        for entry in entries.iter().filter(|entry| boards.contains(&entry.feed)) {
            by_item.entry(&entry.row.item.key).or_default().push((
                entry.feed.as_str(),
                BoardCard {
                    status: entry.row.board_status.clone(),
                    color: entry.row.board_color.clone(),
                    position: entry.row.position,
                },
            ));
        }
        let configured = shared.sources.feeds.iter().map(|feed| feed.id.as_str()).collect();
        Self {
            boards,
            configured,
            by_item,
        }
    }

    /// The feeds of `query` no longer configured.
    fn missing(&self, query: &ViewQuery) -> Vec<String> {
        query
            .feeds
            .iter()
            .filter(|feed| !self.configured.contains(&feed.as_str()))
            .cloned()
            .collect()
    }
}

/// What `definition` keeps of the `merged` items, each with its card when a board feed it reads
/// holds it: newest first, or in the boards' order for a board. A feed no longer configured is
/// left out; with none of its feeds left, it keeps nothing (not every feed).
fn kept<'a>(
    definition: &'a ViewDefinition,
    cards: &'a Cards<'a>,
    merged: &'a [InboxRow],
) -> impl Iterator<Item = (&'a InboxRow, Option<&'a BoardCard>)> + 'a {
    let query = &definition.query;
    let feeds: Vec<&str> = query
        .feeds
        .iter()
        .map(String::as_str)
        .filter(|feed| cards.configured.contains(feed))
        .collect();
    let none_left = !query.feeds.is_empty() && feeds.is_empty();
    let boards: Vec<&str> = cards
        .boards
        .iter()
        .map(String::as_str)
        .filter(|board| feeds.is_empty() || feeds.contains(board))
        .collect();
    merged.iter().filter(move |_| !none_left).filter_map(move |row| {
        let card = cards.by_item.get(&row.item.key).and_then(|cards| {
            cards
                .iter()
                .find(|(feed, _)| boards.contains(feed))
                .map(|(_, card)| card)
        });
        let feeds_pass = feeds.is_empty() || row.feeds.iter().any(|feed| feeds.contains(&feed.as_str()));
        (feeds_pass && passes(&definition.query, row, card)).then_some((row, card))
    })
}

/// What `definition` keeps, as rows.
fn kept_rows(definition: &ViewDefinition, cards: &Cards<'_>, merged: &[InboxRow]) -> Vec<ViewRow> {
    let mut rows: Vec<ViewRow> = kept(definition, cards, merged)
        .map(|(row, card)| ViewRow {
            row: row.clone(),
            card: card.cloned(),
        })
        .collect();
    if definition.display == Display::Board {
        // Stable: cards at the same place keep the newest first.
        rows.sort_by_key(|row| row.card.as_ref().and_then(|card| card.position).unwrap_or(u32::MAX));
    }
    rows
}

/// What `definition` would keep now, before it is stored.
pub(crate) async fn preview(shared: &Shared, definition: &ViewDefinition) -> Result<Vec<ViewRow>> {
    let (entries, known) = inbox::entries(shared).await?;
    let merged = merge(entries.clone(), &known);
    Ok(kept_rows(definition, &Cards::new(shared, &entries), &merged))
}

/// What a view's filters can choose from.
pub(crate) async fn choices(shared: &Shared) -> Result<ViewChoices> {
    let (entries, _) = inbox::entries(shared).await?;
    let boards: Vec<String> = boards(shared).into_iter().map(|feed| feed.id).collect();
    let feeds = shared
        .sources
        .feeds
        .iter()
        .map(|feed| FeedChoice {
            board: boards.contains(&feed.id),
            kind: shared
                .sources
                .connections
                .iter()
                .find(|connection| connection.id == feed.connection)
                .map(|connection| connection.kind.clone()),
            feed: feed.clone(),
        })
        .collect();
    let mut sources: Vec<String> = Vec::new();
    for connection in &shared.sources.connections {
        if !sources.contains(&connection.kind) {
            sources.push(connection.kind.clone());
        }
    }
    let mut containers: Vec<String> = entries
        .iter()
        .map(|entry| crate::container(&entry.row.item.key).path)
        .collect();
    containers.sort();
    containers.dedup();
    let mut authors: Vec<(String, bool)> = entries
        .iter()
        .filter_map(|entry| {
            let item = &entry.row.item;
            item.author.clone().map(|author| (author, item.author_is_bot))
        })
        .collect();
    authors.sort();
    authors.dedup_by(|a, b| a.0 == b.0);
    let mut labels: Vec<String> = entries
        .iter()
        .flat_map(|entry| entry.row.item.labels.iter().map(|label| label.name.clone()))
        .collect();
    labels.sort();
    labels.dedup();
    let mut placed: Vec<&EntryRow> = entries.iter().filter(|entry| boards.contains(&entry.feed)).collect();
    placed.sort_by_key(|entry| entry.row.position.unwrap_or(u32::MAX));
    let mut columns: Vec<String> = Vec::new();
    for status in placed.iter().filter_map(|entry| entry.row.board_status.clone()) {
        if !columns.contains(&status) {
            columns.push(status);
        }
    }
    Ok(ViewChoices {
        feeds,
        sources,
        containers,
        authors,
        labels,
        columns,
    })
}

/// Adds `definition`; its id.
pub(crate) async fn add(shared: &Arc<Shared>, definition: &ViewDefinition) -> Result<ViewId> {
    let view = definition.to_new()?;
    let id = shared.write(move |w| w.add_view(&view, Timestamp::now())).await?;
    Ok(ViewId::Saved(id))
}

/// Makes view `id` `definition`; false when it is gone.
pub(crate) async fn edit(shared: &Arc<Shared>, id: i64, definition: &ViewDefinition) -> Result<bool> {
    let view = definition.to_new()?;
    shared.write(move |w| w.edit_view(id, &view, Timestamp::now())).await
}

/// Deletes view `id`; false when it was gone.
pub(crate) async fn delete(shared: &Arc<Shared>, id: i64) -> Result<bool> {
    shared.write(move |w| w.delete_view(id)).await
}
