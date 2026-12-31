//! Gargouille's local database (SQLite, WAL), shared by the CLI and the desktop app.
//!
//! Two areas (`sql/`):
//! - **the cache** (`cache.sql`): what the sources said. Rebuildable: when [`CACHE_VERSION`]
//!   changes, its tables are dropped and created again;
//! - **user data** (`user/NNNN.sql`): what the user decided, wrote, was told. Authoritative: only
//!   migrated forward, never wiped.
//!
//! Every write transaction bumps the store's [`Revision`] and records what it touched in the
//! `changes` table. [`Store::write`] returns them as a [`Commit`], which the engine broadcasts; a
//! second process reads them back with [`Reader::changes_since`].
//!
//! The API is synchronous: the engine calls it from its runtime's blocking pool, never from a UI
//! thread.

mod briefs;
mod folds;
mod llm_calls;
mod read;
mod repositories;
mod review;
mod search;
mod sessions;
mod views;
mod worktrees;
mod write;

use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};

use gargouille_model::Revision;
use rusqlite::{Connection, OpenFlags, OptionalExtension as _, TransactionBehavior};

pub use briefs::{BriefRow, NewBrief, OutcomeRow, WrittenRow};
pub use folds::CommentFold;
pub use llm_calls::{LlmCallRow, NewLlmCall, NewPrice, SpendRow};
pub use read::{ConnectionRow, Details, EntryRow, FeedRow, Reader, Tier, UserState, WriteRow};
pub use search::{SearchField, Snippet, TextHit};
pub use sessions::{NewSession, TERMINAL_OUTPUT_KEPT, UntoldEvent};
pub use views::{NewView, StoredView};
pub use write::{FeedCursor, Origin, StillFailing, Writer};

/// The cache's schema version: bump it with any change to `sql/cache.sql`, or to what a
/// cached value means (a source's details read differently).
pub const CACHE_VERSION: i64 = 16;

const CACHE: &str = include_str!("../sql/cache.sql");
const CACHE_TABLES: &[&str] = &[
    "item_search",
    "repositories",
    "repository_lists",
    "item_labels",
    "feed_items",
    "details",
    "relations",
    "http_cache",
    "feed_state",
    "connection_state",
    "items",
];
const MIGRATIONS: &[&str] = &[
    include_str!("../sql/user/0001.sql"),
    include_str!("../sql/user/0002.sql"),
    include_str!("../sql/user/0003.sql"),
    include_str!("../sql/user/0004.sql"),
    include_str!("../sql/user/0005.sql"),
    include_str!("../sql/user/0006.sql"),
    include_str!("../sql/user/0007.sql"),
    include_str!("../sql/user/0008.sql"),
    include_str!("../sql/user/0009.sql"),
    include_str!("../sql/user/0010.sql"),
    include_str!("../sql/user/0011.sql"),
    include_str!("../sql/user/0012.sql"),
    include_str!("../sql/user/0013.sql"),
    include_str!("../sql/user/0014.sql"),
    include_str!("../sql/user/0015.sql"),
    include_str!("../sql/user/0016.sql"),
    include_str!("../sql/user/0017.sql"),
    include_str!("../sql/user/0018.sql"),
    include_str!("../sql/user/0019.sql"),
    include_str!("../sql/user/0020.sql"),
];
const READERS: usize = 3;

/// The database.
#[derive(Debug)]
pub struct Store {
    path: std::path::PathBuf,
    writer: Mutex<Connection>,
    readers: Mutex<Vec<Connection>>,
}

/// What a write transaction changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Commit {
    /// The revision it created; unchanged when it touched nothing.
    pub revision: Revision,
    /// What it touched.
    pub changes: Vec<Change>,
}

