use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use gargouille_model::{Action, Care, Item, ItemKey, Reason, Reviews, Section, Timestamp};
use gargouille_store::{BriefRow, CommentFold, Details, EntryRow, Reader, Store, UserState};

use crate::attention::{self, Facts, ReviewFacts, Why};
use crate::briefs::{self, ItemBrief};
use crate::connections::Snapshot;
use crate::search::Search;
use crate::{Result, Shared};

/// Which part of the inbox.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InboxQuery {
    /// Include items marked done.
    pub include_done: bool,
    /// Only items with this care.
    pub care: Option<Care>,
    /// Only items this search matches (all of them when it is empty).
    pub search: Search,
}

/// What the inbox lists, and how many items it does not list yet (#583).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct InboxList {
    /// The items it lists: those placed (see [`InboxList::sorting`]), newest first.
    pub rows: Vec<InboxRow>,
    /// How many items the agent is sorting: open items the rules say need the user, whose first
    /// brief is still to be written. They are listed once it is, where it puts them, or, when it
    /// cannot be written (the call failed, its answer was refused, the day's calls are spent),
    /// where the rules put them. Always 0 when briefs are off: the rules place every item.
    pub sorting: usize,
    /// A model briefs the items, as read for this list: it is sorted by the agent
    /// ([`crate::agent_group`]).
    pub briefs_on: bool,
}

/// An item of the inbox, merged across the feeds that returned it.
#[derive(Debug, Clone, PartialEq)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "independent facts of an item the rules and the lists read"
)]
pub struct InboxRow {
    /// The item.
    pub item: Item,
    /// Whether it needs the user.
    pub care: Care,
    /// The strongest reason among its feeds.
    pub reason: Option<Reason>,
    /// Why, when its reviews decided rather than its feed's reason: shown in its place.
    pub why: Option<Why>,
    /// Every reason its feeds give, each once.
    pub reasons: Vec<Reason>,
    /// Unread in at least one feed.
    pub unread: bool,
    /// Marked done, and not changed by its source since.
    pub done: bool,
    /// The feeds it is in.
    pub feeds: Vec<String>,
    /// The user authored it: a feed says so, or its author is the connection's account.
    pub by_me: bool,
    /// The user moved it by hand ([`crate::Engine::move_to`]), and its source has not changed it
    /// since: their verdict holds.
    pub moved: bool,
    /// Its brief, when one holds for it as it is now (see [`crate::Engine::record_outcome`]).
    pub brief: Option<ItemBrief>,
    /// The local file of its author's picture, once kept ([`Item::author_avatar`]); their
    /// initials until then. Only the lists' reads give it (the inbox's and a view's), and ask for
    /// it when it is not kept yet.
    pub author_picture: Option<std::path::PathBuf>,
}

impl InboxRow {
    /// The name of why it is here, as the app's texts know it: its reviews' say ([`Why::as_str`])
    /// or its reason's ([`Reason::as_str`]).
    #[must_use]
    pub fn why_name(&self) -> Option<&'static str> {
        self.why.map(Why::as_str).or(self.reason.map(Reason::as_str))
    }
}

/// What the rules read besides the feeds' entries.
#[derive(Debug, Default)]
pub(crate) struct Known {
    /// Each item's reviews, with the item's update time they were read at.
    reviews: HashMap<ItemKey, (Timestamp, Reviews)>,
    /// Who the user is, by connection.
    logins: HashMap<String, String>,
    /// Each item's latest brief or attempt: where its next call stands.
    pub(crate) briefs: HashMap<ItemKey, BriefRow>,
    /// Each item's brief shown ([`gargouille_store::Reader::shown_briefs`]).
    shown: HashMap<ItemKey, BriefRow>,
}

impl Known {
    /// Every entry of every feed and what the rules read with them, in one read of `store`; the
    /// user is `logins` (by connection).
    pub(crate) fn read(
        store: &Store,
        logins: HashMap<String, String>,
    ) -> gargouille_store::Result<(Vec<EntryRow>, Self)> {
        store.read(|r| Self::read_in(r, logins))
    }

