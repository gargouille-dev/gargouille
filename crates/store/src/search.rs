//! The full-text index of stored items (`item_search`, SQLite FTS5): what the command palette
//! searches. One row per item, its rowid the item's `id`; the writer keeps it in step with the
//! item, its labels and its details, in the same transaction ([`Writer::put_item`],
//! [`Writer::put_details`]). It is cache: wiped and rebuilt with it.
//!
//! [`Reader::search_text`] reads what the user typed as plain words, never as FTS5's query
//! language: each word must start a word of the item's text, whatever the case and accents.

use std::ops::Range;

use gargouille_model::{Item, ItemKey, ItemRef, Section};
use rusqlite::{OptionalExtension as _, params};

use crate::read::{ITEM_WIDTH, item_from};
use crate::{Reader, Result, Writer};

/// Where an item matched a search, in the order a snippet is taken from: the first field that
/// matched.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SearchField {
    /// Its title.
    Title,
    /// Its reference: its number, a ticket's key.
    Reference,
    /// Its repository, project, or a ticket's project.
    Repository,
    /// Who opened it.
    Author,
    /// One of its labels.
    Labels,
    /// Its description, once its details were read.
    Description,
    /// One of its comments (the latest the details hold), once its details were read.
    Comments,
}

impl SearchField {
    /// Every field, in the order a snippet is taken from.
    const ALL: [Self; 7] = [
        Self::Title,
        Self::Reference,
        Self::Repository,
        Self::Author,
        Self::Labels,
        Self::Description,
        Self::Comments,
    ];

    /// Its column in `item_search`.
    fn column(self) -> usize {
        match self {
            Self::Title => 0,
            Self::Reference => 1,
            Self::Author => 2,
            Self::Repository => 3,
            Self::Labels => 4,
            Self::Description => 5,
            Self::Comments => 6,
        }
    }
}

/// The columns of what an item says of itself, searched first.
const OWN_COLUMNS: &str = "title reference author repository labels";

/// What opens and closes a match in a snippet as SQLite returns it: control characters, which the
/// text indexed never holds (they are taken out when it is written).
const OPEN: char = '\u{2}';
const CLOSE: char = '\u{3}';

/// How many words a snippet of a long field holds around its match.
const SNIPPET_WORDS: u32 = 12;

/// A part of a field around where it matched, and the matches in it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Snippet {
    /// The text, `…` where it was cut.
    pub text: String,
    /// Where it matched, byte ranges of `text`.
    pub marks: Vec<Range<usize>>,
}

/// A stored item a search found.
#[derive(Debug, Clone, PartialEq)]
pub struct TextHit {
    /// The item, with its labels.
    pub item: Item,
    /// The first field it matched in ([`SearchField`]'s order).
    pub field: SearchField,
    /// That field around the match.
    pub snippet: Snippet,
}