/// One thing a commit touched.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Change {
    /// What kind of thing.
    pub entity: Entity,
    /// Which one: an item key, a feed id…
    pub key: String,
    /// For a [`Entity::Transcript`]: the first of its entries that changed (their `seq`), so that
    /// an open transcript reads only the entries from it on again
    /// ([`Window::From`](gargouille_model::agent::Window::From)); `None` when none did (its
    /// latest config options, commands or usage did, or the session is gone), and for any other
    /// entity.
    pub from_seq: Option<i64>,
}

/// The kinds of things a change can touch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Entity {
    /// An item from a source.
    Item,
    /// What the user decided about an item, or what they are told of it (its brief).
    ItemState,
    /// A feed's entries or state.
    Feed,
    /// An item's details.
    Details,
    /// A connection's state.
    Connection,
    /// A stored agent session: what lists show of it (key: its [`SessionKey`] number).
    ///
    /// [`SessionKey`]: gargouille_model::agent::SessionKey
    Session,
    /// A stored agent session's transcript, its config options, commands or usage (key: its
    /// [`SessionKey`] number).
    ///
    /// [`SessionKey`]: gargouille_model::agent::SessionKey
    Transcript,
    /// A new snapshot of an agent session's worktree (key: its [`SessionKey`] number). Never
    /// recorded by the store (a snapshot is a git ref, not a row): published by the engine once
    /// it is written, so that what lists the session's snapshots reads them again.
    ///
    /// [`SessionKey`]: gargouille_model::agent::SessionKey
    Snapshot,
    /// A pull or merge request's review: the line comments the user is writing on it, the files
    /// they marked viewed (key: its item key).
    Review,
    /// How the user left an item's comments: folded or open (key: its item key). Only what
    /// shows its discussion follows it: it bears on no list.
    Discussion,
    /// The models of Gargouille's own calls (`providers.toml`'s `[models]`): whether items are
    /// briefed by a model. Never recorded by the store (it is a file): published by the engine
    /// once the file is written, so that what follows it (the inbox's sorting) reads it again.
    Models,
    /// A view the user made: added, edited or deleted (key: its id).
    View,
    /// People's pictures an item shows were read and kept (key: its item key). Never recorded
    /// by the store (they are files of the cache directory): published by the engine once they
    /// are written, so that what shows the item reads its view again.
    Avatars,
    /// The coding agents (`agents.toml`) changed. Never recorded by the store (it is a file):
    /// published by the engine once it took the new file, so that what lists the agents reads
    /// them again.
    Agents,
    /// The git clones found on this machine changed (read again in the background). Never
    /// recorded by the store (they are folders): published by the engine once it read them, so
    /// that what lists them reads them again.
    LocalClones,
    /// The connections the engine runs on (`sources.toml`, their tokens) changed, or one of them
    /// was tried: connected, or not. Never recorded by the store (it is a file): published by the
    /// engine, so that what is listed, read or offered through them is again.
    Connections,
}

impl Entity {
    fn as_str(self) -> &'static str {
        match self {
            Self::Item => "item",
            Self::ItemState => "item_state",
            Self::Feed => "feed",
            Self::Details => "details",
            Self::Connection => "connection",
            Self::Session => "session",
            Self::Transcript => "transcript",
            Self::Snapshot => "snapshot",
            Self::Review => "review",
            Self::Discussion => "discussion",
            Self::Models => "models",
            Self::View => "view",
            Self::Avatars => "avatars",
            Self::Agents => "agents",
            Self::LocalClones => "local_clones",
            Self::Connections => "connections",
        }
    }

    fn parse(text: &str) -> Option<Self> {
        [
            Self::Item,
            Self::ItemState,
            Self::Feed,
            Self::Details,
            Self::Connection,
            Self::Session,
            Self::Transcript,
            Self::Snapshot,
            Self::Review,
            Self::Discussion,
            Self::Models,
            Self::View,
            Self::Avatars,
            Self::Agents,
            Self::LocalClones,
            Self::Connections,
        ]
        .into_iter()
        .find(|entity| entity.as_str() == text)
    }
}

