use std::collections::HashMap;

use gargouille_model::agent::ConfigValue;
use gargouille_model::{
    Care, Item, ItemKey, ItemState, ItemType, Label, Quota, Reason, Reviews, Revision, Section, StackProgress,
    Timestamp,
};
use rusqlite::{Connection, OptionalExtension as _, Row};

use crate::{Change, Entity, Error, Result};

/// Reads, on a read connection ([`crate::Store::read`]).
#[derive(Debug)]
pub struct Reader<'a> {
    pub(crate) connection: &'a Connection,
}

/// A connection's stored state.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ConnectionRow {
    /// Who the token belongs to.
    pub login: Option<String>,
    /// The last quota a response reported.
    pub quota: Option<Quota>,
    /// Since when it cannot be reached.
    pub offline_since: Option<Timestamp>,
    /// What went wrong last.
    pub last_error: Option<String>,
}

/// An item's details, as last read from its source.
#[derive(Debug, Clone, PartialEq)]
pub struct Details {
    /// The sections.
    pub sections: Vec<Section>,
    /// What identifies this version at the source, for a conditional read.
    pub validator: Option<String>,
    /// When they were last read.
    pub fetched_at: Timestamp,
}

/// What the user decided about an item.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UserState {
    /// When it was marked done.
    pub done_at: Option<Timestamp>,
    /// The item's update time when it was marked done.
    pub done_version: Option<Timestamp>,
    /// The user's own verdict, if they gave one; see [`UserState::user_care`].
    pub care: Option<Care>,
    /// When the user last opened it in Gargouille (a tab showed it:
    /// [`Writer::mark_opened`](crate::Writer::mark_opened)); never the source's read state.
    pub read_at: Option<Timestamp>,
    /// The item's update time when the user gave their verdict.
    pub care_version: Option<Timestamp>,
}

impl UserState {
    /// Whether the item is still done: marked done, and not changed by its source since.
    #[must_use]
    pub fn is_done(&self, updated_at: Timestamp) -> bool {
        match (self.done_at, self.done_version) {
            (Some(_), Some(version)) => updated_at <= version,
            (Some(_), None) => true,
            (None, _) => false,
        }
    }

    /// The user's own verdict while it holds: given, and the item not changed by its source
    /// since (then the rules decide again).
    #[must_use]
    pub fn user_care(&self, updated_at: Timestamp) -> Option<Care> {
        match self.care_version {
            Some(version) if updated_at > version => None,
            _ => self.care,
        }
    }
}

/// An entry of a feed, with what the user decided about its item.
#[derive(Debug, Clone, PartialEq)]
pub struct FeedRow {
    /// The item.
    pub item: Item,
    /// Why it is in the feed.
    pub reason: Option<Reason>,
    /// Whether the source considers it unread.
    pub unread: bool,
    /// The source's id for the entry (to mark it done there).
    pub thread: Option<String>,
    /// Its position, when the feed has an order (boards).
    pub position: Option<u32>,
    /// Its board column, when the feed is a board.
    pub board_status: Option<String>,
    /// That column's colour.
    pub board_color: Option<String>,
    /// What the user decided.
    pub state: UserState,
}

/// How loudly the user is told about something.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tier {
    /// A desktop notification.
    Interrupt,
    /// A count.
    Badge,
    /// A summary, later.
    Digest,
}

impl Tier {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Interrupt => "interrupt",
            Self::Badge => "badge",
            Self::Digest => "digest",
        }
    }
}

/// One logged write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WriteRow {
    /// Its id.
    pub id: i64,
    /// When it was sent.
    pub at: Timestamp,
    /// Through which connection.
    pub connection: String,
    /// About which item.
    pub key: String,
    /// Which action.
    pub action: String,
    /// Where it came from: `click`, `cli`, `follow_up`, `agent`.
    pub origin: String,
    /// The write it follows up.
    pub parent: Option<i64>,
    /// pending, ok or error.
    pub status: String,
    /// What went wrong.
    pub error: Option<String>,
    /// What it created.
    pub link: Option<String>,
}

/// An entry of any feed, with its feed: the inbox merges them.
#[derive(Debug, Clone, PartialEq)]
pub struct EntryRow {
    /// The feed it is in.
    pub feed: String,
    /// The entry and the user's state.
    pub row: FeedRow,
}

