use std::collections::BTreeMap;

use gargouille_model::agent::ConfigValue;
use gargouille_model::{Care, FeedEntry, Item, ItemKey, Quota, Revision, Section, Timestamp};

use crate::read::Tier;
use rusqlite::{OptionalExtension as _, Transaction, params};

use crate::{Change, Entity, Result};

/// Writes, inside one transaction ([`crate::Store::write`]). Each records what it touched.
#[derive(Debug)]
pub struct Writer<'a> {
    pub(crate) transaction: &'a Transaction<'a>,
    pub(crate) revision: Revision,
    /// What was touched, and for a transcript the first entry changed.
    touched: BTreeMap<(Entity, String), Option<i64>>,
    /// Sessions whose entries changed: their row is updated once, when the transaction ends.
    pub(crate) session_rows: BTreeMap<i64, crate::sessions::SessionRow>,
}

/// Where a write came from. (The first migration also allows `cli`, from a command-line client
/// that no longer exists; applied migrations are never edited.)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// A click in the desktop app.
    Click,
    /// A follow-up of another write.
    FollowUp,
    /// An agent session.
    Agent,
}

impl Origin {
    fn as_str(self) -> &'static str {
        match self {
            Self::Click => "click",
            Self::FollowUp => "follow_up",
            Self::Agent => "agent",
        }
    }
}

/// How a feed is polled, kept between polls.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FeedCursor {
    /// Where to continue from.
    pub cursor: Option<String>,
    /// For a conditional request.
    pub etag: Option<String>,
    /// When to poll next.
    pub next_poll_at: Option<Timestamp>,
    /// When it was last polled.
    pub last_poll_at: Option<Timestamp>,
    /// What went wrong last time, if something did.
    pub last_error: Option<String>,
}

/// What is still wrong with a connection reached through one of its feeds: another feed's
/// failure ([`Writer::connection_reached`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StillFailing<'a> {
    /// What the other feed failed on.
    pub error: &'a str,
    /// Since when a feed of it cannot reach it, if one cannot.
    pub offline_since: Option<Timestamp>,
}

impl<'a> Writer<'a> {
    pub(crate) fn new(transaction: &'a Transaction<'a>, revision: Revision) -> Self {
        Self {
            transaction,
            revision,
            touched: BTreeMap::new(),
            session_rows: BTreeMap::new(),
        }
    }

    pub(crate) fn into_changes(self) -> Vec<Change> {
        self.touched
            .into_iter()
            .map(|((entity, key), from_seq)| Change { entity, key, from_seq })
            .collect()
    }

    pub(crate) fn touch(&mut self, entity: Entity, key: impl Into<String>) {
        self.touched.entry((entity, key.into())).or_insert(None);
    }

    /// Touches `key`'s transcript from entry `seq` on (the first one changed is kept).
    pub(crate) fn touch_from(&mut self, entity: Entity, key: impl Into<String>, seq: i64) {
        let from = self.touched.entry((entity, key.into())).or_insert(None);
        *from = Some(from.map_or(seq, |from| from.min(seq)));
    }

