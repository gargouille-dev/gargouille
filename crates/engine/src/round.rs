//! A frontend's round: everything it shows of the store, read from one state of it (#675).
//!
//! A frontend following the changes reads again, at each batch of them, the lists, the searches
//! and the items it shows. Read one at a time, a write landing between two reads would show an
//! item one way in a list and another in its tab until the next round. A round reads them all in
//! one read of the store ([`gargouille_store::Store::read`]: one transaction, one revision), then
//! builds what each shows off the blocking pool: the rules, the briefs, the pictures kept.
//!
//! It is the one path: the engine's reads of one of these ([`crate::Engine::inbox`],
//! [`crate::Engine::item`], [`crate::Engine::view`]…) are rounds asking for it alone. Each part
//! has its own result: one that fails (a transcript that does not read) leaves the others; the
//! round fails only when the store cannot be read at all (its revision, the feeds' entries).

use gargouille_model::agent::{
    BackgroundWork, SessionKey, SessionSummary, SubagentProgress, Transcript, TranscriptEntry, Window,
};
use gargouille_model::{Container, Item, ItemKey, Revision, Stack};
use gargouille_source::ReferenceContext;
use gargouille_store::EntryRow;

use crate::connections::Snapshot;
use crate::inbox::{self, InboxList, InboxQuery, InboxRow, ItemView, Known, StoredItem};
use crate::palette::{self, PaletteResults};
use crate::session::home;
use crate::views::{self, ViewDefinition, ViewId, ViewInfo, ViewRow};
use crate::{Error, Result, Shared, briefs, stacks};

/// What a round reads; what it leaves empty or `false` is not read.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RoundQuery {
    /// The inbox, as it is shown.
    pub inbox: Option<InboxQuery>,
    /// Searches of the inbox, each read like it.
    pub searches: Vec<InboxQuery>,
    /// The views' list.
    pub views: bool,
    /// The items of these views.
    pub view_rows: Vec<ViewId>,
    /// These items, stored, by their key (what no list holds); never read from a source.
    pub stored_items: Vec<ItemKey>,
    /// What these stacks of changes hold, as last read; never read from a source
    /// ([`crate::Engine::stacks`] does).
    pub stacks: Vec<ItemKey>,
    /// What texts are read against ([`crate::Engine::reference_context`], with no item of their
    /// own).
    pub reference_context: bool,
    /// These items as their panels show them ([`crate::Engine::item`]).
    pub items: Vec<ItemKey>,
    /// The sessions' list ([`crate::Engine::sessions`]).
    pub sessions: bool,
    /// The sub-agents of these sessions ([`crate::Engine::subagents`]).
    pub subagents: Vec<SessionKey>,
    /// These sessions' transcripts, each over its window ([`crate::Engine::session_window`]).
    pub windows: Vec<(SessionKey, Window)>,
    /// What the command palette finds for this text in the store ([`crate::Engine::palette_search`],
    /// without reading a link's item from its source).
    pub palette: Option<String>,
}

/// What a round read, all of it of the store at [`Round::revision`]; each part in its query's
/// order, with its own result.
#[derive(Debug)]
pub struct Round {
    /// The store's revision it was read at: an answer read at an earlier one is older than it.
    pub revision: Revision,
    /// The inbox.
    pub inbox: Option<InboxList>,
    /// Each search's list.
    pub searches: Vec<InboxList>,
    /// The views' list.
    pub views: Option<Result<Vec<ViewInfo>>>,
    /// Each view's items.
    pub view_rows: Vec<(ViewId, Result<Vec<ViewRow>>)>,
    /// The items stored among those asked for by their key.
    pub stored_items: Result<Vec<Item>>,
    /// What the stacks asked for hold: those whose details are stored.
    pub stacks: Result<Vec<(ItemKey, Stack)>>,
    /// What texts are read against.
    pub reference_context: Option<ReferenceContext>,
    /// Each item as its panel shows it; `None` when it is not stored.
    pub items: Vec<(ItemKey, Result<Option<ItemView>>)>,
    /// The sessions' list.
    pub sessions: Option<Result<Vec<SessionSummary>>>,
    /// Each session's sub-agents, with how far each one is.
    pub subagents: Vec<(SessionKey, Result<Vec<SubagentProgress>>)>,
    /// Each session's transcript over its window.
    pub windows: Vec<SessionWindow>,
    /// What the command palette found.
    pub palette: Option<Result<PaletteResults>>,
}