pub(crate) fn revision(connection: &Connection) -> Result<Revision> {
    let text: String = connection.query_row("SELECT value FROM meta WHERE name = 'revision'", [], |row| row.get(0))?;
    text.parse()
        .map(Revision)
        .map_err(|error: std::num::ParseIntError| Error::Corrupt {
            column: "meta.revision",
            reason: error.to_string(),
        })
}

pub(crate) const ITEM_COLUMNS: &str =
    "items.key, items.connection, items.item_type, items.title, items.state, items.url,
     items.author, items.author_is_bot, items.created_at, items.updated_at, items.ext, items.author_avatar,
     items.stack_changes, items.stack_merged";

/// How many columns [`ITEM_COLUMNS`] holds: what a query reads after them starts there.
pub(crate) const ITEM_WIDTH: usize = 14;

/// The labels of the items whose keys `?1` lists (a JSON array).
pub(crate) const LABELS_OF: &str =
    "SELECT key, name, color FROM item_labels WHERE key IN (SELECT value FROM json_each(?1)) ORDER BY key, name";

const BOARD_COLUMNS: &str = "feed_items.position, feed_items.board_status, feed_items.board_color";

/// An entry's place on its board, from [`BOARD_COLUMNS`] at `at`: its position, column and
/// column's colour.
type Board = (Option<u32>, Option<String>, Option<String>);

fn board_from(row: &Row<'_>, at: usize) -> rusqlite::Result<Board> {
    Ok((row.get(at)?, row.get(at + 1)?, row.get(at + 2)?))
}

const STATE_COLUMNS: &str = "item_state.done_at, item_state.done_version, item_state.care, item_state.read_at,
     item_state.care_version";

impl<'a> Reader<'a> {
    pub(crate) fn new(connection: &'a Connection) -> Self {
        Self { connection }
    }

    /// The store's current revision.
    ///
    /// # Errors
    ///
    /// When the query fails.
    pub fn revision(&self) -> Result<Revision> {
        revision(self.connection)
    }

    /// An item, if it is cached.
    ///
    /// # Errors
    ///
    /// When the query fails or a stored value is corrupt.
    pub fn item(&self, key: &ItemKey) -> Result<Option<Item>> {
        let item = self
            .connection
            .query_row(
                &format!("SELECT {ITEM_COLUMNS} FROM items WHERE key = ?1"),
                [key.to_string()],
                |row| Ok(item_from(row, 0)),
            )
            .optional()?;
        item.map(|item| self.with_labels(item?)).transpose()
    }

    /// What identifies `key` as last read on its own from its source (an `ETag`), for a
    /// conditional read; `None` when it is not stored or was never read so.
    ///
    /// # Errors
    ///
    /// When the query fails.
    pub fn item_validator(&self, key: &ItemKey) -> Result<Option<String>> {
        Ok(self
            .connection
            .query_row("SELECT validator FROM items WHERE key = ?1", [key.to_string()], |row| {
                row.get::<_, Option<String>>(0)
            })
            .optional()?
            .flatten())
    }

    /// The item's `updated_at` `key`'s details were read (or confirmed) at, and when they were
    /// last read, without reading their sections; `None` when they were never read (or read
    /// before their version was stored: as never).
    ///
    /// # Errors
    ///
    /// When the query fails.
    pub fn details_freshness(&self, key: &ItemKey) -> Result<Option<(Timestamp, Timestamp)>> {
        Ok(self
            .connection
            .query_row(
                "SELECT version, fetched_at FROM details WHERE key = ?1 AND version IS NOT NULL",
                [key.to_string()],
                |row| Ok((Timestamp(row.get(0)?), Timestamp(row.get(1)?))),
            )
            .optional()?)
    }