/// What can go wrong with the database.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// SQLite reported an error.
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    /// A stored value could not be read back.
    #[error("corrupt value in {column}: {reason}")]
    Corrupt {
        /// Where.
        column: &'static str,
        /// What was wrong.
        reason: String,
    },
    /// A value cannot be stored as is (a path that is not UTF-8): nothing was written.
    #[error("cannot store {column}: {reason}")]
    Unstorable {
        /// Where.
        column: &'static str,
        /// What was wrong.
        reason: String,
    },
    /// The database is newer than this program.
    #[error("the database is at migration {found}; this version knows {known}")]
    TooNew {
        /// Its migration.
        found: i64,
        /// The last one this program knows.
        known: i64,
    },
}

/// A database result.
pub type Result<T> = std::result::Result<T, Error>;

impl Store {
    /// Opens (or creates) the database at `path`, migrates user data, rebuilds the cache when its
    /// version changed.
    ///
    /// # Errors
    ///
    /// When the file cannot be opened, a migration fails, or the database is newer than this
    /// program.
    pub fn open(path: &Path) -> Result<Self> {
        let mut writer = connect(path)?;
        migrate(&mut writer)?;
        Ok(Self {
            path: path.to_owned(),
            writer: Mutex::new(writer),
            readers: Mutex::new(Vec::new()),
        })
    }

