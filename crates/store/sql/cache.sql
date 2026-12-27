-- The cache: everything here can be rebuilt by reading the sources again. When CACHE_VERSION
-- changes (crates/store/src/lib.rs), these tables are dropped and created again from this file;
-- user data is not touched. Times are Unix milliseconds (UTC); see sql/user/0001.sql for the
-- conventions.

-- One row per item, whichever feed or lookup brought it.
CREATE TABLE items (
  id             INTEGER PRIMARY KEY,           -- its row in item_search (kept by VACUUM, unlike a plain rowid)
  key            TEXT NOT NULL UNIQUE,
  kind           TEXT NOT NULL,                 -- source kind: github, gitlab, jira
  host           TEXT NOT NULL,                 -- github.com, gitlab.acme.com, issues.redhat.com
  connection     TEXT NOT NULL,                 -- connection id (sources.toml) that last read it: its tokens
  item_type      TEXT NOT NULL CHECK (item_type IN ('issue','pull_request','merge_request','ticket','discussion','advisory','release','milestone','commit','stack')),
  container      TEXT,                          -- acme/widget, group/app, OCPBUGS
  number         TEXT NOT NULL,                 -- 12, 34, OCPBUGS-1, a tag, a sha
  title          TEXT NOT NULL,
  state          TEXT NOT NULL CHECK (state IN ('open','draft','merged','closed','done','unknown')),
  url            TEXT NOT NULL,
  author         TEXT,
  author_is_bot  INTEGER NOT NULL DEFAULT 0 CHECK (author_is_bot IN (0,1)),
  author_avatar  TEXT,                          -- the author's picture (a URL), where the source keeps it
  created_at     INTEGER,
  updated_at     INTEGER NOT NULL,              -- source's update time: re-briefs, "comes back after done"
  stack_changes  INTEGER CHECK (stack_changes >= 0),  -- a stack's: how many changes it holds
  stack_merged   INTEGER CHECK ((stack_merged IS NULL) = (stack_changes IS NULL)),  -- how many are merged
  ext            TEXT CHECK (ext IS NULL OR json_valid(ext)),  -- what only this kind reads; small
  validator      TEXT,                          -- what identifies it as last read on its own (an ETag): a conditional read; feeds leave it
  read_at        INTEGER,                       -- when it was last read on its own, changed or not
  rev            INTEGER NOT NULL
) STRICT;
CREATE INDEX items_updated   ON items (updated_at DESC);
CREATE INDEX items_container ON items (kind, host, container);
CREATE INDEX items_rev       ON items (rev);
CREATE INDEX items_number    ON items (number COLLATE NOCASE, updated_at DESC, key);