    /// The same, as `r` reads them: in a read of more ([`crate::round`]).
    pub(crate) fn read_in(
        r: &Reader<'_>,
        logins: HashMap<String, String>,
    ) -> gargouille_store::Result<(Vec<EntryRow>, Self)> {
        Ok((
            r.entries()?,
            Self {
                reviews: r.reviews()?,
                logins,
                briefs: r.latest_briefs()?,
                shown: r.shown_briefs()?,
            },
        ))
    }
}

/// Every entry of every feed, and what the rules read with them: what views read.
pub(crate) async fn entries(shared: &Shared) -> Result<(Vec<EntryRow>, Known)> {
    let logins = shared.connections.now().logins();
    shared.store(move |store| Known::read(store, logins)).await
}

/// The entries of the event feeds, and what the rules read with them: what the inbox, the tray,
/// notifications and briefs read. A list feed's entries are left out (#418): an item it lists is
/// in the inbox only when an event brings it too.
pub(crate) async fn event_entries(shared: &Shared) -> Result<(Vec<EntryRow>, Known)> {
    let (entries, known) = entries(shared).await?;
    Ok((events_only(entries, &shared.connections.now().event_feeds()), known))
}

/// The entries among `entries` of the feeds `events`.
pub(crate) fn events_only(entries: Vec<EntryRow>, events: &HashSet<String>) -> Vec<EntryRow> {
    entries
        .into_iter()
        .filter(|entry| events.contains(&entry.feed))
        .collect()
}

/// What the inbox lists of `query`, of the event feeds' `entries` and what is `known` with them,
/// as `sorting` holds them back; their pictures still to be found ([`with_pictures`]).
pub(crate) fn list(
    shared: &Shared,
    query: &InboxQuery,
    sorting: &briefs::Sorting,
    entries: Vec<EntryRow>,
    known: &Known,
) -> InboxList {
    let (held, rows): (Vec<InboxRow>, Vec<InboxRow>) = merge(entries, known)
        .into_iter()
        .filter(|row| query.include_done || !row.done)
        .filter(|row| query.care.is_none_or(|care| care == row.care))
        .filter(|row| {
            query.search.is_empty()
                || query
                    .search
                    .matches(row, &gargouille_source::reference(&shared.kinds, &row.item.key))
        })
        .partition(|row| sorting.holds_back(row, known));
    InboxList {
        rows,
        sorting: held.len(),
        briefs_on: sorting.on(),
    }
}

/// `rows` given the local files of their authors' pictures kept. Those not kept are asked for:
/// read in the background, a [`Changed::Avatars`](crate::Changed::Avatars) saying when (#600).
pub(crate) async fn with_pictures<'a>(shared: &Shared, rows: impl Iterator<Item = &'a mut InboxRow>) {
    let mut rows: Vec<&mut InboxRow> = rows.filter(|row| row.item.author_avatar.is_some()).collect();
    let urls: Vec<String> = rows
        .iter()
        .filter_map(|row| row.item.author_avatar.clone())
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    if urls.is_empty() {
        return;
    }
    let now = Timestamp::now();
    let kept = shared.avatars.cached_at(&urls, now).await;
    let mut missing = Vec::new();
    for row in &mut rows {
        row.author_picture = row.item.author_avatar.as_ref().and_then(|url| kept.get(url)).cloned();
        if row.author_picture.is_none()
            && let Some(url) = &row.item.author_avatar
        {
            missing.push((row.item.connection.clone(), row.item.key.clone(), url.clone()));
        }
    }
    shared.avatars.want(missing, now);
}

/// One item, as the item panel shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct ItemView {
    /// The item, with what the inbox knows of it.
    pub row: InboxRow,
    /// Its details, if they were read; [`crate::Engine::refresh_details`] reads them.
    pub sections: Option<Vec<Section>>,
    /// When the details were read.
    pub fetched_at: Option<Timestamp>,
    /// What a click may do on it at its source.
    pub actions: Vec<Action>,
    /// The comments the user folded or opened, by id.
    pub folds: Vec<CommentFold>,
    /// The pictures of its people kept on disk (local files), by the URL their source names
    /// ([`Item::author_avatar`], [`Review::avatar`](gargouille_model::Review::avatar),
    /// [`Comment::avatar`](gargouille_model::Comment::avatar)); read in the background once it is
    /// opened ([`crate::Engine::refresh_details`]), its author's once a list shows its row. A person
    /// without one shows their initials.
    pub avatars: HashMap<String, PathBuf>,
}