/// A session's transcript, as a round read it.
#[derive(Debug)]
pub struct SessionWindow {
    /// The session.
    pub key: SessionKey,
    /// Its window, as asked.
    pub window: Window,
    /// Its entries in it; `None` when it is not stored.
    pub transcript: Result<Option<Transcript>>,
    /// The entries its background list names, wherever they are in the transcript: the tool
    /// calls and terminals still running (none when it names none, or it is not stored); `None`
    /// when the transcript could not be read.
    pub background: Option<Result<Vec<TranscriptEntry>>>,
    /// Where its texts' bare references (`#12`) are read: the only repository it was started
    /// with; `None` when there is none, or several (no telling which). Never changes.
    pub home: Result<Option<Container>>,
}

/// What the store holds of a round, read in one transaction.
struct StoreState {
    revision: Revision,
    entries: Option<(Vec<EntryRow>, Known)>,
    /// The views the user made, when asked; why they could not be read.
    saved: std::result::Result<Vec<(i64, ViewDefinition)>, String>,
    stored_items: Result<Vec<Item>>,
    stacks: Result<Vec<(ItemKey, Stack)>>,
    items: Vec<(ItemKey, Result<StoredItem>)>,
    sessions: Option<Result<Vec<SessionSummary>>>,
    subagents: Vec<(SessionKey, Result<Vec<SubagentProgress>>)>,
    windows: Vec<SessionWindow>,
    palette: Option<Result<palette::Stored>>,
}

impl RoundQuery {
    /// Whether it reads the feeds' entries: a list, an item, what texts are read against.
    fn reads_entries(&self) -> bool {
        self.inbox.is_some()
            || !self.searches.is_empty()
            || self.views
            || !self.view_rows.is_empty()
            || self.reference_context
            || !self.items.is_empty()
    }

    /// Whether it reads the views the user made.
    fn reads_saved(&self) -> bool {
        self.views || self.view_rows.iter().any(|id| matches!(id, ViewId::Saved(_)))
    }
}

pub(crate) async fn read(shared: &Shared, query: RoundQuery) -> Result<Round> {
    // What the store does not hold, read before it: the connections, how the inbox is sorted.
    let now = shared.connections.now();
    let sorting = if query.inbox.is_some() || !query.searches.is_empty() {
        Some(briefs::Sorting::read(shared, &now).await)
    } else {
        None
    };
    let logins = now.logins();
    // What the palette was asked, read against the source kinds before the store.
    let palette_asked = query.palette.as_deref().map(|text| palette::Asked::read(shared, text));
    let asked = query.clone();
    let asked_palette = palette_asked.clone();
    let hosts: home::Hosts = now.hosts();
    let stored = shared
        .store(move |store| store.read(|r| read_stored(r, &asked, asked_palette.as_ref(), logins, &hosts)))
        .await?;
    let StoreState {
        revision,
        entries,
        saved,
        stored_items,
        stacks,
        items: stored_of_items,
        sessions,
        subagents,
        windows,
        palette: stored_palette,
    } = stored;
    let (entries, known) = entries.unwrap_or_default();
    let unread = |why: &str| Error::View(format!("the views made cannot be read: {why}"));

    let event_entries = if sorting.is_some() {
        inbox::events_only(entries.clone(), &now.event_feeds())
    } else {
        Vec::new()
    };
    let list = |query: &InboxQuery, sorting: &briefs::Sorting| {
        inbox::list(shared, query, sorting, event_entries.clone(), &known)
    };
    let mut inbox_list = match (&query.inbox, &sorting) {
        (Some(query), Some(sorting)) => Some(list(query, sorting)),
        _ => None,
    };
    let mut searches: Vec<InboxList> = match &sorting {
        Some(sorting) => query.searches.iter().map(|query| list(query, sorting)).collect(),
        None => Vec::new(),
    };
    let merged = if query.views || !query.view_rows.is_empty() {
        inbox::merge(entries.clone(), &known)
    } else {
        Vec::new()
    };
    let views = query.views.then(|| match &saved {
        Ok(saved) => Ok(views::list_of(&now, &entries, &merged, saved)),
        Err(why) => Err(unread(why)),
    });
    let mut view_rows: Vec<(ViewId, Result<Vec<ViewRow>>)> = query
        .view_rows
        .iter()
        .map(|id| {
            let rows = match (&saved, id) {
                (Err(why), ViewId::Saved(_)) => Err(unread(why)),
                (Ok(saved), _) => Ok(views::rows_of(&now, id, &entries, merged.clone(), saved)),
                (Err(_), _) => Ok(views::rows_of(&now, id, &entries, merged.clone(), &[])),
            };
            (id.clone(), rows)
        })
        .collect();
    // The pictures kept, for every row of every list at once.
    let mut rows: Vec<&mut InboxRow> = inbox_list
        .iter_mut()
        .chain(searches.iter_mut())
        .flat_map(|list| list.rows.iter_mut())
        .collect();
    for (_, view) in &mut view_rows {
        if let Ok(view) = view {
            rows.extend(view.iter_mut().map(|row| &mut row.row));
        }
    }
    inbox::with_pictures(shared, rows.into_iter()).await;
    let reference_context = query.reference_context.then(|| reference_context(&now, &entries));
    let items = item_views(shared, &now, &entries, &known, stored_of_items).await;
    Ok(Round {
        revision,
        inbox: inbox_list,
        searches,
        views,
        view_rows,
        stored_items,
        stacks,
        reference_context,
        items,
        sessions,
        subagents,
        windows,
        palette: stored_palette
            .zip(palette_asked)
            .map(|(stored, asked)| stored.map(|stored| stored.results(shared, &asked, revision))),
    })
}