-- The full-text index of the items (the command palette's search), one row per item, its rowid
-- the item's id. The writer keeps it in step with items, item_labels and details, in the same
-- transaction: what an item says of itself (title, reference, author, repository, labels) as it
-- is stored, what its details say (description, comments) once they are read.
CREATE VIRTUAL TABLE item_search USING fts5 (
  title, reference, author, repository, labels, description, comments,
  tokenize = 'unicode61 remove_diacritics 2',
  prefix = '2 3'
);
-- Its ranking (`ORDER BY rank`), each column's weight in bm25: what an item says of itself weighs
-- more than a word deep in its text.
INSERT INTO item_search (item_search, rank) VALUES ('rank', 'bm25(10.0, 8.0, 3.0, 3.0, 3.0, 1.0, 0.5)');

-- Labels, so lists show coloured labels without opening the item.
CREATE TABLE item_labels (
  key   TEXT NOT NULL REFERENCES items (key) ON DELETE CASCADE,
  name  TEXT NOT NULL,
  color TEXT,
  PRIMARY KEY (key, name)
) STRICT;

-- Why an item is in a feed. Notifications have a reason per thread; boards have a status.
CREATE TABLE feed_items (
  feed         TEXT NOT NULL REFERENCES feed_state (feed) ON DELETE CASCADE,
  key          TEXT NOT NULL REFERENCES items (key) ON DELETE CASCADE,
  thread       TEXT,                          -- source's own id: notification thread, todo id (mark done)
  reason       TEXT CHECK (reason IN ('review_requested','mention','team_mention','assigned','author','comment','state_change','ci_failed','security_alert','approval_required','unmergeable','subscribed','watching','other')),
  unread       INTEGER NOT NULL DEFAULT 0 CHECK (unread IN (0,1)),
  position     INTEGER,                       -- board order
  board_status TEXT,                          -- Projects v2 / Jira status
  board_color  TEXT,
  seen_seq     INTEGER NOT NULL,              -- the feed's poll sequence that last returned it
  PRIMARY KEY (feed, key)
) STRICT;
CREATE INDEX feed_items_key ON feed_items (key);

-- What the item panel shows: typed sections (Vec<Section>), re-read on open or while visible.
CREATE TABLE details (
  key        TEXT PRIMARY KEY REFERENCES items (key) ON DELETE CASCADE,
  sections   TEXT NOT NULL CHECK (json_valid(sections)),
  validator  TEXT,                            -- ETag or updated_at the sections were read at
  version    INTEGER,                         -- the item's updated_at they were read at (or confirmed)
  fetched_at INTEGER NOT NULL,
  rev        INTEGER NOT NULL
) STRICT;

-- Links the sources state (native) or that we parse from text: fixes, blocks, sub-issue…
CREATE TABLE relations (
  from_key TEXT NOT NULL REFERENCES items (key) ON DELETE CASCADE,
  to_key   TEXT NOT NULL,                     -- may not be cached yet: no foreign key
  relation TEXT NOT NULL CHECK (relation IN ('fixes','closes','blocks','blocked_by','parent','child','related','follow_up','part_of','backport_of')),
  origin   TEXT NOT NULL CHECK (origin IN ('native','parsed')),
  PRIMARY KEY (from_key, to_key, relation)
) STRICT;
CREATE INDEX relations_to ON relations (to_key);

-- Conditional polling and pacing, per feed (feed ids come from sources.toml).
CREATE TABLE feed_state (
  feed          TEXT PRIMARY KEY,
  connection    TEXT NOT NULL REFERENCES connection_state (connection) ON DELETE CASCADE,
  cursor        TEXT,                         -- since, page token…
  etag          TEXT,                         -- stored only when the whole feed was read
  next_poll_at  INTEGER,                      -- max(interval, server's poll interval, pacing)
  last_poll_at  INTEGER,
  last_error    TEXT
) STRICT;

-- What the status bar and diagnostics show, per connection (ids from sources.toml).
CREATE TABLE connection_state (
  connection      TEXT PRIMARY KEY,
  login           TEXT,
  scopes          TEXT,
  can_write       INTEGER NOT NULL DEFAULT 0 CHECK (can_write IN (0,1)),
  quota_remaining INTEGER,
  quota_limit     INTEGER,
  quota_reset_at  INTEGER,
  offline_since   INTEGER,
  last_error      TEXT,
  rev             INTEGER NOT NULL
) STRICT;

-- Conditional requests outside feeds (Actions jobs every 10 s while visible, details).
CREATE TABLE http_cache (
  connection TEXT NOT NULL REFERENCES connection_state (connection) ON DELETE CASCADE,
  url        TEXT NOT NULL,
  etag       TEXT,
  fetched_at INTEGER NOT NULL,
  PRIMARY KEY (connection, url)
) STRICT;

-- The repositories a connection lists for the clone picker: when it last listed them, and each
-- in the order given.
CREATE TABLE repository_lists (
  connection TEXT PRIMARY KEY REFERENCES connection_state (connection) ON DELETE CASCADE,
  read_at    INTEGER NOT NULL
) STRICT;

CREATE TABLE repositories (
  connection     TEXT NOT NULL REFERENCES repository_lists (connection) ON DELETE CASCADE,
  position       INTEGER NOT NULL,
  path           TEXT NOT NULL,
  default_branch TEXT,
  PRIMARY KEY (connection, path)
) STRICT;