impl Reader<'_> {
    /// The stored items matching every word of `text`, the best first, `limit` at most: those
    /// matching in what they say of themselves (title, reference, repository, author, labels),
    /// ranked by bm25 (the title weighing most), then those matching only with their description
    /// or comments, ranked the same way. Each word must
    /// start a word of the item's title, reference, repository, author, labels, description or
    /// comments, whatever the case and accents; what is no word (`#`, `-`) is left out. Nothing
    /// for a text without words.
    ///
    /// # Errors
    ///
    /// When the query fails or a stored value is corrupt.
    pub fn search_text(&self, text: &str, limit: usize) -> Result<Vec<TextHit>> {
        let Some(query) = fts_query(text) else {
            return Ok(Vec::new());
        };
        // First what the items say of themselves: few columns, short, read fast whatever matches.
        // Only when they do not fill the list, the whole text: what is found there comes after.
        // A word common to thousands of comments then costs nothing while titles hold it.
        let mut hits = self.ranked(&format!("{{{OWN_COLUMNS}}} : ({query})"), limit)?;
        if hits.len() < limit {
            let found: std::collections::HashSet<ItemKey> = hits.iter().map(|hit| hit.item.key.clone()).collect();
            let deep = self.ranked(&query, limit + hits.len())?;
            hits.extend(deep.into_iter().filter(|hit| !found.contains(&hit.item.key)));
            hits.truncate(limit);
        }
        Ok(hits)
    }

    /// The stored items FTS5 query `query` matches, the best first (`rank`), `limit` at most,
    /// each with the first field it matched in and its snippet.
    fn ranked(&self, query: &str, limit: usize) -> Result<Vec<TextHit>> {
        let mut statement = self.connection.prepare_cached(&sql::RANKED)?;
        let rows = statement
            .query_map(params![query, i64::try_from(limit).unwrap_or(i64::MAX)], |row| {
                let mut snippets = Vec::with_capacity(SearchField::ALL.len());
                for at in 0..SearchField::ALL.len() {
                    snippets.push(row.get::<_, Option<String>>(ITEM_WIDTH + at)?);
                }
                Ok((item_from(row, 0), snippets))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut hits = Vec::with_capacity(rows.len());
        for (item, snippets) in rows {
            // A row FTS5 matched has each phrase in one of its columns, whose snippet marks it.
            let (field, snippet) = SearchField::ALL
                .iter()
                .zip(snippets)
                .find_map(|(field, snippet)| snippet.filter(|said| said.contains(OPEN)).map(|said| (*field, said)))
                .ok_or_else(|| crate::Error::Corrupt {
                    column: "item_search",
                    reason: "a row matched with no field marked".to_owned(),
                })?;
            hits.push(TextHit {
                item: item?,
                field,
                snippet: marks(&snippet),
            });
        }
        let mut items: Vec<Item> = hits.iter().map(|hit| hit.item.clone()).collect();
        self.with_labels_of(&mut items)?;
        for (hit, item) in hits.iter_mut().zip(items) {
            hit.item = item;
        }
        Ok(hits)
    }

    /// The stored items numbered `number` (`12`, a ticket's `KAFKA-12`), whatever its case: the
    /// candidates of a reference typed.
    ///
    /// # Errors
    ///
    /// When the query fails or a stored value is corrupt.
    pub fn items_numbered(&self, number: &str) -> Result<Vec<Item>> {
        let mut statement = self.connection.prepare_cached(&sql::NUMBERED)?;
        let items = statement
            .query_map([number], |row| Ok(item_from(row, 0)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        items.into_iter().map(|item| self.with_labels(item?)).collect()
    }

    /// The stored items the user opened lately ([`Writer::mark_opened`]), the latest first,
    /// `limit` at most: what the command palette lists before anything is typed. User data, so
    /// kept across restarts; an item no longer stored (the cache wiped) is left out.
    ///
    /// # Errors
    ///
    /// When the query fails or a stored value is corrupt.
    pub fn items_opened_lately(&self, limit: usize) -> Result<Vec<Item>> {
        let mut statement = self.connection.prepare_cached(&sql::OPENED_LATELY)?;
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        let items = statement
            .query_map([limit], |row| Ok(item_from(row, 0)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        items.into_iter().map(|item| self.with_labels(item?)).collect()
    }
}

impl Writer<'_> {
    /// Writes what item `key` says of itself (its title, reference, author, repository, labels)
    /// into its row of the index, adding the row for a new item: called whenever the item or its
    /// labels change. Nothing is written when that text is unchanged (a new update time, state or
    /// picture): FTS5 rewrites a whole row, its description and comments too, on any update.
    pub(crate) fn index_item(&self, key: &str, item: &Item) -> Result<()> {
        let id: i64 = self.transaction.query_row(sql::ITEM_ID, [key], |row| row.get(0))?;
        let reference = match item.key.item() {
            ItemRef::Issue(number) | ItemRef::Change(number) | ItemRef::Stack(number) => number.to_string(),
            ItemRef::Ticket(ticket) => ticket.clone(),
        };
        let labels: Vec<&str> = item.labels.iter().map(|label| label.name.as_str()).collect();
        let own = [
            clean(&item.title),
            reference,
            clean(item.author.as_deref().unwrap_or_default()),
            item.key.container().to_owned(),
            clean(&labels.join("\n")),
        ];
        let stored: Option<[String; 5]> = self
            .transaction
            .query_row(sql::INDEXED_OWN, [id], |row| {
                Ok([row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?])
            })
            .optional()?;
        match stored {
            Some(stored) if stored == own => {}
            Some(_) => {
                self.transaction
                    .execute(sql::UPDATE_OWN, params![id, own[0], own[1], own[2], own[3], own[4]])?;
            }
            None => {
                self.transaction.execute(
                    "INSERT INTO item_search (rowid, title, reference, author, repository, labels, description, comments)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, '', '')",
                    params![id, own[0], own[1], own[2], own[3], own[4]],
                )?;
            }
        }
        Ok(())
    }

    /// Writes what item `key`'s details say (its description; its comments and reviews'
    /// summaries) into its row of the index: called whenever they change. Nothing is written when
    /// that text is unchanged (the checks of a running pipeline). The item is stored, so its row
    /// is there.
    ///
    /// The description is indexed whole: a forge caps it (GitHub at 65 536 characters), and the
    /// comments are the latest the details hold ([`gargouille_model::LATEST_COMMENTS`]).
    pub(crate) fn index_details(&self, key: &str, sections: &[Section]) -> Result<()> {
        let mut description = Vec::new();
        let mut comments = Vec::new();
        for section in sections {
            match section {
                Section::Description(text) => description.push(text.as_str()),
                Section::Discussion(discussion) => {
                    comments.extend(discussion.comments.iter().map(|comment| comment.body.as_str()));
                }
                Section::Reviews(reviews) => {
                    comments.extend(reviews.reviewers.iter().filter_map(|review| review.body.as_deref()));
                }
                _ => {}
            }
        }
        let (description, comments) = (clean(&description.join("\n\n")), clean(&comments.join("\n\n")));
        self.transaction
            .execute(sql::UPDATE_DEEP, params![key, description, comments])?;
        Ok(())
    }
}

/// The index's queries, apart so that tests check their plans.
pub(crate) mod sql {
    use std::sync::LazyLock;

    use super::{SNIPPET_WORDS, SearchField};
    use crate::read::ITEM_COLUMNS;

    /// The rows an FTS5 query (`?1`) matches, the best first, `?2` at most: the items, then each
    /// field's snippet ([`SearchField::ALL`]'s order). `ORDER BY rank LIMIT` is FTS5's own: it
    /// sorts the matches itself and the snippets are made for the rows returned only.
    pub(crate) static RANKED: LazyLock<String> = LazyLock::new(|| {
        let snippets: Vec<String> = SearchField::ALL
            .iter()
            .map(|field| {
                format!(
                    "snippet(item_search, {}, char(2), char(3), '…', {SNIPPET_WORDS})",
                    field.column()
                )
            })
            .collect();
        format!(
            "SELECT {ITEM_COLUMNS}, {snippets} FROM item_search JOIN items ON items.id = item_search.rowid
             WHERE item_search MATCH ?1 ORDER BY rank LIMIT ?2",
            snippets = snippets.join(", ")
        )
    });

    /// The items numbered `?1`, whatever its case, the latest updated first.
    pub(crate) static NUMBERED: LazyLock<String> = LazyLock::new(|| {
        format!(
            "SELECT {ITEM_COLUMNS} FROM items WHERE number = ?1 COLLATE NOCASE
             ORDER BY updated_at DESC, key"
        )
    });

    /// The stored items opened, the latest opened first, `?1` at most.
    pub(crate) static OPENED_LATELY: LazyLock<String> = LazyLock::new(|| {
        format!(
            "SELECT {ITEM_COLUMNS} FROM item_state JOIN items ON items.key = item_state.key
             WHERE item_state.read_at IS NOT NULL
             ORDER BY item_state.read_at DESC, items.key LIMIT ?1"
        )
    });

    /// An item's id, by its key.
    pub(crate) const ITEM_ID: &str = "SELECT id FROM items WHERE key = ?1";

    /// What an item's row of the index holds of what it says of itself.
    pub(crate) const INDEXED_OWN: &str =
        "SELECT title, reference, author, repository, labels FROM item_search WHERE rowid = ?1";

    /// Writes what an item says of itself into its row.
    pub(crate) const UPDATE_OWN: &str =
        "UPDATE item_search SET title = ?2, reference = ?3, author = ?4, repository = ?5,
         labels = ?6 WHERE rowid = ?1";

    /// Writes what an item's details say into its row, when it differs.
    pub(crate) const UPDATE_DEEP: &str = "UPDATE item_search SET description = ?2, comments = ?3
         WHERE rowid = (SELECT id FROM items WHERE key = ?1) AND (description, comments) IS NOT (?2, ?3)";
}

/// `text` as it is indexed: without the characters marking a snippet's matches.
fn clean(text: &str) -> String {
    text.replace([OPEN, CLOSE], " ")
}

/// What the user typed as an FTS5 query: each word a quoted prefix (`"wid"*`), all of them
/// required. Words are separated by spaces and control characters (FTS5 reads a string only up
/// to a NUL); those without a letter or digit are left out, as FTS5 would find nothing in them.
/// `None` when no word is left.
fn fts_query(text: &str) -> Option<String> {
    let words: Vec<String> = text
        .split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|word| word.chars().any(char::is_alphanumeric))
        .map(|word| format!("\"{}\"*", word.replace('"', "\"\"")))
        .collect();
    (!words.is_empty()).then(|| words.join(" "))
}

/// A snippet as SQLite writes it, its matches between [`OPEN`] and [`CLOSE`]: the text without
/// them, and where they were.
fn marks(said: &str) -> Snippet {
    let mut snippet = Snippet::default();
    let mut open = None;
    for c in said.chars() {
        match c {
            OPEN => open = Some(snippet.text.len()),
            CLOSE => {
                if let Some(start) = open.take() {
                    snippet.marks.push(start..snippet.text.len());
                }
            }
            c => snippet.text.push(c),
        }
    }
    snippet
}