    /// Runs `read` on a read connection (WAL: readers never wait for the writer), in one read
    /// transaction: everything it reads is of one state of the store, one [`Revision`], whatever
    /// is written meanwhile.
    ///
    /// # Errors
    ///
    /// When `read` fails, or a connection cannot be opened.
    pub fn read<T>(&self, read: impl FnOnce(&Reader<'_>) -> Result<T>) -> Result<T> {
        let connection = lock(&self.readers).pop();
        let connection = match connection {
            Some(connection) => connection,
            None => connect_reader(&self.path)?,
        };
        let result = read_in_one_state(&connection, read);
        let mut readers = lock(&self.readers);
        if readers.len() < READERS {
            readers.push(connection);
        }
        result
    }

    /// Runs `write` in one transaction. When it touched something, the revision is bumped and the
    /// changes recorded; on error nothing is written.
    ///
    /// # Errors
    ///
    /// When `write` fails or the transaction cannot commit.
    pub fn write<T>(&self, write: impl FnOnce(&mut Writer<'_>) -> Result<T>) -> Result<(T, Commit)> {
        // At `debug`: how long the write waited for the writer and took, what it changed.
        let span = tracing::debug_span!(
            "store.write",
            waited_us = tracing::field::Empty,
            changes = tracing::field::Empty
        );
        let _in = span.enter();
        let asked = std::time::Instant::now();
        let mut connection = lock(&self.writer);
        span.record(
            "waited_us",
            u64::try_from(asked.elapsed().as_micros()).unwrap_or(u64::MAX),
        );
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current = read::revision(&transaction)?;
        let mut writer = Writer::new(&transaction, Revision(current.0 + 1));
        let value = write(&mut writer)?;
        writer.finish()?;
        let changes = writer.into_changes();
        let revision = if changes.is_empty() {
            current
        } else {
            let next = Revision(current.0 + 1);
            transaction.execute(
                "UPDATE meta SET value = ?1 WHERE name = 'revision'",
                [next.0.to_string()],
            )?;
            let mut insert =
                transaction.prepare("INSERT INTO changes (rev, entity, key, from_seq) VALUES (?1, ?2, ?3, ?4)")?;
            for change in &changes {
                insert.execute(rusqlite::params![
                    next.0,
                    change.entity.as_str(),
                    change.key,
                    change.from_seq
                ])?;
            }
            drop(insert);
            next
        };
        transaction.commit()?;
        span.record("changes", changes.len());
        Ok((value, Commit { revision, changes }))
    }

    /// Forgets recorded changes older than `revision`: readers behind it reload everything.
    ///
    /// # Errors
    ///
    /// When the delete fails.
    pub fn prune_changes(&self, revision: Revision) -> Result<()> {
        lock(&self.writer).execute("DELETE FROM changes WHERE rev < ?1", [revision.0])?;
        Ok(())
    }
}

/// Runs `read` on `connection` in one read transaction, ended whatever `read` returns: SQLite
/// takes its snapshot at the first statement and holds it to the end.
fn read_in_one_state<T>(connection: &Connection, read: impl FnOnce(&Reader<'_>) -> Result<T>) -> Result<T> {
    let transaction = connection.unchecked_transaction()?;
    // Nothing is written: committing only ends the snapshot; on an error, dropping the
    // transaction ends it.
    let value = read(&Reader::new(&transaction))?;
    transaction.commit()?;
    Ok(value)
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    // A panic while holding the lock left no transaction open (it rolled back on drop).
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn connect(path: &Path) -> Result<Connection> {
    let connection = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    connection.busy_timeout(std::time::Duration::from_secs(5))?;
    connection.pragma_update(None, "journal_mode", "WAL")?;
    connection.pragma_update(None, "synchronous", "NORMAL")?;
    connection.pragma_update(None, "foreign_keys", "ON")?;
    Ok(connection)
}

/// A read-only connection: the writer created the file and set WAL, which persists in it.
fn connect_reader(path: &Path) -> Result<Connection> {
    let connection =
        Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
    connection.busy_timeout(std::time::Duration::from_secs(5))?;
    Ok(connection)
}

/// Migrates user data and rebuilds the cache when needed, in one transaction. Foreign keys are off
/// meanwhile, as SQLite asks of a migration rebuilding a table others name (dropping it would
/// delete what names it): the migrations applied are checked against them before committing.
fn migrate(connection: &mut Connection) -> Result<()> {
    // A pragma a transaction ignores: set before it, back on after.
    connection.pragma_update(None, "foreign_keys", "OFF")?;
    let migrated = migrate_unchecked(connection);
    connection.pragma_update(None, "foreign_keys", "ON")?;
    migrated
}

fn migrate_unchecked(connection: &mut Connection) -> Result<()> {
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let applied: i64 = transaction.pragma_query_value(None, "user_version", |row| row.get(0))?;
    let known = i64::try_from(MIGRATIONS.len()).unwrap_or(i64::MAX);
    if applied > known {
        return Err(Error::TooNew { found: applied, known });
    }
    for migration in MIGRATIONS.iter().skip(usize::try_from(applied).unwrap_or(usize::MAX)) {
        transaction.execute_batch(migration)?;
    }
    if applied < known {
        let broken: i64 =
            transaction.query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |row| row.get(0))?;
        if broken > 0 {
            return Err(Error::Corrupt {
                column: "foreign keys",
                reason: format!("{broken} rows name a row that is gone after migrating"),
            });
        }
    }
    transaction.pragma_update(None, "user_version", known)?;
    transaction.execute(
        "INSERT INTO meta (name, value) VALUES ('revision', '0') ON CONFLICT (name) DO NOTHING",
        [],
    )?;

    // `meta.value` is TEXT: read it as such (an i64 read fails, and would wipe the cache on
    // every open).
    let cache_version: Option<i64> = transaction
        .query_row("SELECT value FROM meta WHERE name = 'cache_version'", [], |row| {
            row.get::<_, String>(0)
        })
        .optional()?
        .and_then(|value| value.parse().ok());
    if cache_version != Some(CACHE_VERSION) {
        for table in CACHE_TABLES {
            transaction.execute_batch(&format!("DROP TABLE IF EXISTS {table};"))?;
        }
        transaction.execute_batch(CACHE)?;
        transaction.execute(
            "INSERT INTO meta (name, value) VALUES ('cache_version', ?1) ON CONFLICT (name) DO UPDATE SET value = ?1",
            [CACHE_VERSION.to_string()],
        )?;
    }
    transaction.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests;