    /// Stores what a poll of `feed` (read through `connection`) returned. With `complete`, entries
    /// missing from `entries` leave the feed (the items themselves stay cached).
    ///
    /// # Errors
    ///
    /// When a statement fails.
    pub fn put_feed(&mut self, feed: &str, connection: &str, entries: &[FeedEntry], complete: bool) -> Result<()> {
        self.ensure_feed(feed, connection)?;
        // Which poll of this feed this is: entries not returned by it leave when it is complete.
        // A sequence, not the clock: two polls in one millisecond, or a clock stepping back,
        // must not leave entries behind.
        let seq: i64 = self.transaction.query_row(
            "SELECT COALESCE(MAX(seen_seq), 0) + 1 FROM feed_items WHERE feed = ?1",
            [feed],
            |row| row.get(0),
        )?;
        let mut membership_changed = false;
        for entry in entries {
            if !entry.keep_stored_item || !self.has_item(&entry.item.key)? {
                self.put_item(&entry.item)?;
            }
            let key = entry.item.key.to_string();
            let reason = entry.reason.map(gargouille_model::Reason::as_str);
            // Only a new entry, or a change of what lists show, counts as a change of the feed.
            membership_changed |= self.transaction.execute(
                "INSERT INTO feed_items (feed, key, thread, reason, unread, position, board_status, board_color, seen_seq)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
                 ON CONFLICT (feed, key) DO UPDATE SET thread = ?3, reason = ?4, unread = ?5, position = ?6,
                   board_status = ?7, board_color = ?8
                 WHERE (feed_items.thread, feed_items.reason, feed_items.unread, feed_items.position,
                        feed_items.board_status, feed_items.board_color) IS NOT (?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    feed,
                    key,
                    entry.thread,
                    reason,
                    entry.unread,
                    entry.position,
                    entry.board_status,
                    entry.board_color,
                    seq
                ],
            )? > 0;
            self.transaction.execute(
                "UPDATE feed_items SET seen_seq = ?3 WHERE feed = ?1 AND key = ?2",
                params![feed, key, seq],
            )?;
        }
        if complete {
            membership_changed |= self.transaction.execute(
                "DELETE FROM feed_items WHERE feed = ?1 AND seen_seq < ?2",
                params![feed, seq],
            )? > 0;
        }
        if membership_changed {
            self.touch(Entity::Feed, feed);
        }
        Ok(())
    }

    /// Stores how `feed` is polled.
    ///
    /// # Errors
    ///
    /// When a statement fails.
    pub fn put_feed_cursor(&mut self, feed: &str, connection: &str, cursor: &FeedCursor) -> Result<()> {
        self.ensure_feed(feed, connection)?;
        self.transaction.execute(
            "UPDATE feed_state SET cursor = ?2, etag = ?3, next_poll_at = ?4, last_poll_at = ?5, last_error = ?6 WHERE feed = ?1",
            params![
                feed,
                cursor.cursor,
                cursor.etag,
                cursor.next_poll_at.map(|at| at.0),
                cursor.last_poll_at.map(|at| at.0),
                cursor.last_error,
            ],
        )?;
        Ok(())
    }