/// Each of the items `stored` as its panel shows it.
async fn item_views(
    shared: &Shared,
    now: &Snapshot,
    entries: &[EntryRow],
    known: &Known,
    stored: Vec<(ItemKey, Result<StoredItem>)>,
) -> Vec<(ItemKey, Result<Option<ItemView>>)> {
    let mut items = Vec::with_capacity(stored.len());
    for (key, stored) in stored {
        let view = match stored {
            Ok(stored) => Ok(inbox::item_view(shared, now, &key, entries, known, stored).await),
            Err(error) => Err(error),
        };
        items.push((key, view));
    }
    items
}

/// What `r` reads of what `query` asks: everything a round shows of the store, in one read. Its
/// revision and the feeds' entries fail it; any other part fails alone.
fn read_stored(
    r: &gargouille_store::Reader<'_>,
    query: &RoundQuery,
    palette: Option<&palette::Asked>,
    logins: std::collections::HashMap<String, String>,
    hosts: &home::Hosts,
) -> gargouille_store::Result<StoreState> {
    let revision = r.revision()?;
    let entries = if query.reads_entries() {
        Some(Known::read_in(r, logins)?)
    } else {
        None
    };
    let saved = if query.reads_saved() {
        r.views().map(views::definitions).map_err(|error| error.to_string())
    } else {
        Ok(Vec::new())
    };
    let stored_items = query
        .stored_items
        .iter()
        .filter_map(|key| r.item(key).transpose())
        .collect::<gargouille_store::Result<Vec<Item>>>()
        .map_err(Error::from);
    let stacks = query
        .stacks
        .iter()
        .filter_map(|key| {
            let stack = stacks::stored(r, key).transpose()?;
            Some(stack.map(|stack| (key.clone(), stack)))
        })
        .collect::<gargouille_store::Result<Vec<_>>>()
        .map_err(Error::from);
    let feeds: &[EntryRow] = entries.as_ref().map_or(&[], |(entries, _)| entries);
    let items = query
        .items
        .iter()
        .map(|key| (key.clone(), StoredItem::read_in(r, key, feeds).map_err(Error::from)))
        .collect();
    let sessions = query.sessions.then(|| r.sessions().map_err(Error::from));
    let subagents = query
        .subagents
        .iter()
        .map(|parent| (*parent, r.subagents_progress(*parent).map_err(Error::from)))
        .collect();
    let windows = query
        .windows
        .iter()
        .map(|&(key, window)| {
            let transcript = r.transcript_window(key, window).map_err(Error::from);
            let background = match &transcript {
                Ok(Some(transcript)) if names_entries(transcript.summary.background.as_deref()) => {
                    Some(r.background_entries(key).map_err(Error::from))
                }
                Ok(_) => Some(Ok(Vec::new())),
                Err(_) => None,
            };
            SessionWindow {
                key,
                window,
                transcript,
                background,
                home: home::read_in(r, key, hosts).map_err(Error::from),
            }
        })
        .collect();
    let palette = palette.map(|asked| palette::Stored::read_in(r, asked).map_err(Error::from));
    Ok(StoreState {
        revision,
        entries,
        saved,
        stored_items,
        stacks,
        items,
        sessions,
        subagents,
        windows,
        palette,
    })
}