/// What the store holds of an item besides the feeds' entries, for its panel.
#[derive(Debug)]
pub(crate) struct StoredItem {
    details: Option<Details>,
    folds: Vec<CommentFold>,
    /// The item and what the user decided of it, when no feed lists it.
    lone: Option<(Item, UserState)>,
}

impl StoredItem {
    /// What `r` reads of `key`, among the feeds' `entries`.
    pub(crate) fn read_in(r: &Reader<'_>, key: &ItemKey, entries: &[EntryRow]) -> gargouille_store::Result<Self> {
        let lone = if entries.iter().any(|entry| entry.row.item.key == *key) {
            None
        } else {
            match r.item(key)? {
                Some(item) => Some((item, r.user_state(key)?)),
                None => None,
            }
        };
        Ok(Self {
            details: r.details(key)?,
            folds: r.comment_folds(key)?,
            lone,
        })
    }
}

/// Item `key` as its panel shows it, of the feeds' `entries`, what is `known` with them, and what
/// is `stored` of it, all read together; `None` when it is not stored.
pub(crate) async fn item_view(
    shared: &Shared,
    now: &Snapshot,
    key: &ItemKey,
    entries: &[EntryRow],
    known: &Known,
    stored: StoredItem,
) -> Option<ItemView> {
    let StoredItem { details, folds, lone } = stored;
    let entries = entries
        .iter()
        .filter(|entry| entry.row.item.key == *key)
        .cloned()
        .collect();
    // An item no feed lists (read by its key): shown as it is stored, by the same rules.
    let lone = lone.and_then(|(item, state)| lone_row(item, state, known));
    let row = merge(entries, known).into_iter().next().or(lone)?;
    let sections = details.as_ref().map(|details| details.sections.clone());
    let actions = now.connector(&row.item.connection).map_or_else(
        |_| Vec::new(),
        |connector| connector.actions(&row.item, sections.as_deref().unwrap_or_default()),
    );
    let avatars = shared
        .avatars
        .cached(&crate::avatars::of(&row.item, sections.as_deref().unwrap_or_default()))
        .await;
    Some(ItemView {
        row,
        sections,
        fetched_at: details.map(|details| details.fetched_at),
        actions,
        folds,
        avatars,
    })
}

/// The row of `item`, stored but in no feed: the rules read it as an entry with no reason, read,
/// in no feed.
fn lone_row(item: Item, state: UserState, known: &Known) -> Option<InboxRow> {
    let entry = EntryRow {
        feed: String::new(),
        row: gargouille_store::FeedRow {
            item,
            reason: None,
            unread: false,
            thread: None,
            position: None,
            board_status: None,
            board_color: None,
            state,
        },
    };
    let mut row = merge(vec![entry], known).into_iter().next()?;
    row.feeds.clear();
    Some(row)
}