    /// Stores an item from a source (feeds call it; lookups too). Its stored version
    /// (`updated_at`) never goes back: one source may say an older time than another said
    /// (a GitHub notification newer than its subject, read on its own later), and the details
    /// read at a version and the "done" kept for one stay true until the item really changes.
    ///
    /// # Errors
    ///
    /// When a statement fails or `ext` cannot be serialized.
    pub fn put_item(&mut self, item: &Item) -> Result<()> {
        let key = item.key.to_string();
        let container = (!item.key.path().is_empty()).then(|| item.key.path());
        let number = match item.key.item() {
            gargouille_model::ItemRef::Issue(number)
            | gargouille_model::ItemRef::Change(number)
            | gargouille_model::ItemRef::Stack(number) => number.to_string(),
            gargouille_model::ItemRef::Ticket(ticket) => ticket.clone(),
        };
        let ext = item.ext.as_ref().map(serde_json::Value::to_string);
        let changed = self.transaction.execute(
            "INSERT INTO items (key, kind, host, connection, item_type, container, number, title, state, url, author,
                                author_is_bot, created_at, updated_at, ext, rev, author_avatar,
                                stack_changes, stack_merged)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19)
             ON CONFLICT (key) DO UPDATE SET connection = ?4, item_type = ?5, title = ?8, state = ?9, url = ?10,
               author = ?11, author_is_bot = ?12, created_at = ?13, updated_at = MAX(items.updated_at, ?14),
               ext = ?15, rev = ?16, author_avatar = ?17, stack_changes = ?18, stack_merged = ?19
             WHERE (items.connection, items.item_type, items.title, items.state, items.url, items.author,
                    items.author_is_bot, items.created_at, items.updated_at, items.ext, items.author_avatar,
                    items.stack_changes, items.stack_merged)
                IS NOT (?4, ?5, ?8, ?9, ?10, ?11, ?12, ?13, MAX(items.updated_at, ?14), ?15, ?17, ?18, ?19)",
            params![
                key,
                item.key.kind(),
                item.key.host(),
                item.connection,
                item.item_type.as_str(),
                container,
                number,
                item.title,
                item.state.as_str(),
                item.url,
                item.author,
                item.author_is_bot,
                item.created_at.map(|at| at.0),
                item.updated_at.0,
                ext,
                self.revision.0,
                item.author_avatar,
                item.stack.map(|stack| stack.changes),
                item.stack.map(|stack| stack.merged),
            ],
        )?;
        let labels_changed = self.put_labels(&key, item)?;
        if changed > 0 || labels_changed {
            self.index_item(&key, item)?;
            self.touch(Entity::Item, key);
        }
        Ok(())
    }

    /// Stores `item` as read on its own from its source (a conditional read of that one item),
    /// with the validator it was read with (`None` forgets the previous one) and when (`now`).
    /// Unchanged fields move only `validator` and `read_at`: nothing touched, nothing indexed, as
    /// [`put_details`](Self::put_details) does.
    ///
    /// # Errors
    ///
    /// When a statement fails or `ext` cannot be serialized.
    pub fn put_item_read(&mut self, item: &Item, validator: Option<&str>, now: Timestamp) -> Result<()> {
        self.put_item(item)?;
        self.transaction.execute(
            "UPDATE items SET validator = ?2, read_at = ?3 WHERE key = ?1",
            params![item.key.to_string(), validator, now.0],
        )?;
        Ok(())
    }

    /// A conditional read of `key` answered "unchanged" at `now`: only its `read_at` moves;
    /// nothing touched.
    ///
    /// # Errors
    ///
    /// When a statement fails.
    pub fn item_confirmed(&mut self, key: &ItemKey, now: Timestamp) -> Result<()> {
        self.transaction.execute(
            "UPDATE items SET read_at = ?2 WHERE key = ?1",
            params![key.to_string(), now.0],
        )?;
        Ok(())
    }

    fn has_item(&self, key: &ItemKey) -> Result<bool> {
        Ok(self
            .transaction
            .query_row("SELECT 1 FROM items WHERE key = ?1", [key.to_string()], |_| Ok(()))
            .optional()?
            .is_some())
    }

    /// Stores an item's details as read from its source, with what identifies that version and
    /// the item's update time (`version`) they were read at. Unchanged sections, read at the same
    /// version, touch nothing.
    ///
    /// # Errors
    ///
    /// When the item is not cached, or a statement fails.
    pub fn put_details(
        &mut self,
        key: &ItemKey,
        sections: &[Section],
        validator: Option<&str>,
        version: Timestamp,
        now: Timestamp,
    ) -> Result<()> {
        let key = key.to_string();
        let json = serde_json::to_string(sections).map_err(|error| crate::Error::Corrupt {
            column: "details.sections",
            reason: error.to_string(),
        })?;
        let changed = self.transaction.execute(
            "INSERT INTO details (key, sections, validator, version, fetched_at, rev)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT (key) DO UPDATE SET sections = ?2, validator = ?3, version = ?4, fetched_at = ?5, rev = ?6
             WHERE details.sections IS NOT ?2 OR details.version IS NOT ?4",
            params![key, json, validator, version.0, now.0, self.revision.0],
        )?;
        if changed > 0 {
            self.prune_comment_folds(&key, sections)?;
            self.index_details(&key, sections)?;
            self.touch(Entity::Details, key);
        } else {
            // Same sections: only remember when they were last confirmed.
            self.transaction.execute(
                "UPDATE details SET validator = ?2, fetched_at = ?3 WHERE key = ?1",
                params![key, validator, now.0],
            )?;
        }
        Ok(())
    }

    /// Replaces the sections of `key`'s stored details alone, part of them read again on its own
    /// (running checks read live): their validator, the item's version they were read at and
    /// when they were read stay those of the whole read, so details stale for the item stay
    /// stale. Unchanged sections touch nothing; nothing is written where no details are stored.
    ///
    /// # Errors
    ///
    /// When a statement fails.
    pub fn put_details_sections(&mut self, key: &ItemKey, sections: &[Section]) -> Result<()> {
        let key = key.to_string();
        let json = serde_json::to_string(sections).map_err(|error| crate::Error::Corrupt {
            column: "details.sections",
            reason: error.to_string(),
        })?;
        let changed = self.transaction.execute(
            "UPDATE details SET sections = ?2, rev = ?3 WHERE key = ?1 AND sections IS NOT ?2",
            params![key, json, self.revision.0],
        )?;
        if changed > 0 {
            self.prune_comment_folds(&key, sections)?;
            self.index_details(&key, sections)?;
            self.touch(Entity::Details, key);
        }
        Ok(())
    }

    /// `key`'s stored details were confirmed current at `now`, the item being at `version` (its
    /// source answered "unchanged"): the rules may read them for that version.
    ///
    /// # Errors
    ///
    /// When a statement fails.
    pub fn details_confirmed(&mut self, key: &ItemKey, version: Timestamp, now: Timestamp) -> Result<()> {
        let key = key.to_string();
        let changed = self.transaction.execute(
            "UPDATE details SET version = ?2, fetched_at = ?3, rev = ?4 WHERE key = ?1 AND version IS NOT ?2",
            params![key, version.0, now.0, self.revision.0],
        )?;
        if changed > 0 {
            self.touch(Entity::Details, key);
        } else {
            self.transaction
                .execute("UPDATE details SET fetched_at = ?2 WHERE key = ?1", params![key, now.0])?;
        }
        Ok(())
    }

    fn put_labels(&self, key: &str, item: &Item) -> Result<bool> {
        let mut stored = self
            .transaction
            .prepare("SELECT name, color FROM item_labels WHERE key = ?1 ORDER BY name")?;
        let before: Vec<(String, Option<String>)> = stored
            .query_map([key], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let mut after: Vec<(String, Option<String>)> = item
            .labels
            .iter()
            .map(|label| (label.name.clone(), label.color.clone()))
            .collect();
        after.sort();
        after.dedup_by(|a, b| a.0 == b.0);
        if before == after {
            return Ok(false);
        }
        self.transaction
            .execute("DELETE FROM item_labels WHERE key = ?1", [key])?;
        let mut insert = self
            .transaction
            .prepare("INSERT INTO item_labels (key, name, color) VALUES (?1, ?2, ?3)")?;
        for (name, color) in &after {
            insert.execute(params![key, name, color])?;
        }
        Ok(true)
    }

    fn ensure_feed(&mut self, feed: &str, connection: &str) -> Result<()> {
        self.transaction.execute(
            "INSERT INTO connection_state (connection, rev) VALUES (?1, ?2) ON CONFLICT (connection) DO NOTHING",
            params![connection, self.revision.0],
        )?;
        self.transaction.execute(
            "INSERT INTO feed_state (feed, connection) VALUES (?1, ?2) ON CONFLICT (feed) DO UPDATE SET connection = ?2",
            params![feed, connection],
        )?;
        Ok(())
    }

    /// Marks `key` done at `now`. It comes back when the source changes it after this.
    ///
    /// # Errors
    ///
    /// When a statement fails.
    pub fn mark_done(&mut self, key: &ItemKey, now: Timestamp) -> Result<()> {
        let key = self.state_row(key)?;
        let version: Option<i64> = self
            .transaction
            .query_row("SELECT updated_at FROM items WHERE key = ?1", [&key], |row| row.get(0))
            .optional()?;
        self.transaction.execute(
            "UPDATE item_state SET done_at = ?2, done_version = ?3, rev = ?4 WHERE key = ?1",
            // Not cached: done as of now, so a later update brings it back.
            params![key, now.0, version.unwrap_or(now.0), self.revision.0],
        )?;
        Ok(())
    }

    /// Takes `key` out of done.
    ///
    /// # Errors
    ///
    /// When a statement fails.
    pub fn reopen(&mut self, key: &ItemKey) -> Result<()> {
        let key = self.state_row(key)?;
        self.transaction.execute(
            "UPDATE item_state SET done_at = NULL, done_version = NULL, rev = ?2 WHERE key = ?1",
            params![key, self.revision.0],
        )?;
        Ok(())
    }

    /// Records the user's own verdict on `key` (`None`: back to what the rules and brief say). It
    /// holds until the source changes the item after this.
    ///
    /// # Errors
    ///
    /// When a statement fails.
    pub fn set_care(&mut self, key: &ItemKey, care: Option<Care>, now: Timestamp) -> Result<()> {
        let key = self.state_row(key)?;
        let version: Option<i64> = self
            .transaction
            .query_row("SELECT updated_at FROM items WHERE key = ?1", [&key], |row| row.get(0))
            .optional()?;
        let version = care.map(|_| version.unwrap_or(now.0));
        self.transaction.execute(
            "UPDATE item_state SET care = ?2, care_at = ?3, care_version = ?4, rev = ?5 WHERE key = ?1",
            params![
                key,
                care.map(Care::as_str),
                care.map(|_| now.0),
                version,
                self.revision.0
            ],
        )?;
        Ok(())
    }

    /// Records that the user opened `key` in Gargouille (a tab showed it), at `now`
    /// ([`UserState::read_at`](crate::UserState::read_at)): what the command palette lists as
    /// opened lately ([`Reader::items_opened_lately`](crate::Reader::items_opened_lately)).
    /// Never the source's read state. No change is recorded: no list shows it, so no round is
    /// woken; the palette reads it as it opens. Never earlier than the last item opened: items
    /// opened within one millisecond keep the order they were opened in.
    ///
    /// # Errors
    ///
    /// When a statement fails.
    pub fn mark_opened(&mut self, key: &ItemKey, now: Timestamp) -> Result<()> {
        self.transaction.execute(
            "INSERT INTO item_state (key, read_at, rev)
               VALUES (?1, max(?2, (SELECT coalesce(max(read_at), 0) + 1 FROM item_state)), ?3)
             ON CONFLICT (key) DO UPDATE SET read_at = excluded.read_at",
            params![key.to_string(), now.0, self.revision.0],
        )?;
        Ok(())
    }

    /// Makes sure `key` has a row in `item_state` and records the change; returns the key as text.
    fn state_row(&mut self, key: &ItemKey) -> Result<String> {
        let key = key.to_string();
        self.transaction.execute(
            "INSERT INTO item_state (key, rev) VALUES (?1, ?2) ON CONFLICT (key) DO NOTHING",
            params![key, self.revision.0],
        )?;
        self.touch(Entity::ItemState, key.clone());
        Ok(key)
    }

    /// Records that a request through `connection` succeeded: `quota`, when the response had
    /// one, replaces the stored one. It is reachable and nothing is wrong with it, unless `still`
    /// says what another of its feeds still fails on.
    ///
    /// # Errors
    ///
    /// When a statement fails.
    pub fn connection_reached(
        &mut self,
        connection: &str,
        quota: Option<Quota>,
        still: Option<StillFailing<'_>>,
    ) -> Result<()> {
        let changed = self.transaction.execute(
            "INSERT INTO connection_state (connection, quota_remaining, quota_limit, quota_reset_at,
                                           offline_since, last_error, rev)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT (connection) DO UPDATE SET
               quota_remaining = COALESCE(?2, quota_remaining), quota_limit = COALESCE(?3, quota_limit),
               quota_reset_at = COALESCE(?4, quota_reset_at), offline_since = ?5, last_error = ?6, rev = ?7
             WHERE (connection_state.quota_remaining, connection_state.quota_limit, connection_state.quota_reset_at,
                    connection_state.offline_since, connection_state.last_error)
                IS NOT (COALESCE(?2, connection_state.quota_remaining), COALESCE(?3, connection_state.quota_limit),
                        COALESCE(?4, connection_state.quota_reset_at), ?5, ?6)",
            params![
                connection,
                quota.and_then(|quota| i64::try_from(quota.remaining).ok()),
                quota.and_then(|quota| i64::try_from(quota.limit).ok()),
                quota.and_then(|quota| quota.reset_at).map(|at| at.0),
                still.and_then(|still| still.offline_since).map(|at| at.0),
                still.map(|still| still.error),
                self.revision.0,
            ],
        )?;
        if changed > 0 {
            self.touch(Entity::Connection, connection);
        }
        Ok(())
    }

    /// Records that a request through `connection` failed with `error`; `offline_since` is since
    /// when one of its feeds cannot reach it, if one cannot (the engine knows its feeds). The
    /// quota and login stay.
    ///
    /// # Errors
    ///
    /// When a statement fails.
    pub fn connection_failed(&mut self, connection: &str, error: &str, offline_since: Option<Timestamp>) -> Result<()> {
        let changed = self.transaction.execute(
            "INSERT INTO connection_state (connection, offline_since, last_error, rev) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (connection) DO UPDATE SET offline_since = ?2, last_error = ?3, rev = ?4
             WHERE connection_state.offline_since IS NOT ?2 OR connection_state.last_error IS NOT ?3",
            params![connection, offline_since.map(|at| at.0), error, self.revision.0],
        )?;
        if changed > 0 {
            self.touch(Entity::Connection, connection);
        }
        Ok(())
    }

    /// Logs a write about to be sent; returns its id for [`Writer::finish_write`].
    ///
    /// # Errors
    ///
    /// When a statement fails.
    #[allow(clippy::too_many_arguments, reason = "one column each, named at the call site")]
    pub fn start_write(
        &mut self,
        key: &ItemKey,
        connection: &str,
        action: &str,
        payload: Option<&serde_json::Value>,
        origin: Origin,
        parent: Option<i64>,
        now: Timestamp,
    ) -> Result<i64> {
        self.start_write_about(&key.to_string(), connection, action, payload, origin, parent, now)
    }

    /// Logs a write about to be sent about `about`, something else than an item: a repository
    /// (`github:github.com/acme/widget`) pushed to, a pull request opened in it. Its id for
    /// [`Writer::finish_write`].
    ///
    /// # Errors
    ///
    /// When a statement fails.
    #[allow(clippy::too_many_arguments, reason = "one column each, named at the call site")]
    pub fn start_write_about(
        &mut self,
        about: &str,
        connection: &str,
        action: &str,
        payload: Option<&serde_json::Value>,
        origin: Origin,
        parent: Option<i64>,
        now: Timestamp,
    ) -> Result<i64> {
        self.transaction.execute(
            "INSERT INTO write_log (at, connection, key, action, payload, origin, parent, status)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'pending')",
            params![
                now.0,
                connection,
                about,
                action,
                payload.map(serde_json::Value::to_string),
                origin.as_str(),
                parent
            ],
        )?;
        Ok(self.transaction.last_insert_rowid())
    }

    /// Records how a logged write ended.
    ///
    /// # Errors
    ///
    /// When a statement fails.
    pub fn finish_write(&mut self, id: i64, error: Option<&str>, link: Option<&str>) -> Result<()> {
        self.transaction.execute(
            "UPDATE write_log SET status = ?2, error = ?3, link = ?4 WHERE id = ?1",
            params![id, if error.is_some() { "error" } else { "ok" }, error, link],
        )?;
        Ok(())
    }

    /// Records that the user was told about `key` at this `version`, so they are not told again.
    /// Returns whether it is new: `false` when the user was already told about this version, so
    /// checking and recording are one step and two callers cannot both tell.
    ///
    /// # Errors
    ///
    /// When a statement fails.
    pub fn record_notified(&mut self, key: &ItemKey, version: Timestamp, tier: Tier, now: Timestamp) -> Result<bool> {
        let inserted = self.transaction.execute(
            "INSERT INTO notified (key, version, tier, at) VALUES (?1, ?2, ?3, ?4) ON CONFLICT (key, version) DO NOTHING",
            params![key.to_string(), version.0, tier.as_str(), now.0],
        )?;
        Ok(inserted > 0)
    }

    /// Remembers that the user set config option `config_id` of agent `agent`'s sessions to
    /// `value`, replacing what they set before. Nothing lists choices: no change is recorded.
    ///
    /// # Errors
    ///
    /// When a statement fails.
    pub fn set_agent_choice(
        &mut self,
        agent: &str,
        config_id: &str,
        value: &ConfigValue,
        now: Timestamp,
    ) -> Result<()> {
        let (kind, value) = match value {
            ConfigValue::Id(id) => ("id", id.clone()),
            ConfigValue::Boolean(value) => ("boolean", value.to_string()),
        };
        self.transaction.execute(
            "INSERT INTO agent_choices (agent, config_id, type, value, at) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (agent, config_id) DO UPDATE SET type = ?3, value = ?4, at = ?5",
            params![agent, config_id, kind, value, now.0],
        )?;
        Ok(())
    }
}