    /// `key`'s details, if they were read.
    ///
    /// # Errors
    ///
    /// When the query fails or the stored sections are corrupt.
    pub fn details(&self, key: &ItemKey) -> Result<Option<Details>> {
        let row: Option<(String, Option<String>, i64)> = self
            .connection
            .query_row(
                "SELECT sections, validator, fetched_at FROM details WHERE key = ?1",
                [key.to_string()],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        row.map(|(sections, validator, fetched_at)| {
            Ok(Details {
                sections: serde_json::from_str(&sections).map_err(|error| Error::Corrupt {
                    column: "details.sections",
                    reason: error.to_string(),
                })?,
                validator,
                fetched_at: Timestamp(fetched_at),
            })
        })
        .transpose()
    }

    /// The reviews of every item whose details have them, with the item's update time they were
    /// read at (details read before that was stored have none, and are left out).
    ///
    /// # Errors
    ///
    /// When the query fails or the stored reviews are corrupt.
    pub fn reviews(&self) -> Result<HashMap<ItemKey, (Timestamp, Reviews)>> {
        let mut statement = self.connection.prepare(
            "SELECT details.key, details.version, json_extract(part.value, '$.data')
             FROM details, json_each(details.sections) AS part
             WHERE details.version IS NOT NULL AND json_extract(part.value, '$.section') = 'reviews'",
        )?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?;
        let mut reviews = HashMap::new();
        for row in rows {
            let (key, version, data) = row?;
            let corrupt = |reason: String| Error::Corrupt {
                column: "details.sections",
                reason,
            };
            let key: ItemKey = key
                .parse()
                .map_err(|error: gargouille_model::KeyError| corrupt(error.to_string()))?;
            let data: Reviews = serde_json::from_str(&data).map_err(|error| corrupt(error.to_string()))?;
            reviews.insert(key, (Timestamp(version), data));
        }
        Ok(reviews)
    }

    /// What the user decided about `key` (default when nothing).
    ///
    /// # Errors
    ///
    /// When the query fails or a stored value is corrupt.
    pub fn user_state(&self, key: &ItemKey) -> Result<UserState> {
        let state = self
            .connection
            .query_row(
                &format!("SELECT {STATE_COLUMNS} FROM item_state WHERE key = ?1"),
                [key.to_string()],
                |row| Ok(state_from(row, 0)),
            )
            .optional()?;
        Ok(state.transpose()?.unwrap_or_default())
    }

    /// The thread a feed of `connection` lists `key` in (to mark it done at the source).
    ///
    /// # Errors
    ///
    /// When the query fails.
    pub fn thread(&self, key: &ItemKey, connection: &str) -> Result<Option<String>> {
        Ok(self
            .connection
            .query_row(
                "SELECT feed_items.thread FROM feed_items
                 JOIN feed_state ON feed_state.feed = feed_items.feed
                 WHERE feed_items.key = ?1 AND feed_state.connection = ?2 AND feed_items.thread IS NOT NULL
                 LIMIT 1",
                (key.to_string(), connection),
                |row| row.get(0),
            )
            .optional()?)
    }

    /// The entries of `feed`, most recently updated first.
    ///
    /// # Errors
    ///
    /// When the query fails or a stored value is corrupt.
    pub fn feed(&self, feed: &str) -> Result<Vec<FeedRow>> {
        let mut statement = self.connection.prepare(&format!(
            "SELECT {ITEM_COLUMNS}, feed_items.reason, feed_items.unread, feed_items.thread, {STATE_COLUMNS},
               {BOARD_COLUMNS}
             FROM feed_items JOIN items ON items.key = feed_items.key
             LEFT JOIN item_state ON item_state.key = items.key
             WHERE feed_items.feed = ?1
             ORDER BY items.updated_at DESC"
        ))?;
        let rows = statement.query_map([feed], |row| {
            let reason: Option<String> = row.get(ITEM_WIDTH)?;
            Ok((
                item_from(row, 0),
                reason,
                row.get::<_, bool>(ITEM_WIDTH + 1)?,
                row.get::<_, Option<String>>(ITEM_WIDTH + 2)?,
                state_from(row, ITEM_WIDTH + 3),
                board_from(row, ITEM_WIDTH + 8)?,
            ))
        })?;
        let mut labels = self.labels()?;
        let mut feed_rows = Vec::new();
        for row in rows {
            let (item, reason, unread, thread, state, (position, board_status, board_color)) = row?;
            feed_rows.push(FeedRow {
                item: with_labels(item?, &mut labels),
                reason: reason.map(|reason| parse(&reason, "feed_items.reason")).transpose()?,
                unread,
                thread,
                position,
                board_status,
                board_color,
                state: state?,
            });
        }
        Ok(feed_rows)
    }

    /// What changed after `revision`, in order: how a second process (or a late reader) catches up.
    ///
    /// # Errors
    ///
    /// When the query fails or a stored value is corrupt.
    pub fn changes_since(&self, revision: Revision) -> Result<Vec<(Revision, Change)>> {
        let mut statement = self
            .connection
            .prepare("SELECT rev, entity, key, from_seq FROM changes WHERE rev > ?1 ORDER BY rev")?;
        let rows = statement.query_map([revision.0], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<i64>>(3)?,
            ))
        })?;
        rows.map(|row| {
            let (rev, entity, key, from_seq) = row?;
            let entity = Entity::parse(&entity).ok_or_else(|| Error::Corrupt {
                column: "changes.entity",
                reason: entity.clone(),
            })?;
            Ok((Revision(rev), Change { entity, key, from_seq }))
        })
        .collect()
    }

    /// Every entry of every feed, most recently updated first.
    ///
    /// # Errors
    ///
    /// When the query fails or a stored value is corrupt.
    pub fn entries(&self) -> Result<Vec<EntryRow>> {
        let mut statement = self.connection.prepare(&format!(
            "SELECT {ITEM_COLUMNS}, feed_items.reason, feed_items.unread, feed_items.thread, {STATE_COLUMNS}, feed_items.feed,
               {BOARD_COLUMNS}
             FROM feed_items JOIN items ON items.key = feed_items.key
             LEFT JOIN item_state ON item_state.key = items.key
             ORDER BY items.updated_at DESC"
        ))?;
        let rows = statement.query_map([], |row| {
            let reason: Option<String> = row.get(ITEM_WIDTH)?;
            Ok((
                item_from(row, 0),
                reason,
                row.get::<_, bool>(ITEM_WIDTH + 1)?,
                row.get::<_, Option<String>>(ITEM_WIDTH + 2)?,
                state_from(row, ITEM_WIDTH + 3),
                row.get::<_, String>(ITEM_WIDTH + 8)?,
                board_from(row, ITEM_WIDTH + 9)?,
            ))
        })?;
        let mut labels = self.labels()?;
        let mut entries = Vec::new();
        for row in rows {
            let (item, reason, unread, thread, state, feed, (position, board_status, board_color)) = row?;
            entries.push(EntryRow {
                feed,
                row: FeedRow {
                    item: with_labels(item?, &mut labels),
                    reason: reason.map(|reason| parse(&reason, "feed_items.reason")).transpose()?,
                    unread,
                    thread,
                    position,
                    board_status,
                    board_color,
                    state: state?,
                },
            });
        }
        Ok(entries)
    }

    /// The stored update time of each item `feed` lists and that was read in full: an item stored
    /// from what the feed said alone (its state unknown) is left out, so it is read next time.
    ///
    /// # Errors
    ///
    /// When the query fails or a stored key is corrupt.
    pub fn feed_versions(&self, feed: &str) -> Result<HashMap<ItemKey, Timestamp>> {
        let mut statement = self.connection.prepare_cached(
            "SELECT items.key, items.updated_at FROM feed_items JOIN items ON items.key = feed_items.key
             WHERE feed_items.feed = ?1 AND items.state != 'unknown'",
        )?;
        let rows = statement.query_map([feed], |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)))?;
        let mut versions = HashMap::new();
        for row in rows {
            let (key, updated_at) = row?;
            versions.insert(parse(&key, "items.key")?, Timestamp(updated_at));
        }
        Ok(versions)
    }

    /// How `feed` was last polled, if it ever was.
    ///
    /// # Errors
    ///
    /// When the query fails.
    pub fn feed_cursor(&self, feed: &str) -> Result<Option<crate::FeedCursor>> {
        Ok(self
            .connection
            .query_row(
                "SELECT cursor, etag, next_poll_at, last_poll_at, last_error FROM feed_state WHERE feed = ?1",
                [feed],
                |row| {
                    Ok(crate::FeedCursor {
                        cursor: row.get(0)?,
                        etag: row.get(1)?,
                        next_poll_at: row.get::<_, Option<i64>>(2)?.map(Timestamp),
                        last_poll_at: row.get::<_, Option<i64>>(3)?.map(Timestamp),
                        last_error: row.get(4)?,
                    })
                },
            )
            .optional()?)
    }

    /// What is stored about `connection`'s state, if anything.
    ///
    /// # Errors
    ///
    /// When the query fails.
    pub fn connection_status(&self, connection: &str) -> Result<Option<ConnectionRow>> {
        Ok(self
            .connection
            .query_row(
                "SELECT login, quota_remaining, quota_limit, quota_reset_at, offline_since, last_error
                 FROM connection_state WHERE connection = ?1",
                [connection],
                |row| {
                    let remaining: Option<i64> = row.get(1)?;
                    let limit: Option<i64> = row.get(2)?;
                    let quota = remaining.zip(limit).map(|(remaining, limit)| Quota {
                        remaining: u64::try_from(remaining).unwrap_or(0),
                        limit: u64::try_from(limit).unwrap_or(0),
                        reset_at: None,
                    });
                    let reset_at = row.get::<_, Option<i64>>(3)?.map(Timestamp);
                    Ok(ConnectionRow {
                        login: row.get(0)?,
                        quota: quota.map(|quota| Quota { reset_at, ..quota }),
                        offline_since: row.get::<_, Option<i64>>(4)?.map(Timestamp),
                        last_error: row.get(5)?,
                    })
                },
            )
            .optional()?)
    }

    /// Whether the user was already told about `key` at this `version`.
    ///
    /// # Errors
    ///
    /// When the query fails.
    pub fn was_notified(&self, key: &ItemKey, version: Timestamp) -> Result<bool> {
        Ok(self
            .connection
            .query_row(
                "SELECT 1 FROM notified WHERE key = ?1 AND version = ?2",
                rusqlite::params![key.to_string(), version.0],
                |_| Ok(()),
            )
            .optional()?
            .is_some())
    }

    /// What the user set for agent `agent`'s sessions: each config option's id and value, by id.
    ///
    /// # Errors
    ///
    /// When the query fails, or a stored value is not one.
    pub fn agent_choices(&self, agent: &str) -> Result<Vec<(String, ConfigValue)>> {
        let mut statement = self
            .connection
            .prepare("SELECT config_id, type, value FROM agent_choices WHERE agent = ?1 ORDER BY config_id")?;
        let rows = statement.query_map([agent], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?;
        rows.map(|row| {
            let (config_id, kind, value) = row?;
            let value = match (kind.as_str(), value.as_str()) {
                ("id", _) => ConfigValue::Id(value),
                ("boolean", "true") => ConfigValue::Boolean(true),
                ("boolean", "false") => ConfigValue::Boolean(false),
                _ => {
                    return Err(Error::Corrupt {
                        column: "agent_choices.value",
                        reason: format!("{kind} {value:?}"),
                    });
                }
            };
            Ok((config_id, value))
        })
        .collect()
    }

    /// The write log, newest first.
    ///
    /// # Errors
    ///
    /// When the query fails.
    pub fn writes(&self, limit: u32) -> Result<Vec<WriteRow>> {
        let mut statement = self.connection.prepare(
            "SELECT id, at, connection, key, action, origin, parent, status, error, link FROM write_log ORDER BY id DESC LIMIT ?1",
        )?;
        statement
            .query_map([limit], |row| {
                Ok(WriteRow {
                    id: row.get(0)?,
                    at: Timestamp(row.get(1)?),
                    connection: row.get(2)?,
                    key: row.get(3)?,
                    action: row.get(4)?,
                    origin: row.get(5)?,
                    parent: row.get(6)?,
                    status: row.get(7)?,
                    error: row.get(8)?,
                    link: row.get(9)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()
            .map_err(Into::into)
    }

    /// Every item's labels, in one query (lists read them all at once, not one query per row).
    fn labels(&self) -> Result<HashMap<String, Vec<Label>>> {
        let mut statement = self
            .connection
            .prepare_cached("SELECT key, name, color FROM item_labels ORDER BY key, name")?;
        let mut labels: HashMap<String, Vec<Label>> = HashMap::new();
        let rows = statement.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                Label {
                    name: row.get(1)?,
                    color: row.get(2)?,
                },
            ))
        })?;
        for row in rows {
            let (key, label) = row?;
            labels.entry(key).or_default().push(label);
        }
        Ok(labels)
    }

    /// `items` with their labels, in one query.
    pub(crate) fn with_labels_of(&self, items: &mut [Item]) -> Result<()> {
        if items.is_empty() {
            return Ok(());
        }
        let keys: Vec<String> = items.iter().map(|item| item.key.to_string()).collect();
        let keys = serde_json::to_string(&keys).map_err(|error| Error::Corrupt {
            column: "items.key",
            reason: error.to_string(),
        })?;
        let mut statement = self.connection.prepare_cached(LABELS_OF)?;
        let mut labels: HashMap<String, Vec<Label>> = HashMap::new();
        for row in statement.query_map([keys], |row| {
            Ok((
                row.get::<_, String>(0)?,
                Label {
                    name: row.get(1)?,
                    color: row.get(2)?,
                },
            ))
        })? {
            let (key, label) = row?;
            labels.entry(key).or_default().push(label);
        }
        for item in items {
            item.labels = labels.remove(&item.key.to_string()).unwrap_or_default();
        }
        Ok(())
    }

    pub(crate) fn with_labels(&self, mut item: Item) -> Result<Item> {
        let mut statement = self
            .connection
            .prepare_cached("SELECT name, color FROM item_labels WHERE key = ?1 ORDER BY name")?;
        item.labels = statement
            .query_map([item.key.to_string()], |row| {
                Ok(Label {
                    name: row.get(0)?,
                    color: row.get(1)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(item)
    }
}

/// `item` with its labels, taken from `labels`.
fn with_labels(mut item: Item, labels: &mut HashMap<String, Vec<Label>>) -> Item {
    item.labels = labels.get(&item.key.to_string()).cloned().unwrap_or_default();
    item
}

/// Reads the item columns starting at `at` (see [`ITEM_COLUMNS`]); labels come separately.
pub(crate) fn item_from(row: &Row<'_>, at: usize) -> Result<Item> {
    let key: String = row.get(at)?;
    let item_type: String = row.get(at + 2)?;
    let state: String = row.get(at + 4)?;
    let ext: Option<String> = row.get(at + 10)?;
    Ok(Item {
        key: key
            .parse()
            .map_err(|error: gargouille_model::KeyError| Error::Corrupt {
                column: "items.key",
                reason: error.to_string(),
            })?,
        connection: row.get(at + 1)?,
        item_type: parse::<ItemType>(&item_type, "items.item_type")?,
        title: row.get(at + 3)?,
        state: parse::<ItemState>(&state, "items.state")?,
        url: row.get(at + 5)?,
        author: row.get(at + 6)?,
        author_is_bot: row.get(at + 7)?,
        created_at: row.get::<_, Option<i64>>(at + 8)?.map(Timestamp),
        updated_at: Timestamp(row.get(at + 9)?),
        labels: Vec::new(),
        stack: row
            .get::<_, Option<u32>>(at + 12)?
            .zip(row.get::<_, Option<u32>>(at + 13)?)
            .map(|(changes, merged)| StackProgress { changes, merged }),
        ext: ext
            .map(|ext| serde_json::from_str(&ext))
            .transpose()
            .map_err(|error| Error::Corrupt {
                column: "items.ext",
                reason: error.to_string(),
            })?,
        author_avatar: row.get(at + 11)?,
    })
}

/// Reads the state columns starting at `at` (see [`STATE_COLUMNS`]); all `NULL` without a row.
fn state_from(row: &Row<'_>, at: usize) -> Result<UserState> {
    let care: Option<String> = row.get(at + 2)?;
    Ok(UserState {
        done_at: row.get::<_, Option<i64>>(at)?.map(Timestamp),
        done_version: row.get::<_, Option<i64>>(at + 1)?.map(Timestamp),
        care: care.map(|care| parse::<Care>(&care, "item_state.care")).transpose()?,
        read_at: row.get::<_, Option<i64>>(at + 3)?.map(Timestamp),
        care_version: row.get::<_, Option<i64>>(at + 4)?.map(Timestamp),
    })
}

pub(crate) fn parse<T: std::str::FromStr>(text: &str, column: &'static str) -> Result<T> {
    text.parse().map_err(|_| Error::Corrupt {
        column,
        reason: format!("unknown value {text:?}"),
    })
}