/// Merges entries per item, keeping the order of the first (newest) entry of each; the rules
/// read each with what is `known`: its reviews when they were read at its version, whether the
/// user opened it (a feed says so, or its author is the user).
pub(crate) fn merge(entries: Vec<EntryRow>, known: &Known) -> Vec<InboxRow> {
    let authored: HashSet<ItemKey> = entries
        .iter()
        .filter(|entry| entry.row.reason == Some(Reason::Author))
        .map(|entry| entry.row.item.key.clone())
        .collect();
    let mut rows: Vec<InboxRow> = Vec::new();
    let mut index: HashMap<gargouille_model::ItemKey, usize> = HashMap::new();
    for EntryRow { feed, row } in entries {
        let item = &row.item;
        let by_me = authored.contains(&item.key)
            || known.logins.get(&item.connection).is_some_and(|login| {
                item.author
                    .as_deref()
                    .is_some_and(|author| author.eq_ignore_ascii_case(login))
            });
        let reviews = known
            .reviews
            .get(&item.key)
            .filter(|(version, _)| *version >= item.updated_at)
            .map(|(_, reviews)| ReviewFacts::of(reviews));
        let moved = row.state.user_care(item.updated_at).is_some();
        let attention = attention::attention(Facts {
            reason: row.reason,
            state: item.state,
            author_is_bot: item.author_is_bot,
            user_care: row.state.user_care(item.updated_at),
            by_me,
            reviews,
        });
        if let Some(&at) = index.get(&row.item.key) {
            let merged = &mut rows[at];
            merged.feeds.push(feed);
            merged.unread |= row.unread;
            if let Some(reason) = row.reason
                && !merged.reasons.contains(&reason)
            {
                merged.reasons.push(reason);
            }
            merged.by_me |= by_me;
            merged.moved |= moved;
            // The strongest care wins; on a tie, what the reviews say rather than a feed's reason.
            let rank = (attention::rank(attention.care), attention.why.is_some());
            if rank > (attention::rank(merged.care), merged.why.is_some()) {
                if attention.care == Care::NeedsMe && merged.brief.is_none() {
                    merged.brief = known.shown.get(&merged.item.key).and_then(ItemBrief::of);
                }
                merged.care = attention.care;
                merged.reason = row.reason;
                merged.why = attention.why;
            }
            continue;
        }
        index.insert(row.item.key.clone(), rows.len());
        // A brief is written of what needs the user; written for the item as it was, it stays
        // until the next one replaces it (#581).
        let brief = known
            .shown
            .get(&row.item.key)
            .filter(|_| attention.care == Care::NeedsMe)
            .and_then(ItemBrief::of);
        rows.push(InboxRow {
            author_picture: None,
            by_me,
            moved,
            brief,
            done: row.state.is_done(row.item.updated_at),
            item: row.item,
            care: attention.care,
            reason: row.reason,
            why: attention.why,
            reasons: row.reason.into_iter().collect(),
            unread: row.unread,
            feeds: vec![feed],
        });
    }
    rows
}

#[cfg(test)]
mod tests {
    use gargouille_model::{ItemState, ItemType, ReviewState};
    use gargouille_store::{FeedRow, UserState};

    use super::*;

    fn entry(feed: &str, reason: Reason) -> EntryRow {
        EntryRow {
            feed: feed.into(),
            row: FeedRow {
                item: Item {
                    key: ItemKey::change("fake", "example.com", "acme/widget", 1),
                    connection: "fake".into(),
                    item_type: ItemType::PullRequest,
                    title: "Change".into(),
                    state: ItemState::Open,
                    url: "https://example.com/acme/widget/pull/1".into(),
                    author: Some("someone".into()),
                    author_is_bot: false,
                    created_at: None,
                    updated_at: Timestamp(100),
                    labels: Vec::new(),
                    stack: None,
                    ext: None,
                    author_avatar: None,
                },
                reason: Some(reason),
                unread: false,
                thread: None,
                position: None,
                board_status: None,
                board_color: None,
                state: UserState::default(),
            },
        }
    }

    #[test]
    fn across_feeds_tying_on_care_what_the_reviews_say_wins() {
        let given = gargouille_model::Review {
            reviewer: "me".into(),
            state: ReviewState::Approved,
            body: None,
            at: None,
            mine: true,
            outdated: false,
            avatar: None,
        };
        let key = ItemKey::change("fake", "example.com", "acme/widget", 1);
        let known = Known {
            reviews: HashMap::from([(key, (Timestamp(100), vec![given].into()))]),
            logins: HashMap::new(),
            briefs: HashMap::new(),
            shown: HashMap::new(),
        };
        // Both Later: a feed watching it, and the review request I answered.
        let rows = merge(
            vec![
                entry("board", Reason::Watching),
                entry("inbox", Reason::ReviewRequested),
            ],
            &known,
        );

        assert_eq!(rows.len(), 1);
        assert_eq!(
            (rows[0].care, rows[0].why, rows[0].reason),
            (
                Care::Later,
                Some(Why::ReviewNoLongerPending),
                Some(Reason::ReviewRequested)
            )
        );
    }
}