// The engine's reads of one part: a round asking for it alone. Each part asked is in the round
// it answers; what is taken when it would not be is what reading nothing gives.

/// The inbox's list of `query` ([`crate::Engine::inbox`]).
pub(crate) async fn inbox(shared: &Shared, query: InboxQuery) -> Result<InboxList> {
    let asked = RoundQuery {
        inbox: Some(query),
        ..RoundQuery::default()
    };
    Ok(read(shared, asked).await?.inbox.unwrap_or_default())
}

/// The views' list ([`crate::Engine::views`]).
pub(crate) async fn views(shared: &Shared) -> Result<Vec<ViewInfo>> {
    let asked = RoundQuery {
        views: true,
        ..RoundQuery::default()
    };
    read(shared, asked).await?.views.unwrap_or_else(|| Ok(Vec::new()))
}

/// What view `id` keeps ([`crate::Engine::view`]).
pub(crate) async fn view(shared: &Shared, id: ViewId) -> Result<Vec<ViewRow>> {
    let asked = RoundQuery {
        view_rows: vec![id],
        ..RoundQuery::default()
    };
    let round = read(shared, asked).await?;
    round
        .view_rows
        .into_iter()
        .next()
        .map_or_else(|| Ok(Vec::new()), |(_, rows)| rows)
}

/// The stored items among `keys` ([`crate::Engine::stored_items`]).
pub(crate) async fn stored_items(shared: &Shared, keys: Vec<ItemKey>) -> Result<Vec<Item>> {
    let asked = RoundQuery {
        stored_items: keys,
        ..RoundQuery::default()
    };
    read(shared, asked).await?.stored_items
}

/// What texts whose bare references are read in `home` are read against ([`crate::Engine::reference_context`]).
pub(crate) async fn context(shared: &Shared, home: Option<Container>) -> Result<ReferenceContext> {
    let asked = RoundQuery {
        reference_context: true,
        ..RoundQuery::default()
    };
    let context = read(shared, asked).await?.reference_context.unwrap_or_default();
    Ok(ReferenceContext { home, ..context })
}

/// Item `key` as its panel shows it ([`crate::Engine::item`]).
pub(crate) async fn item(shared: &Shared, key: ItemKey) -> Result<Option<ItemView>> {
    let asked = RoundQuery {
        items: vec![key],
        ..RoundQuery::default()
    };
    let round = read(shared, asked).await?;
    round.items.into_iter().next().map_or(Ok(None), |(_, view)| view)
}

/// Whether `listed` names a tool call or a terminal, whose entries are read with it.
fn names_entries(listed: Option<&[BackgroundWork]>) -> bool {
    listed.is_some_and(|listed| {
        listed
            .iter()
            .any(|work| matches!(work, BackgroundWork::ToolCall(_) | BackgroundWork::Terminal(_)))
    })
}

/// What texts are read against, of the feeds' `entries`: the configured connections' hosts, the
/// containers of the items they hold.
fn reference_context(now: &Snapshot, entries: &[EntryRow]) -> ReferenceContext {
    let mut containers: Vec<_> = entries
        .iter()
        .map(|entry| crate::container(&entry.row.item.key))
        .collect();
    containers.sort();
    containers.dedup();
    ReferenceContext {
        home: None,
        hosts: now.source_hosts(),
        containers,
    }
}
