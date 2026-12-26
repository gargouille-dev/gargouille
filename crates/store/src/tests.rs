use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use gargouille_model::{Care, FeedEntry, Item, ItemKey, ItemState, ItemType, Label, Reason, Revision, Timestamp};

use crate::{CACHE_VERSION, Change, Entity, Error, StillFailing, Store};

/// A folder of its own under the system's temp directory, removed on drop.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "gargouille-store-{}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
            Timestamp::now().0
        ));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn db(&self) -> PathBuf {
        self.0.join("gargouille.db")
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn key(number: u64) -> ItemKey {
    ItemKey::change("github", "github.com", "acme/widget", number)
}

fn item(number: u64, updated_at: i64) -> Item {
    Item {
        key: key(number),
        connection: "github".into(),
        item_type: ItemType::PullRequest,
        title: format!("Change {number}"),
        state: ItemState::Open,
        url: format!("https://github.com/acme/widget/pull/{number}"),
        author: Some("octocat".into()),
        author_is_bot: false,
        created_at: None,
        updated_at: Timestamp(updated_at),
        labels: vec![Label {
            name: "bug".into(),
            color: Some("d73a4a".into()),
        }],
        stack: None,
        ext: Some(serde_json::json!({"draft": false})),
        author_avatar: None,
    }
}

fn entry(item: Item, reason: Reason) -> FeedEntry {
    FeedEntry {
        item,
        thread: Some("thread-1".into()),
        reason: Some(reason),
        unread: true,
        position: None,
        board_status: None,
        board_color: None,
        keep_stored_item: false,
    }
}

fn revision(store: &Store) -> Revision {
    store.read(|reader| reader.revision()).unwrap()
}

fn open(path: &Path) -> Store {
    Store::open(path).unwrap()
}

#[test]
fn a_new_store_starts_at_revision_zero_and_reopens() {
    let dir = TempDir::new();
    let store = open(&dir.db());
    assert_eq!(revision(&store), Revision(0));
    drop(store);
    let store = open(&dir.db());
    assert_eq!(revision(&store), Revision(0));
}

/// What one read reads is one state of the store: a write committed between two of its queries
/// is not seen by the second (#675).
#[test]
fn a_read_sees_one_state_of_the_store_whatever_is_written_meanwhile() {
    let dir = TempDir::new();
    let store = open(&dir.db());
    store
        .write(|w| w.put_feed("notifications", "github", &[entry(item(1, 100), Reason::Mention)], true))
        .unwrap();
    let (before, after) = store
        .read(|r| {
            let before = (r.revision()?, r.item(&key(1))?.map(|item| item.updated_at));
            store
                .write(|w| w.put_feed("notifications", "github", &[entry(item(1, 200), Reason::Mention)], true))
                .unwrap();
            let after = (r.revision()?, r.item(&key(1))?.map(|item| item.updated_at));
            Ok((before, after))
        })
        .unwrap();
    assert_eq!(after, before, "the write is not seen by the read it happened in");
    assert_eq!(
        store.read(|r| r.item(&key(1))).unwrap().map(|item| item.updated_at),
        Some(Timestamp(200)),
        "the next read sees it"
    );
}

#[test]
fn the_cache_survives_a_reopen() {
    let dir = TempDir::new();
    let store = open(&dir.db());
    store
        .write(|w| w.put_feed("notifications", "github", &[entry(item(1, 100), Reason::Mention)], true))
        .unwrap();
    drop(store);
    let store = open(&dir.db());
    assert!(store.read(|r| r.item(&key(1))).unwrap().is_some());
    assert_eq!(
        store.read(|r| r.thread(&key(1), "github")).unwrap().as_deref(),
        Some("thread-1")
    );
}

#[test]
fn a_poll_is_stored_and_read_back_with_its_labels_and_reason() {
    let dir = TempDir::new();
    let store = open(&dir.db());
    let ((), commit) = store
        .write(|w| {
            w.put_feed(
                "notifications",
                "github",
                &[entry(item(1, 100), Reason::ReviewRequested)],
                true,
            )
        })
        .unwrap();

    assert_eq!(commit.revision, Revision(1));
    assert!(commit.changes.contains(&Change {
        entity: Entity::Item,
        key: key(1).to_string(),
        from_seq: None,
    }));
    assert!(commit.changes.contains(&Change {
        entity: Entity::Feed,
        key: "notifications".into(),
        from_seq: None,
    }));

    let rows = store.read(|r| r.feed("notifications")).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].item, item(1, 100));
    assert_eq!(rows[0].reason, Some(Reason::ReviewRequested));
    assert!(rows[0].unread);
}

#[test]
fn polling_the_same_data_again_changes_nothing() {
    let dir = TempDir::new();
    let store = open(&dir.db());
    let entries = [entry(item(1, 100), Reason::Mention)];
    store
        .write(|w| w.put_feed("notifications", "github", &entries, true))
        .unwrap();
    let ((), commit) = store
        .write(|w| w.put_feed("notifications", "github", &entries, true))
        .unwrap();
    assert!(commit.changes.is_empty(), "{:?}", commit.changes);
    assert_eq!(commit.revision, Revision(1), "no change, no new revision");
}

#[test]
fn a_new_author_avatar_is_a_change_of_the_item() {
    let dir = TempDir::new();
    let store = open(&dir.db());
    let entries = [entry(item(1, 100), Reason::Mention)];
    store
        .write(|w| w.put_feed("notifications", "github", &entries, true))
        .unwrap();
    let mut moved = item(1, 100);
    moved.author_avatar = Some("https://avatars.example/u/1?v=2".into());
    let ((), commit) = store
        .write(|w| {
            w.put_feed(
                "notifications",
                "github",
                &[entry(moved.clone(), Reason::Mention)],
                true,
            )
        })
        .unwrap();
    assert!(commit.changes.iter().any(|change| change.entity == Entity::Item));
    assert_eq!(store.read(|r| r.item(&key(1))).unwrap(), Some(moved));
}

#[test]
fn a_complete_poll_drops_entries_that_left_the_feed() {
    let dir = TempDir::new();
    let store = open(&dir.db());
    store
        .write(|w| {
            w.put_feed(
                "notifications",
                "github",
                &[
                    entry(item(1, 100), Reason::Mention),
                    entry(item(2, 100), Reason::Mention),
                ],
                true,
            )
        })
        .unwrap();
    store
        .write(|w| w.put_feed("notifications", "github", &[entry(item(2, 100), Reason::Mention)], true))
        .unwrap();
    let keys: Vec<_> = store
        .read(|r| r.feed("notifications"))
        .unwrap()
        .into_iter()
        .map(|row| row.item.key)
        .collect();
    assert_eq!(keys, [key(2)]);
    assert!(
        store.read(|r| r.item(&key(1))).unwrap().is_some(),
        "the item itself stays cached"
    );
}

#[test]
fn an_incomplete_poll_keeps_entries_it_did_not_reach() {
    let dir = TempDir::new();
    let store = open(&dir.db());
    store
        .write(|w| w.put_feed("notifications", "github", &[entry(item(1, 100), Reason::Mention)], true))
        .unwrap();
    store
        .write(|w| {
            w.put_feed(
                "notifications",
                "github",
                &[entry(item(2, 100), Reason::Mention)],
                false,
            )
        })
        .unwrap();
    assert_eq!(store.read(|r| r.feed("notifications")).unwrap().len(), 2);
}

#[test]
fn a_done_item_comes_back_when_its_source_changes_it() {
    let dir = TempDir::new();
    let store = open(&dir.db());
    store
        .write(|w| w.put_feed("notifications", "github", &[entry(item(1, 100), Reason::Mention)], true))
        .unwrap();
    let ((), commit) = store.write(|w| w.mark_done(&key(1), Timestamp(150))).unwrap();
    assert_eq!(
        commit.changes,
        [Change {
            entity: Entity::ItemState,
            key: key(1).to_string(),
            from_seq: None,
        }]
    );
    let state = store.read(|r| r.user_state(&key(1))).unwrap();
    assert!(state.is_done(Timestamp(100)));
    assert!(!state.is_done(Timestamp(200)), "a newer update brings it back");

    store.write(|w| w.reopen(&key(1))).unwrap();
    assert!(!store.read(|r| r.user_state(&key(1))).unwrap().is_done(Timestamp(100)));
}

/// A read of the item alone may give an older update time than its feed did (a GitHub
/// notification newer than its subject): the stored version never goes back, so its details stay
/// current and a done item stays done (#930).
#[test]
fn an_items_stored_version_never_goes_back() {
    let dir = TempDir::new();
    let store = open(&dir.db());
    store
        .write(|w| w.put_feed("notifications", "github", &[entry(item(1, 200), Reason::Mention)], true))
        .unwrap();

    let ((), same) = store
        .write(|w| w.put_item_read(&item(1, 150), Some("\"e1\""), Timestamp(5)))
        .unwrap();
    assert!(same.changes.is_empty(), "only an older update time: nothing changed");
    let stored = store.read(|r| r.item(&key(1))).unwrap().unwrap();
    assert_eq!(stored.updated_at, Timestamp(200));

    let mut merged = item(1, 150);
    merged.state = ItemState::Merged;
    let ((), moved) = store.write(|w| w.put_item(&merged)).unwrap();
    assert!(moved.changes.iter().any(|change| change.entity == Entity::Item));
    let stored = store.read(|r| r.item(&key(1))).unwrap().unwrap();
    assert_eq!(
        (stored.state, stored.updated_at),
        (ItemState::Merged, Timestamp(200)),
        "its fields move, its version stays"
    );

    store.write(|w| w.mark_done(&key(1), Timestamp(300))).unwrap();
    store
        .write(|w| w.put_feed("notifications", "github", &[entry(item(1, 200), Reason::Mention)], true))
        .unwrap();
    assert!(store.read(|r| r.user_state(&key(1))).unwrap().is_done(Timestamp(200)));
}

#[test]
fn the_users_verdict_is_kept_and_can_be_cleared() {
    let dir = TempDir::new();
    let store = open(&dir.db());
    store
        .write(|w| w.set_care(&key(1), Some(Care::Dismissed), Timestamp(1)))
        .unwrap();
    assert_eq!(
        store.read(|r| r.user_state(&key(1))).unwrap().care,
        Some(Care::Dismissed)
    );
    store.write(|w| w.set_care(&key(1), None, Timestamp(2))).unwrap();
    assert_eq!(store.read(|r| r.user_state(&key(1))).unwrap().care, None);
}

#[test]
fn the_users_verdict_holds_until_the_source_changes_the_item() {
    let dir = TempDir::new();
    let store = open(&dir.db());
    store
        .write(|w| w.put_feed("notifications", "github", &[entry(item(1, 100), Reason::Mention)], true))
        .unwrap();
    store
        .write(|w| w.set_care(&key(1), Some(Care::Later), Timestamp(150)))
        .unwrap();
    let state = store.read(|r| r.user_state(&key(1))).unwrap();
    assert_eq!(state.user_care(Timestamp(100)), Some(Care::Later));
    assert_eq!(state.user_care(Timestamp(200)), None, "a newer update hands it back");
}

#[test]
fn a_cache_version_change_wipes_the_cache_but_keeps_user_data() {
    let dir = TempDir::new();
    let store = open(&dir.db());
    store
        .write(|w| w.put_feed("notifications", "github", &[entry(item(1, 100), Reason::Mention)], true))
        .unwrap();
    store.write(|w| w.mark_done(&key(1), Timestamp(2))).unwrap();
    drop(store);

    let connection = rusqlite::Connection::open(dir.db()).unwrap();
    connection
        .execute(
            "UPDATE meta SET value = ?1 WHERE name = 'cache_version'",
            [(CACHE_VERSION - 1).to_string()],
        )
        .unwrap();
    drop(connection);

    let store = open(&dir.db());
    assert!(
        store.read(|r| r.item(&key(1))).unwrap().is_none(),
        "the cache was rebuilt"
    );
    assert!(
        store.read(|r| r.user_state(&key(1))).unwrap().done_at.is_some(),
        "user data survived"
    );
}

#[test]
fn changes_are_read_back_in_order_and_can_be_pruned() {
    let dir = TempDir::new();
    let store = open(&dir.db());
    store.write(|w| w.mark_done(&key(1), Timestamp(1))).unwrap();
    store.write(|w| w.mark_done(&key(2), Timestamp(2))).unwrap();
    let changes = store.read(|r| r.changes_since(Revision(0))).unwrap();
    let keys: Vec<_> = changes
        .iter()
        .map(|(rev, change)| (rev.0, change.key.clone()))
        .collect();
    assert_eq!(keys, [(1, key(1).to_string()), (2, key(2).to_string())]);

    store.prune_changes(Revision(2)).unwrap();
    assert_eq!(store.read(|r| r.changes_since(Revision(0))).unwrap().len(), 1);
}

#[test]
fn a_failed_write_leaves_nothing_behind() {
    let dir = TempDir::new();
    let store = open(&dir.db());
    let failed = store.write(|w| {
        w.mark_done(&key(1), Timestamp(1))?;
        Err::<(), _>(Error::Corrupt {
            column: "test",
            reason: "abort".into(),
        })
    });
    assert!(failed.is_err());
    assert_eq!(revision(&store), Revision(0));
    assert!(store.read(|r| r.user_state(&key(1))).unwrap().done_at.is_none());
}

#[test]
fn a_database_from_a_newer_version_is_refused() {
    let dir = TempDir::new();
    drop(open(&dir.db()));
    let connection = rusqlite::Connection::open(dir.db()).unwrap();
    connection.pragma_update(None, "user_version", 99).unwrap();
    drop(connection);
    assert!(matches!(Store::open(&dir.db()), Err(Error::TooNew { found: 99, .. })));
}

#[test]
fn a_write_is_logged_and_finished() {
    let dir = TempDir::new();
    let store = open(&dir.db());
    let (id, _) = store
        .write(|w| {
            w.start_write(
                &key(1),
                "github",
                "comment",
                Some(&serde_json::json!({"body": "hi"})),
                crate::Origin::Click,
                None,
                Timestamp(1),
            )
        })
        .unwrap();
    store
        .write(|w| w.finish_write(id, None, Some("https://example.com/c/1")))
        .unwrap();
    let writes = store.read(|r| r.writes(10)).unwrap();
    assert_eq!(writes.len(), 1);
    assert_eq!((writes[0].status.as_str(), writes[0].origin.as_str()), ("ok", "click"));
    assert_eq!(writes[0].link.as_deref(), Some("https://example.com/c/1"));
}

#[test]
fn notifications_are_remembered_per_version() {
    let dir = TempDir::new();
    let store = open(&dir.db());
    store
        .write(|w| w.record_notified(&key(1), Timestamp(100), crate::Tier::Interrupt, Timestamp(1)))
        .unwrap();
    assert!(store.read(|r| r.was_notified(&key(1), Timestamp(100))).unwrap());
    assert!(
        !store.read(|r| r.was_notified(&key(1), Timestamp(200))).unwrap(),
        "a newer version is news again"
    );
}

#[test]
fn connection_status_merges_instead_of_wiping() {
    let dir = TempDir::new();
    let store = open(&dir.db());
    let quota = gargouille_model::Quota {
        remaining: 4000,
        limit: 5000,
        reset_at: None,
    };
    let quota_of = |store: &Store| {
        let row = store.read(|r| r.connection_status("github")).unwrap().unwrap();
        (
            row.quota.map(|quota| quota.remaining),
            row.offline_since.map(|at| at.0),
            row.last_error,
        )
    };
    let ((), first) = store
        .write(|w| w.connection_reached("github", Some(quota), None))
        .unwrap();
    let ((), again) = store
        .write(|w| w.connection_reached("github", Some(quota), None))
        .unwrap();
    assert_eq!((first.changes.len(), again.changes.len()), (1, 0));

    // A 304 has no quota: the stored one stays.
    store.write(|w| w.connection_reached("github", None, None)).unwrap();
    assert_eq!(quota_of(&store), (Some(4000), None, None));

    // Offline, said twice: once is a change; the quota stays.
    store
        .write(|w| w.connection_failed("github", "VPN down", Some(Timestamp(10))))
        .unwrap();
    let ((), again) = store
        .write(|w| w.connection_failed("github", "VPN down", Some(Timestamp(10))))
        .unwrap();
    assert!(again.changes.is_empty(), "nothing changed");
    assert_eq!(quota_of(&store), (Some(4000), Some(10), Some("VPN down".into())));

    // Reached through one feed while another still fails: what that one says stays (#57).
    let failing = StillFailing {
        error: "boom",
        offline_since: Some(Timestamp(10)),
    };
    store
        .write(|w| w.connection_reached("github", None, Some(failing)))
        .unwrap();
    assert_eq!(quota_of(&store), (Some(4000), Some(10), Some("boom".into())));

    store.write(|w| w.connection_reached("github", None, None)).unwrap();
    assert_eq!(quota_of(&store), (Some(4000), None, None));
}

#[test]
fn a_notification_is_recorded_once() {
    let dir = TempDir::new();
    let store = open(&dir.db());
    let record = |store: &Store| {
        store
            .write(|w| w.record_notified(&key(1), Timestamp(100), crate::Tier::Interrupt, Timestamp(1)))
            .unwrap()
            .0
    };
    assert!(record(&store));
    assert!(!record(&store), "the second caller is told it is not new");
}

#[test]
fn an_entry_missing_from_a_complete_poll_leaves_whatever_the_clock_says() {
    let dir = TempDir::new();
    let store = open(&dir.db());
    let both = [
        entry(item(1, 100), Reason::Mention),
        entry(item(2, 100), Reason::Mention),
    ];
    store
        .write(|w| w.put_feed("notifications", "github", &both, true))
        .unwrap();
    store
        .write(|w| w.put_feed("notifications", "github", &both[..1], true))
        .unwrap();
    assert_eq!(store.read(|r| r.feed("notifications")).unwrap().len(), 1);
}

#[test]
fn done_on_an_item_not_cached_yet_still_comes_back() {
    let dir = TempDir::new();
    let store = open(&dir.db());
    store.write(|w| w.mark_done(&key(1), Timestamp(50))).unwrap();
    let state = store.read(|r| r.user_state(&key(1))).unwrap();
    assert!(state.is_done(Timestamp(40)));
    assert!(!state.is_done(Timestamp(60)), "a later update brings it back");
}

#[test]
fn a_feed_cursor_round_trips_and_entries_span_feeds() {
    let dir = TempDir::new();
    let store = open(&dir.db());
    let cursor = crate::FeedCursor {
        etag: Some("W/\"1\"".into()),
        next_poll_at: Some(Timestamp(60)),
        ..crate::FeedCursor::default()
    };
    store
        .write(|w| {
            w.put_feed("notifications", "github", &[entry(item(1, 100), Reason::Mention)], true)?;
            w.put_feed("board", "github", &[entry(item(2, 200), Reason::Assigned)], true)?;
            w.put_feed_cursor("notifications", "github", &cursor)
        })
        .unwrap();
    assert_eq!(store.read(|r| r.feed_cursor("notifications")).unwrap(), Some(cursor));
    let feeds: Vec<_> = store
        .read(|r| r.entries())
        .unwrap()
        .into_iter()
        .map(|entry| entry.feed)
        .collect();
    assert_eq!(feeds, ["board", "notifications"], "newest item first");
}

#[test]
fn a_board_entry_keeps_its_column_and_position() {
    let dir = TempDir::new();
    let store = open(&dir.db());
    let card = FeedEntry {
        position: Some(3),
        board_status: Some("In progress".into()),
        board_color: Some("yellow".into()),
        ..entry(item(1, 100), Reason::Watching)
    };
    store.write(|w| w.put_feed("board", "github", &[card], true)).unwrap();
    let read = |rows: Vec<crate::FeedRow>| {
        rows.into_iter()
            .map(|row| (row.position, row.board_status, row.board_color))
            .collect::<Vec<_>>()
    };
    let expected = [(Some(3), Some("In progress".to_owned()), Some("yellow".to_owned()))];
    assert_eq!(read(store.read(|r| r.feed("board")).unwrap()), expected);
    let entries = store.read(|r| r.entries()).unwrap();
    assert_eq!(read(entries.into_iter().map(|entry| entry.row).collect()), expected);
}

#[test]
fn an_entry_that_keeps_the_stored_item_does_not_replace_it() {
    let dir = TempDir::new();
    let store = open(&dir.db());
    store
        .write(|w| w.put_feed("notifications", "github", &[entry(item(1, 100), Reason::Mention)], true))
        .unwrap();
    let mut stand_in = entry(item(1, 50), Reason::Mention);
    stand_in.item.title = "stand-in".into();
    stand_in.keep_stored_item = true;
    store
        .write(|w| w.put_feed("notifications", "github", &[stand_in], true))
        .unwrap();
    let stored = store.read(|r| r.item(&key(1))).unwrap().unwrap();
    assert_eq!((stored.title.as_str(), stored.updated_at), ("Change 1", Timestamp(100)));
    assert_eq!(
        store.read(|r| r.feed_versions("notifications")).unwrap()[&key(1)],
        Timestamp(100)
    );
}

/// A feed stores its listing before reading the items (#260): an item stored from the listing
/// alone is not known yet, so the next poll reads it.
#[test]
fn an_item_stored_from_its_listing_alone_is_not_known() {
    let dir = TempDir::new();
    let store = open(&dir.db());
    let mut listed = entry(item(1, 100), Reason::Mention);
    listed.item.state = ItemState::Unknown;
    listed.keep_stored_item = true;
    store
        .write(|w| {
            w.put_feed(
                "notifications",
                "github",
                &[listed, entry(item(2, 100), Reason::Mention)],
                true,
            )
        })
        .unwrap();
    let known = store.read(|r| r.feed_versions("notifications")).unwrap();
    assert!(known.contains_key(&key(2)), "read in full");
    assert!(!known.contains_key(&key(1)), "listed only");
}

#[test]
fn details_are_stored_and_touch_only_when_they_change() {
    let dir = TempDir::new();
    let store = open(&dir.db());
    store
        .write(|w| w.put_feed("notifications", "github", &[entry(item(1, 100), Reason::Mention)], true))
        .unwrap();
    let sections = vec![gargouille_model::Section::Facts(vec![gargouille_model::Fact {
        label: "base".into(),
        value: "main".into(),
        branch: Some(gargouille_model::Branch::Base),
    }])];
    let ((), first) = store
        .write(|w| w.put_details(&key(1), &sections, Some("e1"), Timestamp(100), Timestamp(5)))
        .unwrap();
    assert!(first.changes.contains(&Change {
        entity: Entity::Details,
        key: key(1).to_string(),
        from_seq: None,
    }));
    let ((), again) = store
        .write(|w| w.put_details(&key(1), &sections, Some("e2"), Timestamp(100), Timestamp(6)))
        .unwrap();
    assert!(again.changes.is_empty(), "the same sections change nothing visible");
    let details = store.read(|r| r.details(&key(1))).unwrap().unwrap();
    assert_eq!(
        (details.sections, details.validator.as_deref(), details.fetched_at),
        (sections, Some("e2"), Timestamp(6))
    );
}

#[test]
fn details_freshness_says_their_version_and_read_time_alone() {
    let dir = TempDir::new();
    let store = open(&dir.db());
    store
        .write(|w| w.put_feed("notifications", "github", &[entry(item(1, 100), Reason::Mention)], true))
        .unwrap();
    assert_eq!(
        store.read(|r| r.details_freshness(&key(1))).unwrap(),
        None,
        "never read"
    );
    store
        .write(|w| w.put_details(&key(1), &[], Some("e1"), Timestamp(100), Timestamp(5)))
        .unwrap();
    assert_eq!(
        store.read(|r| r.details_freshness(&key(1))).unwrap(),
        Some((Timestamp(100), Timestamp(5)))
    );
    store
        .write(|w| w.details_confirmed(&key(1), Timestamp(150), Timestamp(9)))
        .unwrap();
    assert_eq!(
        store.read(|r| r.details_freshness(&key(1))).unwrap(),
        Some((Timestamp(150), Timestamp(9))),
        "confirmed at the item's new version"
    );
    assert_eq!(
        store.read(|r| r.details_freshness(&key(2))).unwrap(),
        None,
        "not stored"
    );
}

#[test]
fn sections_read_again_alone_keep_the_version_and_read_time_of_the_whole_read() {
    let dir = TempDir::new();
    let store = open(&dir.db());
    store
        .write(|w| w.put_feed("notifications", "github", &[entry(item(1, 100), Reason::Mention)], true))
        .unwrap();
    store
        .write(|w| w.put_details(&key(1), &[], Some("e1"), Timestamp(100), Timestamp(5)))
        .unwrap();
    let sections = vec![gargouille_model::Section::Checks(Vec::new())];
    let ((), changed) = store.write(|w| w.put_details_sections(&key(1), &sections)).unwrap();
    assert!(changed.changes.iter().any(|change| change.entity == Entity::Details));
    let ((), again) = store.write(|w| w.put_details_sections(&key(1), &sections)).unwrap();
    assert!(again.changes.is_empty(), "the same sections change nothing");
    let details = store.read(|r| r.details(&key(1))).unwrap().unwrap();
    assert_eq!(
        (details.sections, details.validator.as_deref(), details.fetched_at),
        (sections, Some("e1"), Timestamp(5))
    );
    assert_eq!(
        store.read(|r| r.details_freshness(&key(1))).unwrap(),
        Some((Timestamp(100), Timestamp(5))),
        "still the whole read's"
    );
}

fn read_at(store: &Store, number: u64) -> Option<i64> {
    store
        .read(|r| {
            Ok(r.connection.query_row(
                "SELECT read_at FROM items WHERE key = ?1",
                [key(number).to_string()],
                |row| row.get(0),
            )?)
        })
        .unwrap()
}

#[test]
fn an_item_read_again_keeps_its_validator_and_touches_only_when_it_changed() {
    let dir = TempDir::new();
    let store = open(&dir.db());
    let ((), first) = store
        .write(|w| w.put_item_read(&item(1, 100), Some("W/\"e1\""), Timestamp(5)))
        .unwrap();
    assert!(first.changes.iter().any(|change| change.entity == Entity::Item));
    assert_eq!(
        store.read(|r| r.item_validator(&key(1))).unwrap().as_deref(),
        Some("W/\"e1\"")
    );

    let ((), same) = store
        .write(|w| w.put_item_read(&item(1, 100), Some("W/\"e2\""), Timestamp(6)))
        .unwrap();
    assert!(same.changes.is_empty(), "the same fields change nothing visible");
    assert_eq!(
        store.read(|r| r.item_validator(&key(1))).unwrap().as_deref(),
        Some("W/\"e2\""),
        "the validator still moves"
    );
    assert_eq!(read_at(&store, 1), Some(6));

    let ((), moved) = store
        .write(|w| w.put_item_read(&item(1, 200), None, Timestamp(7)))
        .unwrap();
    assert!(moved.changes.iter().any(|change| change.entity == Entity::Item));
    assert_eq!(store.read(|r| r.item_validator(&key(1))).unwrap(), None);
}

#[test]
fn a_feed_leaves_an_items_validator_and_a_confirmation_moves_only_its_read_time() {
    let dir = TempDir::new();
    let store = open(&dir.db());
    store
        .write(|w| w.put_item_read(&item(1, 100), Some("\"e1\""), Timestamp(5)))
        .unwrap();
    store
        .write(|w| w.put_feed("notifications", "github", &[entry(item(1, 150), Reason::Mention)], true))
        .unwrap();
    assert_eq!(
        store.read(|r| r.item_validator(&key(1))).unwrap().as_deref(),
        Some("\"e1\""),
        "an outdated ETag only costs a 200"
    );

    let ((), confirmed) = store.write(|w| w.item_confirmed(&key(1), Timestamp(9))).unwrap();
    assert!(confirmed.changes.is_empty(), "nothing to publish");
    assert_eq!(read_at(&store, 1), Some(9));
    assert_eq!(
        store.read(|r| r.item(&key(1))).unwrap().map(|item| item.updated_at),
        Some(Timestamp(150))
    );
    assert_eq!(store.read(|r| r.item_validator(&key(2))).unwrap(), None, "not stored");
}

#[test]
fn an_items_events_are_read_back_as_its_source_told_them() {
    use gargouille_model::{Happened, ReviewState, Section, SourceEvent};

    let dir = TempDir::new();
    let store = open(&dir.db());
    store
        .write(|w| w.put_feed("notifications", "github", &[entry(item(1, 100), Reason::Mention)], true))
        .unwrap();
    let event = |at: i64, what: Happened| SourceEvent {
        actor: "ada".into(),
        by_me: at == 2,
        at: Timestamp(at),
        what,
    };
    let sections = vec![Section::Events(vec![
        event(
            1,
            Happened::ReviewRequested {
                reviewer: "me".into(),
                of_me: true,
            },
        ),
        event(
            2,
            Happened::Reviewed {
                verdict: ReviewState::Approved,
            },
        ),
        event(3, Happened::Pushed { commits: 2 }),
    ])];
    store
        .write(|w| w.put_details(&key(1), &sections, None, Timestamp(100), Timestamp(5)))
        .unwrap();

    let details = store.read(|r| r.details(&key(1))).unwrap().unwrap();
    assert_eq!(details.sections, sections, "in their order, each as it was");
}

#[test]
fn reviews_are_read_with_the_version_they_were_read_at() {
    use gargouille_model::{Review, ReviewState, Section};

    let dir = TempDir::new();
    let store = open(&dir.db());
    store
        .write(|w| {
            w.put_feed(
                "notifications",
                "github",
                &[
                    entry(item(1, 100), Reason::ReviewRequested),
                    entry(item(2, 100), Reason::Mention),
                ],
                true,
            )
        })
        .unwrap();
    let review = Review {
        reviewer: "@core".into(),
        state: ReviewState::Requested,
        body: None,
        at: None,
        mine: true,
        outdated: false,
        avatar: None,
    };
    let sections = vec![
        Section::Description("Why".into()),
        Section::Reviews(vec![review.clone()].into()),
    ];
    store
        .write(|w| w.put_details(&key(1), &sections, None, Timestamp(100), Timestamp(5)))
        .unwrap();
    store
        .write(|w| {
            w.put_details(
                &key(2),
                &[Section::Description("No reviews".into())],
                None,
                Timestamp(100),
                Timestamp(5),
            )
        })
        .unwrap();

    let reviews = store.read(|r| r.reviews()).unwrap();
    assert_eq!(reviews.len(), 1, "only what has reviews");
    assert_eq!(reviews[&key(1)], (Timestamp(100), vec![review.clone()].into()));

    // The item changed; its details, read again, did not: they are current still.
    let ((), confirmed) = store
        .write(|w| w.details_confirmed(&key(1), Timestamp(200), Timestamp(6)))
        .unwrap();
    assert!(!confirmed.changes.is_empty(), "the rules may decide otherwise now");
    assert_eq!(store.read(|r| r.reviews()).unwrap()[&key(1)].0, Timestamp(200));
    let ((), again) = store
        .write(|w| w.details_confirmed(&key(1), Timestamp(200), Timestamp(7)))
        .unwrap();
    assert_eq!(again.changes, []);
}

#[test]
fn an_agents_choices_are_remembered_replaced_and_kept_per_agent() {
    use gargouille_model::agent::ConfigValue;

    let dir = TempDir::new();
    let store = open(&dir.db());
    let choose = |agent: &str, id: &str, value: ConfigValue| {
        store
            .write(|w| w.set_agent_choice(agent, id, &value, Timestamp(1)))
            .unwrap()
    };
    choose("claude", "model", ConfigValue::Id("opus".into()));
    choose("claude", "fast", ConfigValue::Boolean(true));
    choose("codex", "model", ConfigValue::Id("gpt".into()));
    let ((), commit) = choose("claude", "model", ConfigValue::Id("sonnet".into()));
    // Nothing lists them.
    assert_eq!(commit.changes, []);

    drop(store);
    let store = open(&dir.db());
    assert_eq!(
        store.read(|r| r.agent_choices("claude")).unwrap(),
        [
            ("fast".to_owned(), ConfigValue::Boolean(true)),
            ("model".to_owned(), ConfigValue::Id("sonnet".into())),
        ]
    );
    assert_eq!(
        store.read(|r| r.agent_choices("codex")).unwrap(),
        [("model".to_owned(), ConfigValue::Id("gpt".into()))]
    );
    assert_eq!(store.read(|r| r.agent_choices("opencode")).unwrap(), []);
}

#[test]
fn a_database_at_the_first_migration_gains_agent_choices_and_keeps_its_data() {
    use gargouille_model::agent::ConfigValue;

    let dir = TempDir::new();
    let mut connection = rusqlite::Connection::open(dir.db()).unwrap();
    let transaction = connection.transaction().unwrap();
    transaction.execute_batch(crate::MIGRATIONS[0]).unwrap();
    transaction.pragma_update(None, "user_version", 1).unwrap();
    transaction
        .execute(
            "INSERT INTO item_state (key, done_at, rev) VALUES (?1, 5, 1)",
            [key(1).to_string()],
        )
        .unwrap();
    transaction.commit().unwrap();
    drop(connection);

    let store = open(&dir.db());
    assert_eq!(
        store.read(|r| r.user_state(&key(1))).unwrap().done_at,
        Some(Timestamp(5))
    );
    store
        .write(|w| w.set_agent_choice("fake", "fast", &ConfigValue::Boolean(false), Timestamp(1)))
        .unwrap();
    assert_eq!(
        store.read(|r| r.agent_choices("fake")).unwrap(),
        [("fast".to_owned(), ConfigValue::Boolean(false))]
    );
}

// ----- agent sessions -----

mod sessions {
    use std::path::{Path, PathBuf};

    use gargouille_model::Timestamp;
    use gargouille_model::agent::{
        CloseReason, Command, CompactionStatus, ConfigCategory, ConfigKind, ConfigOption, Cost, Entry, MessageChunk,
        MessageRole, NoticeSeverity, Patch, PermissionAnswer, PermissionCommand, PermissionKind, PermissionOption,
        PermissionRequest, Plan, PlanEntry, PlanPriority, PlanStatus, RequestId, SessionAbout, SessionId, SessionKey,
        SessionState, SessionStatus, StopReason, SummaryContent, SystemPromptSent, ToolCall, ToolContent, ToolKind,
        ToolStatus, Update, Usage, Window,
    };
    use gargouille_model::agent::{PromptBlock, PromptContent, ResourceBody};

    use super::{TempDir, key, open};
    use crate::{Change, Entity, NewSession, Store};

    fn new_session(store: &Store, agent_session: &str) -> SessionKey {
        let id = SessionId(agent_session.into());
        let about = SessionAbout::Item(key(1));
        let directories = [PathBuf::from("/work/docs")];
        store
            .write(|w| {
                w.create_session(&NewSession {
                    agent: "fake",
                    agent_session: &id,
                    folder: Path::new("/work/widget"),
                    additional_directories: &directories,
                    about: Some(&about),
                    agent_title: None,
                    system_prompt: Some("Be brief."),
                    system_prompt_sent: None,
                    status: SessionStatus::Open,
                    created_at: Timestamp(1),
                    updated_at: Timestamp(1),
                    starting: false,
                })
            })
            .unwrap()
            .0
    }

    fn apply(store: &Store, session: SessionKey, updates: &[Update], at: i64) -> Vec<Change> {
        store
            .write(|w| {
                for update in updates {
                    w.apply_update(session, update, Timestamp(at))?;
                }
                Ok(())
            })
            .unwrap()
            .1
            .changes
    }

    fn chunk(role: MessageRole, id: Option<&str>, text: &str) -> Update {
        Update::Message(MessageChunk {
            role,
            id: id.map(str::to_owned),
            text: text.into(),
            replaces: false,
        })
    }

    /// A whole message (ACP v2 `agent_message`…): its text replaces the message's.
    fn whole(role: MessageRole, id: &str, text: &str) -> Update {
        Update::Message(MessageChunk {
            role,
            id: Some(id.into()),
            text: text.into(),
            replaces: true,
        })
    }

    fn entries(store: &Store, session: SessionKey) -> Vec<Entry> {
        store
            .read(|r| r.transcript(session))
            .unwrap()
            .unwrap()
            .entries
            .into_iter()
            .map(|entry| entry.entry)
            .collect()
    }

    fn message(role: MessageRole, id: Option<&str>, text: &str) -> Entry {
        Entry::Message {
            role,
            id: id.map(str::to_owned),
            text: text.into(),
            content: Vec::new(),
        }
    }

    fn changed(entities: &[Entity], session: SessionKey) -> Vec<Change> {
        entities
            .iter()
            .map(|entity| Change {
                entity: *entity,
                key: session.0.to_string(),
                from_seq: None,
            })
            .collect()
    }

    /// The session's and its transcript's changes, its entries from `from_seq` on.
    fn entries_changed(session: SessionKey, from_seq: i64) -> Vec<Change> {
        let mut changes = changed(&[Entity::Session, Entity::Transcript], session);
        changes[1].from_seq = Some(from_seq);
        changes
    }

    #[test]
    fn a_session_is_stored_with_what_lists_show() {
        let dir = TempDir::new();
        let store = open(&dir.db());
        let session = new_session(&store, "s-1");
        drop(store);
        let store = open(&dir.db());

        let sessions = store.read(|r| r.sessions()).unwrap();
        assert_eq!(sessions.len(), 1);
        let summary = &sessions[0];
        assert_eq!(summary.key, session);
        assert_eq!(
            (summary.agent.as_str(), summary.agent_session.0.as_str()),
            ("fake", "s-1")
        );
        assert_eq!(summary.folder, Path::new("/work/widget"));
        assert_eq!(summary.additional_directories, [PathBuf::from("/work/docs")]);
        assert_eq!(summary.about, Some(SessionAbout::Item(key(1))));
        assert_eq!(
            store.read(|r| r.system_prompt(session)).unwrap().as_deref(),
            Some("Be brief.")
        );
        assert_eq!(summary.system_prompt_sent, None);
        assert_eq!(summary.status, SessionStatus::Open);
        assert!(!summary.unread);
        assert_eq!(
            store
                .read(|r| r.session_by_agent("fake", &SessionId("s-1".into())))
                .unwrap(),
            Some(session)
        );
        assert_eq!(
            store
                .read(|r| r.session_by_agent("other", &SessionId("s-1".into())))
                .unwrap(),
            None
        );
    }

    #[test]
    fn chunks_grow_their_message_and_a_new_id_or_role_starts_another() {
        let dir = TempDir::new();
        let store = open(&dir.db());
        let session = new_session(&store, "s-1");
        store
            .write(|w| w.add_user_message(session, "hello", Timestamp(2)))
            .unwrap();
        apply(
            &store,
            session,
            &[
                chunk(MessageRole::Thought, Some("t-1"), "Let me "),
                chunk(MessageRole::Thought, Some("t-1"), "think"),
                chunk(MessageRole::Agent, Some("m-1"), "Hello, "),
                Update::ToolCall(ToolCall {
                    id: "call-1".into(),
                    title: Some("Read".into()),
                    ..ToolCall::default()
                }),
                // The same message, after a tool call: it grows.
                chunk(MessageRole::Agent, Some("m-1"), "world"),
                chunk(MessageRole::Agent, Some("m-2"), "Again"),
                // Without ids: the last entry only.
                chunk(MessageRole::Agent, None, "a"),
                chunk(MessageRole::Agent, None, "b"),
                Update::Notice {
                    severity: NoticeSeverity::Info,
                    title: "Note".into(),
                    description: None,
                },
                chunk(MessageRole::Agent, None, "c"),
            ],
            3,
        );

        assert_eq!(
            entries(&store, session),
            [
                message(MessageRole::User, None, "hello"),
                message(MessageRole::Thought, Some("t-1"), "Let me think"),
                message(MessageRole::Agent, Some("m-1"), "Hello, world"),
                Entry::ToolCall(ToolCall {
                    id: "call-1".into(),
                    title: Some("Read".into()),
                    ..ToolCall::default()
                }),
                message(MessageRole::Agent, Some("m-2"), "Again"),
                message(MessageRole::Agent, None, "ab"),
                Entry::Notice {
                    severity: NoticeSeverity::Info,
                    title: "Note".into(),
                    description: None,
                },
                message(MessageRole::Agent, None, "c"),
            ]
        );
        let summary = store.read(|r| r.session(session)).unwrap().unwrap();
        assert_eq!(summary.last_message_at, Some(Timestamp(3)));
        assert_eq!(summary.updated_at, Timestamp(3));
    }

    #[test]
    fn a_whole_message_replaces_its_text_where_it_is_and_chunks_append_to_it() {
        let dir = TempDir::new();
        let store = open(&dir.db());
        let session = new_session(&store, "s-1");
        apply(
            &store,
            session,
            &[
                chunk(MessageRole::Agent, Some("m-1"), "Hello, "),
                chunk(MessageRole::Agent, Some("m-1"), "wrld"),
                // Another kind of message with the same id: another message.
                whole(MessageRole::Thought, "m-1", "Hmm"),
                // Replaced where it is, the thought after it left alone.
                whole(MessageRole::Agent, "m-1", "Hello, "),
                chunk(MessageRole::Thought, Some("m-1"), "."),
                // A new id: created where first seen.
                whole(MessageRole::Agent, "m-2", "Bye"),
                // Cleared, then grown again by a chunk.
                whole(MessageRole::Agent, "m-2", ""),
                chunk(MessageRole::Agent, Some("m-2"), "See you"),
                // An empty text that does not replace: created, empty.
                chunk(MessageRole::User, Some("u-1"), ""),
            ],
            3,
        );
        assert_eq!(
            entries(&store, session),
            [
                message(MessageRole::Agent, Some("m-1"), "Hello, "),
                message(MessageRole::Thought, Some("m-1"), "Hmm."),
                message(MessageRole::Agent, Some("m-2"), "See you"),
                message(MessageRole::User, Some("u-1"), ""),
            ]
        );
    }

    #[test]
    fn content_appended_to_a_tool_call_follows_its_content_until_content_is_given_again() {
        let dir = TempDir::new();
        let store = open(&dir.db());
        let session = new_session(&store, "s-1");
        let text = |text: &str| ToolContent::Text(text.into());
        let appended = |texts: &[&str]| ToolCall {
            id: "call-1".into(),
            appended: texts.iter().map(|t| text(t)).collect(),
            ..ToolCall::default()
        };
        let given = ToolCall {
            id: "call-1".into(),
            title: Some("Build".into()),
            content: Some(vec![text("a")]),
            ..ToolCall::default()
        };
        // One by one, then folded into one write.
        apply(
            &store,
            session,
            &[Update::ToolCall(given.clone()), Update::ToolCall(appended(&["b"]))],
            2,
        );
        store
            .write(|w| w.patch_tool_call(session, &[&appended(&["c"]), &appended(&["d", "e"])], Timestamp(3)))
            .unwrap();
        let expected = |content: Vec<ToolContent>| {
            [Entry::ToolCall(ToolCall {
                id: "call-1".into(),
                title: Some("Build".into()),
                content: Some(content),
                ..ToolCall::default()
            })]
        };
        assert_eq!(
            entries(&store, session),
            expected(vec![text("a"), text("b"), text("c"), text("d"), text("e")])
        );
        // Content given replaces what was appended; what follows is appended to it.
        store
            .write(|w| w.patch_tool_call(session, &[&appended(&["f"]), &given, &appended(&["g"])], Timestamp(4)))
            .unwrap();
        assert_eq!(entries(&store, session), expected(vec![text("a"), text("g")]));
        // A tool call first seen through what is appended.
        apply(
            &store,
            session,
            &[Update::ToolCall(ToolCall {
                id: "call-2".into(),
                appended: vec![text("x")],
                ..ToolCall::default()
            })],
            5,
        );
        assert_eq!(
            entries(&store, session)[1],
            Entry::ToolCall(ToolCall {
                id: "call-2".into(),
                content: Some(vec![text("x")]),
                ..ToolCall::default()
            })
        );
    }

    #[test]
    fn a_permission_without_a_tool_call_keeps_its_words_and_its_command() {
        let dir = TempDir::new();
        let store = open(&dir.db());
        let session = new_session(&store, "s-1");
        let request = PermissionRequest {
            id: RequestId(1),
            session: SessionId("s-1".into()),
            tool_call: None,
            options: vec![PermissionOption {
                id: "allow".into(),
                name: "Allow".into(),
                kind: PermissionKind::AllowOnce,
            }],
            title: Some("Run the tests?".into()),
            description: Some("They take a minute.".into()),
            command: Some(Box::new(PermissionCommand {
                command: "cargo test".into(),
                cwd: "/work".into(),
                tool_call: Some("call-1".into()),
                terminal: None,
            })),
        };
        apply(&store, session, &[Update::PermissionRequested(request.clone())], 2);
        assert_eq!(
            entries(&store, session),
            [Entry::Permission {
                request,
                answer: None,
                closed: None,
            }]
        );
    }

    #[test]
    fn a_tool_call_is_one_entry_patched_and_a_plan_replaced_then_removed() {
        let dir = TempDir::new();
        let store = open(&dir.db());
        let session = new_session(&store, "s-1");
        let plan = |status| {
            Plan::Items(vec![PlanEntry {
                content: "Read".into(),
                priority: PlanPriority::High,
                status,
            }])
        };
        apply(
            &store,
            session,
            &[
                Update::ToolCall(ToolCall {
                    id: "call-1".into(),
                    title: Some("Run the tests".into()),
                    kind: Some(ToolKind::Execute),
                    status: Some(ToolStatus::InProgress),
                    raw_input: Some(r#"{"command":"cargo test"}"#.into()),
                    ..ToolCall::default()
                }),
                Update::Plan {
                    id: "plan-1".into(),
                    plan: plan(PlanStatus::InProgress),
                },
                Update::Plan {
                    id: "plan-2".into(),
                    plan: plan(PlanStatus::Pending),
                },
                Update::ToolCall(ToolCall {
                    id: "call-1".into(),
                    status: Some(ToolStatus::Completed),
                    ..ToolCall::default()
                }),
                Update::Plan {
                    id: "plan-1".into(),
                    plan: plan(PlanStatus::Completed),
                },
                Update::PlanRemoved { id: "plan-2".into() },
                Update::PlanRemoved { id: "never".into() },
            ],
            4,
        );

        assert_eq!(
            entries(&store, session),
            [
                Entry::ToolCall(ToolCall {
                    id: "call-1".into(),
                    title: Some("Run the tests".into()),
                    kind: Some(ToolKind::Execute),
                    status: Some(ToolStatus::Completed),
                    raw_input: Some(r#"{"command":"cargo test"}"#.into()),
                    ..ToolCall::default()
                }),
                Entry::Plan {
                    id: "plan-1".into(),
                    plan: plan(PlanStatus::Completed),
                },
            ]
        );
    }

    #[test]
    fn a_sessions_plan_is_its_checklist_changed_last_until_done_and_the_user_writes_again() {
        let dir = TempDir::new();
        let store = open(&dir.db());
        let session = new_session(&store, "s-1");
        let steps = |statuses: &[PlanStatus]| {
            statuses
                .iter()
                .map(|status| PlanEntry {
                    content: "Read".into(),
                    priority: PlanPriority::High,
                    status: *status,
                })
                .collect::<Vec<_>>()
        };
        let plan = |id: &str, statuses: &[PlanStatus]| Update::Plan {
            id: id.into(),
            plan: Plan::Items(steps(statuses)),
        };
        // As an open transcript reads it: its last entry only.
        let shown = || {
            store
                .read(|r| r.transcript_window(session, Window::Last(1)))
                .unwrap()
                .unwrap()
                .plan
        };
        let (done, doing) = (PlanStatus::Completed, PlanStatus::InProgress);
        assert_eq!(shown(), [], "none yet");

        apply(&store, session, &[plan("one", &[done, doing])], 10);
        apply(&store, session, &[plan("two", &[doing])], 11);
        let document = Update::Plan {
            id: "three".into(),
            plan: Plan::Markdown {
                content: "# Plan".into(),
                path: None,
            },
        };
        let said = chunk(MessageRole::Agent, Some("m"), "On it");
        apply(&store, session, &[document, said], 12);
        assert_eq!(shown(), steps(&[doing]), "the last begun, out of the window");
        apply(&store, session, &[plan("one", &[done, doing])], 13);
        assert_eq!(shown(), steps(&[done, doing]), "changed since");

        apply(&store, session, &[chunk(MessageRole::User, Some("u1"), "And?")], 14);
        assert_eq!(shown(), steps(&[done, doing]), "not done: it stays");
        apply(&store, session, &[plan("one", &[done, done])], 15);
        assert_eq!(shown(), steps(&[done, done]), "done: until the user writes");
        apply(&store, session, &[chunk(MessageRole::Agent, Some("m2"), "Done")], 16);
        assert_eq!(shown(), steps(&[done, done]));
        apply(&store, session, &[chunk(MessageRole::User, Some("u2"), "Thanks")], 17);
        assert_eq!(shown(), []);
        apply(&store, session, &[plan("one", &[doing])], 18);
        assert_eq!(shown(), steps(&[doing]), "taken up again");
        apply(&store, session, &[plan("one", &[])], 19);
        assert_eq!(shown(), [], "emptied");
    }

    #[test]
    fn a_request_keeps_its_answer_and_how_it_closed_and_the_session_turns_unread() {
        let dir = TempDir::new();
        let store = open(&dir.db());
        let session = new_session(&store, "s-1");
        let request = PermissionRequest {
            id: RequestId(7),
            session: SessionId("s-1".into()),
            tool_call: Some(ToolCall {
                id: "call-1".into(),
                ..ToolCall::default()
            }),
            options: vec![PermissionOption {
                id: "allow".into(),
                name: "Allow".into(),
                kind: PermissionKind::AllowOnce,
            }],
            title: None,
            description: None,
            command: None,
        };
        apply(&store, session, &[Update::PermissionRequested(request.clone())], 2);
        assert!(store.read(|r| r.session(session)).unwrap().unwrap().unread);
        store.write(|w| w.set_session_unread(session, false)).unwrap();
        apply(
            &store,
            session,
            &[Update::RequestClosed {
                id: RequestId(7),
                why: CloseReason::Answered,
            }],
            3,
        );
        store
            .write(|w| {
                w.record_permission_answer(
                    session,
                    RequestId(7),
                    &PermissionAnswer::Selected("allow".into()),
                    Timestamp(3),
                )
            })
            .unwrap();
        assert!(!store.read(|r| r.session(session)).unwrap().unwrap().unread);
        apply(
            &store,
            session,
            &[Update::State(SessionState::Idle {
                stop_reason: StopReason::EndTurn,
                error: None,
            })],
            4,
        );

        assert_eq!(
            entries(&store, session),
            [Entry::Permission {
                request,
                answer: Some(PermissionAnswer::Selected("allow".into())),
                closed: Some(CloseReason::Answered),
            }]
        );
        assert!(store.read(|r| r.session(session)).unwrap().unwrap().unread);
    }

    #[test]
    fn compactions_are_patched_and_the_latest_config_commands_usage_and_title_kept() {
        let dir = TempDir::new();
        let store = open(&dir.db());
        let session = new_session(&store, "s-1");
        let option = |current: bool| ConfigOption {
            id: "fast".into(),
            name: "Fast".into(),
            description: None,
            category: Some(ConfigCategory::Speed),
            kind: ConfigKind::Boolean { current },
        };
        let command = |name: &str| Command {
            name: name.into(),
            description: "Does it".into(),
            input_hint: None,
        };
        apply(
            &store,
            session,
            &[
                Update::Compaction {
                    id: "cmp-1".into(),
                    status: Some(CompactionStatus::InProgress),
                    summary: Patch::Unchanged,
                    error: Patch::Unchanged,
                },
                Update::CompactionSummary {
                    id: "cmp-1".into(),
                    content: SummaryContent::Text("One".into()),
                },
                Update::CompactionSummary {
                    id: "cmp-1".into(),
                    content: SummaryContent::Text("Two".into()),
                },
                Update::Compaction {
                    id: "cmp-1".into(),
                    status: Some(CompactionStatus::Completed),
                    summary: Patch::Unchanged,
                    error: Patch::Set("late".into()),
                },
                Update::CompactionSummary {
                    id: "cmp-2".into(),
                    content: SummaryContent::Text("Alone".into()),
                },
                Update::ConfigOptions(vec![option(false)]),
                Update::ConfigOptions(vec![option(true)]),
                Update::Commands(vec![command("echo"), command("review")]),
                Update::Commands(vec![command("echo")]),
                Update::Usage {
                    used: 10,
                    size: 100,
                    cost: Patch::Set(Cost {
                        amount: 0.5,
                        currency: "USD".into(),
                    }),
                },
                Update::Usage {
                    used: 20,
                    size: 100,
                    cost: Patch::Cleared,
                },
                Update::SessionInfo {
                    title: Patch::Set("Fix the bug".into()),
                    updated_at: Patch::Unchanged,
                },
            ],
            5,
        );

        let transcript = store.read(|r| r.transcript(session)).unwrap().unwrap();
        let entries: Vec<_> = transcript.entries.into_iter().map(|entry| entry.entry).collect();
        assert_eq!(
            entries,
            [
                Entry::Compaction {
                    id: "cmp-1".into(),
                    status: CompactionStatus::Completed,
                    summary: vec![SummaryContent::Text("One".into()), SummaryContent::Text("Two".into())],
                    error: Some("late".into()),
                },
                Entry::Compaction {
                    id: "cmp-2".into(),
                    status: CompactionStatus::InProgress,
                    summary: vec![SummaryContent::Text("Alone".into())],
                    error: None,
                },
            ]
        );
        assert_eq!(transcript.config_options, [option(true)]);
        assert_eq!(transcript.commands, [command("echo")]);
        assert_eq!(
            transcript.usage,
            Some(Usage {
                used: 20,
                size: 100,
                cost: None
            })
        );
        assert_eq!(transcript.summary.agent_title.as_deref(), Some("Fix the bug"));
        assert_eq!(transcript.summary.shown_title(), Some("Fix the bug"));
    }

    /// Patches: a field left out stays (a usage's cost, a compaction's status), `null` clears.
    #[test]
    fn patches_keep_what_they_leave_out_and_clear_what_they_null() {
        let dir = TempDir::new();
        let store = open(&dir.db());
        let session = new_session(&store, "s-1");
        let usage = |used, cost| Update::Usage { used, size: 100, cost };
        let compaction = |status, summary: &str| Update::Compaction {
            id: "cmp-1".into(),
            status,
            summary: Patch::Set(vec![SummaryContent::Text(summary.into())]),
            error: Patch::Unchanged,
        };
        let usd = Cost {
            amount: 0.5,
            currency: "USD".into(),
        };
        let read = || store.read(|r| r.transcript(session)).unwrap().unwrap();
        apply(
            &store,
            session,
            &[
                usage(10, Patch::Set(usd.clone())),
                usage(20, Patch::Unchanged),
                compaction(Some(CompactionStatus::Completed), "One"),
                compaction(None, "Two"),
            ],
            5,
        );
        let transcript = read();
        assert_eq!(transcript.usage.and_then(|usage| usage.cost), Some(usd));
        assert!(matches!(
            &transcript.entries[0].entry,
            Entry::Compaction { status: CompactionStatus::Completed, summary, .. }
                if summary == &[SummaryContent::Text("Two".into())]
        ));

        apply(&store, session, &[usage(30, Patch::Cleared)], 6);
        assert_eq!(
            read().usage,
            Some(Usage {
                used: 30,
                size: 100,
                cost: None,
            })
        );
    }

    #[test]
    fn the_users_title_is_shown_over_the_agents_until_cleared() {
        let dir = TempDir::new();
        let store = open(&dir.db());
        let session = new_session(&store, "s-1");
        store
            .write(|w| w.rename_session(session, Some("Mine"), Timestamp(6)))
            .unwrap();
        apply(
            &store,
            session,
            &[Update::SessionInfo {
                title: Patch::Set("The agent's".into()),
                updated_at: Patch::Unchanged,
            }],
            7,
        );
        let summary = store.read(|r| r.session(session)).unwrap().unwrap();
        assert_eq!(summary.shown_title(), Some("Mine"));
        store
            .write(|w| w.rename_session(session, Some("  "), Timestamp(8)))
            .unwrap();
        let summary = store.read(|r| r.session(session)).unwrap().unwrap();
        assert_eq!(summary.shown_title(), Some("The agent's"));
    }

    #[test]
    fn what_changed_is_told_per_session_and_its_transcript() {
        let dir = TempDir::new();
        let store = open(&dir.db());
        let ((), commit) = store.write(|_| Ok(())).unwrap();
        assert_eq!(commit.changes, []);
        let session = new_session(&store, "s-1");
        assert_eq!(
            store.read(|r| r.changes_since(gargouille_model::Revision(0))).unwrap(),
            [(
                gargouille_model::Revision(1),
                Change {
                    entity: Entity::Session,
                    key: session.0.to_string(),
                    from_seq: None,
                }
            )]
        );

        // An entry: the transcript from it on, and the session (its activity, which lists sort
        // by).
        assert_eq!(
            apply(&store, session, &[chunk(MessageRole::Agent, Some("m"), "Hi")], 2),
            entries_changed(session, 1)
        );
        // The first entry changed in the transaction.
        assert_eq!(
            apply(
                &store,
                session,
                &[
                    chunk(MessageRole::Agent, Some("m"), " there"),
                    chunk(MessageRole::Thought, Some("t"), "Hmm")
                ],
                2
            ),
            entries_changed(session, 1)
        );
        assert_eq!(
            store
                .read(|r| r.changes_since(gargouille_model::Revision(2)))
                .unwrap()
                .into_iter()
                .map(|(_, change)| change)
                .collect::<Vec<_>>(),
            entries_changed(session, 1)
        );
        // The latest config options: the transcript only.
        assert_eq!(
            apply(&store, session, &[Update::Commands(Vec::new())], 3),
            changed(&[Entity::Transcript], session)
        );
        assert_eq!(apply(&store, session, &[Update::Commands(Vec::new())], 3), []);
        assert_eq!(apply(&store, session, &[Update::State(SessionState::Running)], 4), []);
        // The session's row: the session only.
        let ((), commit) = store
            .write(|w| w.set_session_done(session, true, Timestamp(5)).map(drop))
            .unwrap();
        assert_eq!(commit.changes, changed(&[Entity::Session], session));
        let ((), commit) = store
            .write(|w| w.set_session_done(session, true, Timestamp(6)).map(drop))
            .unwrap();
        assert_eq!(commit.changes, [], "already done");
        assert_eq!(
            store.read(|r| r.session(session)).unwrap().unwrap().done_at,
            Some(Timestamp(5))
        );
        // A session no longer stored: nothing.
        let gone = SessionKey(session.0 + 1);
        assert_eq!(apply(&store, gone, &[chunk(MessageRole::Agent, None, "Hi")], 7), []);
        assert!(
            !store
                .write(|w| w.rename_session(gone, Some("x"), Timestamp(7)))
                .unwrap()
                .0
        );
    }

    #[test]
    fn deleting_a_session_deletes_its_transcript_and_its_key_is_never_reused() {
        let dir = TempDir::new();
        let store = open(&dir.db());
        let first = new_session(&store, "s-1");
        apply(&store, first, &[chunk(MessageRole::Agent, None, "Hi")], 2);
        let second = new_session(&store, "s-2");

        let (deleted, commit) = store.write(|w| w.delete_session(second)).unwrap();
        assert!(deleted);
        assert_eq!(commit.changes, changed(&[Entity::Session, Entity::Transcript], second));
        assert!(!store.write(|w| w.delete_session(second)).unwrap().0);
        assert!(store.read(|r| r.transcript(second)).unwrap().is_none());
        let third = new_session(&store, "s-3");
        assert!(third.0 > second.0, "{third} reuses {second}");
        assert_eq!(entries(&store, first).len(), 1);
        store.write(|w| w.delete_session(first)).unwrap();
        let left: i64 = rusqlite::Connection::open(dir.db())
            .unwrap()
            .query_row("SELECT COUNT(*) FROM session_entries", [], |row| row.get(0))
            .unwrap();
        assert_eq!(left, 0);
    }

    #[test]
    fn open_sessions_become_detached_and_what_waited_is_closed() {
        use gargouille_model::agent::{Question, QuestionAnswer};

        let dir = TempDir::new();
        let store = open(&dir.db());
        let open_one = new_session(&store, "s-1");
        let closed_one = new_session(&store, "s-2");
        store
            .write(|w| w.set_session_status(closed_one, SessionStatus::Closed, Timestamp(2)))
            .unwrap();
        let question = |id| Question {
            id: RequestId(id),
            session: Some(SessionId("s-1".into())),
            tool_call: None,
            message: "Why?".into(),
            fields: Vec::new(),
        };
        apply(
            &store,
            open_one,
            &[
                Update::QuestionAsked(question(1)),
                Update::QuestionAsked(question(2)),
                Update::RequestClosed {
                    id: RequestId(2),
                    why: CloseReason::Answered,
                },
            ],
            3,
        );
        store
            .write(|w| w.record_question_answer(open_one, RequestId(2), &QuestionAnswer::Decline, Timestamp(3)))
            .unwrap();

        let (detached, _) = store.write(|w| w.detach_open_sessions(Timestamp(4))).unwrap();

        assert_eq!(detached, [open_one]);
        let status = |key| store.read(|r| r.session(key)).unwrap().unwrap().status;
        assert_eq!(status(open_one), SessionStatus::Detached);
        assert_eq!(status(closed_one), SessionStatus::Closed);
        assert_eq!(
            entries(&store, open_one),
            [
                Entry::Question {
                    question: question(1),
                    answer: None,
                    closed: Some(CloseReason::Stopped),
                },
                Entry::Question {
                    question: question(2),
                    answer: Some(QuestionAnswer::Decline),
                    closed: Some(CloseReason::Answered),
                },
            ]
        );
    }

    #[test]
    fn a_system_prompt_is_marked_sent_with_a_prompt_once() {
        let dir = TempDir::new();
        let store = open(&dir.db());
        let session = new_session(&store, "s-1");

        assert!(store.write(|w| w.mark_system_prompt_sent(session)).unwrap().0);
        assert!(!store.write(|w| w.mark_system_prompt_sent(session)).unwrap().0);
        assert_eq!(
            store.read(|r| r.session(session)).unwrap().unwrap().system_prompt_sent,
            Some(SystemPromptSent::Prompt)
        );

        // None to send, or sent with the session already.
        let id = SessionId("s-2".into());
        let sent = store
            .write(|w| {
                w.create_session(&NewSession {
                    agent: "fake",
                    agent_session: &id,
                    folder: Path::new("/work"),
                    additional_directories: &[],
                    about: None,
                    agent_title: None,
                    system_prompt: Some("Be brief."),
                    system_prompt_sent: Some(SystemPromptSent::Acp),
                    status: SessionStatus::Open,
                    created_at: Timestamp(1),
                    updated_at: Timestamp(1),
                    starting: false,
                })
            })
            .unwrap()
            .0;
        assert!(!store.write(|w| w.mark_system_prompt_sent(sent)).unwrap().0);
        let id = SessionId("s-3".into());
        let none = store
            .write(|w| {
                w.create_session(&NewSession {
                    agent: "fake",
                    agent_session: &id,
                    folder: Path::new("/work"),
                    additional_directories: &[],
                    about: None,
                    agent_title: Some("Elsewhere"),
                    system_prompt: Some("   "),
                    system_prompt_sent: Some(SystemPromptSent::Acp),
                    status: SessionStatus::Detached,
                    created_at: Timestamp(1),
                    updated_at: Timestamp(1),
                    starting: false,
                })
            })
            .unwrap()
            .0;
        assert!(!store.write(|w| w.mark_system_prompt_sent(none)).unwrap().0);
        let summary = store.read(|r| r.session(none)).unwrap().unwrap();
        assert_eq!(summary.system_prompt_sent, None);
        assert_eq!(store.read(|r| r.system_prompt(none)).unwrap(), None);
    }

    #[test]
    fn a_database_at_the_second_migration_gains_sessions_and_keeps_its_changes() {
        use gargouille_model::agent::ConfigValue;

        let dir = TempDir::new();
        let mut connection = rusqlite::Connection::open(dir.db()).unwrap();
        let transaction = connection.transaction().unwrap();
        transaction.execute_batch(crate::MIGRATIONS[0]).unwrap();
        transaction.execute_batch(crate::MIGRATIONS[1]).unwrap();
        transaction.pragma_update(None, "user_version", 2).unwrap();
        transaction
            .execute_batch(
                "INSERT INTO meta (name, value) VALUES ('revision', '3');
                 INSERT INTO changes (rev, entity, key) VALUES (2, 'item_state', 'k'), (3, 'feed', 'f');
                 INSERT INTO agent_choices (agent, config_id, type, value, at) VALUES ('fake', 'fast', 'boolean', 'true', 1);",
            )
            .unwrap();
        transaction.commit().unwrap();
        drop(connection);

        let store = open(&dir.db());
        assert_eq!(
            store.read(|r| r.agent_choices("fake")).unwrap(),
            [("fast".to_owned(), ConfigValue::Boolean(true))]
        );
        let session = new_session(&store, "s-1");
        apply(&store, session, &[chunk(MessageRole::Agent, None, "Hi")], 2);
        let changes = store.read(|r| r.changes_since(gargouille_model::Revision(0))).unwrap();
        let changes: Vec<_> = changes
            .into_iter()
            .map(|(rev, change)| (rev.0, change.entity))
            .collect();
        assert_eq!(
            changes,
            [
                (2, Entity::ItemState),
                (3, Entity::Feed),
                (4, Entity::Session),
                (5, Entity::Session),
                (5, Entity::Transcript),
            ]
        );
    }

    // ----- performance: plans and rows written -----

    /// `EXPLAIN QUERY PLAN` of `sql` on the database at `path` (its parameters left NULL): one
    /// line per step.
    pub(super) fn plan(path: &Path, sql: &str) -> Vec<String> {
        let connection = rusqlite::Connection::open(path).unwrap();
        let mut statement = connection.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
        let count = statement.parameter_count();
        statement
            .query_map(
                rusqlite::params_from_iter(std::iter::repeat_n(rusqlite::types::Null, count)),
                |row| row.get::<_, String>(3),
            )
            .unwrap()
            .map(Result::unwrap)
            .collect()
    }

    /// `sql` reads through `index` (only a partial index may be scanned whole), scans no table
    /// and sorts nothing.
    pub(super) fn assert_uses(path: &Path, sql: &str, index: &str) {
        let steps = plan(path, sql);
        assert!(
            steps.iter().any(|step| step.contains(&format!(" USING {index} "))
                || step.contains(&format!(" INDEX {index} "))
                || step.ends_with(&format!(" INDEX {index}"))),
            "{index} not used by {sql}: {steps:?}"
        );
        assert!(
            !steps.iter().any(|step| step.contains("TEMP B-TREE")),
            "{sql} sorts: {steps:?}"
        );
        // No table is read whole; of the entries, only the partial index of the requests still
        // waiting may be (it holds those only). The list of sessions walks its index: all of it.
        let scans = |step: &String| {
            step.starts_with("SCAN ")
                && (!step.contains(" USING ")
                    || (step.starts_with("SCAN session_") && !step.contains(" USING INDEX session_entries_waiting")))
        };
        assert!(!steps.iter().any(scans), "{sql} scans: {steps:?}");
    }

    #[test]
    fn transcript_queries_search_their_indexes_and_sort_nothing() {
        let dir = TempDir::new();
        drop(open(&dir.db()));
        let db = dir.db();
        assert_uses(&db, crate::sessions::sql::LATEST, "session_entries_ref");
        assert_uses(&db, crate::sessions::sql::ENTRY_BY_REF, "session_entries_ref");
        assert_uses(&db, crate::sessions::sql::LAST_MESSAGE, "session_entries_kind");
        assert_uses(&db, crate::sessions::sql::PLANS, "session_entries_kind");
        assert_uses(&db, crate::sessions::sql::LAST_PROMPT, "session_entries_kind");
        assert_uses(&db, crate::sessions::sql::MESSAGE, "session_entries_ref");
        assert_uses(
            &db,
            crate::sessions::sql::LAST_ENTRY,
            "sqlite_autoindex_session_entries_1",
        );
        assert_uses(&db, crate::sessions::sql::WAITING, "session_entries_waiting");
        assert_uses(&db, crate::sessions::sql::SESSIONS, "sessions_updated");
        assert_uses(&db, crate::sessions::sql::SESSION, "INTEGER PRIMARY KEY");
        assert_uses(&db, crate::sessions::sql::TRANSCRIPT_SESSION, "INTEGER PRIMARY KEY");
        assert_uses(
            &db,
            crate::sessions::sql::TOOL_BODY,
            "sqlite_autoindex_session_tool_bodies_1",
        );
        for window in [
            crate::sessions::sql::ENTRIES,
            crate::sessions::sql::ENTRIES_LAST,
            crate::sessions::sql::ENTRIES_BEFORE,
            crate::sessions::sql::ENTRIES_FROM,
        ] {
            assert_uses(&db, window, "sqlite_autoindex_session_entries_1");
            assert_uses(&db, window, "sqlite_autoindex_session_tool_bodies_1");
        }
    }

    #[test]
    fn a_batch_writes_each_entry_and_the_sessions_row_once() {
        let dir = TempDir::new();
        let store = open(&dir.db());
        let session = new_session(&store, "s-1");
        let rows = || crate::lock(&store.writer).total_changes();

        let before = rows();
        let chunks: Vec<Update> = (0..10)
            .map(|number| chunk(MessageRole::Agent, Some("m"), &number.to_string()))
            .collect();
        apply(&store, session, &chunks, 2);
        // The entry: 1 insert and 9 appends; the session's row once; the revision; 2 changes.
        assert_eq!(rows() - before, 10 + 1 + 1 + 2);
    }

    /// A tool call with a large body: a diff of `size` bytes.
    fn large_call(id: &str, size: usize) -> ToolCall {
        ToolCall {
            id: id.into(),
            title: Some("Edit".into()),
            kind: Some(ToolKind::Edit),
            status: Some(ToolStatus::Pending),
            content: Some(vec![gargouille_model::agent::ToolContent::Diff {
                path: PathBuf::from("/work/widget/src/lib.rs"),
                old_text: None,
                new_text: "x".repeat(size),
            }]),
            locations: None,
            raw_input: Some(r#"{"path":"src/lib.rs"}"#.into()),
            capabilities: None,
            appended: Vec::new(),
        }
    }

    /// Rows the store's writer changed since it opened.
    fn rows(store: &Store) -> u64 {
        crate::lock(&store.writer).total_changes()
    }

    #[test]
    fn a_tool_call_patched_many_times_at_once_is_written_once_and_its_body_only_when_it_changes() {
        let dir = TempDir::new();
        let store = open(&dir.db());
        let session = new_session(&store, "s-1");
        let call = large_call("call-1", 100_000);
        let status = |status| ToolCall {
            id: "call-1".into(),
            status: Some(status),
            ..ToolCall::default()
        };
        let (in_progress, completed) = (status(ToolStatus::InProgress), status(ToolStatus::Completed));

        let before = rows(&store);
        store
            .write(|w| w.patch_tool_call(session, &[&call, &in_progress, &completed], Timestamp(2)))
            .unwrap();
        // The entry and its body once; the session's row; the revision; 2 changes.
        assert_eq!(rows(&store) - before, 1 + 1 + 1 + 1 + 2);

        // A patch of its status only: the entry, not its body.
        let before = rows(&store);
        let failed = status(ToolStatus::Failed);
        store
            .write(|w| w.patch_tool_call(session, &[&failed], Timestamp(3)))
            .unwrap();
        assert_eq!(rows(&store) - before, 1 + 1 + 1 + 2);

        let mut expected = call.clone();
        expected.status = Some(ToolStatus::Failed);
        assert_eq!(entries(&store, session), [Entry::ToolCall(expected)]);
    }

    #[test]
    fn a_window_reads_some_entries_and_tool_calls_without_their_body() {
        let dir = TempDir::new();
        let store = open(&dir.db());
        let session = new_session(&store, "s-1");
        let call = large_call("call-1", 10_000);
        apply(
            &store,
            session,
            &[
                chunk(MessageRole::User, None, "Edit it"),
                Update::ToolCall(call.clone()),
                chunk(MessageRole::Agent, Some("m-1"), "Done"),
                Update::Plan {
                    id: "plan-1".into(),
                    plan: Plan::Items(Vec::new()),
                },
                chunk(MessageRole::Agent, Some("m-2"), "Bye"),
            ],
            2,
        );
        apply(&store, session, &[Update::PlanRemoved { id: "plan-1".into() }], 3);
        let window = |window| {
            store
                .read(|r| r.transcript_window(session, window))
                .unwrap()
                .unwrap()
                .entries
        };
        let seqs = |entries: &[gargouille_model::agent::TranscriptEntry]| {
            entries.iter().map(|entry| entry.seq).collect::<Vec<_>>()
        };

        let last = window(Window::Last(2));
        assert_eq!(seqs(&last), [3, 5], "the removed plan leaves a gap");
        assert_eq!(seqs(&window(Window::Before { seq: 3, count: 10 })), [1, 2]);
        assert_eq!(seqs(&window(Window::Before { seq: 3, count: 1 })), [2]);
        assert_eq!(seqs(&window(Window::From(2))), [2, 3, 5]);
        assert_eq!(seqs(&window(Window::From(6))), Vec::<i64>::new());

        let light = &window(Window::From(2))[0];
        let mut without_body = call.clone();
        without_body.content = None;
        without_body.raw_input = None;
        assert_eq!(light.entry, Entry::ToolCall(without_body));
        let body = store.read(|r| r.tool_call_content(session, 2)).unwrap().unwrap();
        let size = serde_json::to_string(&body.content).unwrap().len() + body.raw_input.as_ref().unwrap().len();
        assert_eq!(light.body_bytes, Some(u64::try_from(size).unwrap()));
        assert_eq!(
            (body.content, body.raw_input),
            (call.content.clone(), call.raw_input.clone())
        );
        assert_eq!(store.read(|r| r.tool_call_content(session, 1)).unwrap(), None);

        // Whole: the body in, nothing deferred.
        let whole = store.read(|r| r.transcript(session)).unwrap().unwrap();
        assert_eq!(seqs(&whole.entries), [1, 2, 3, 5]);
        assert_eq!(whole.entries[1].entry, Entry::ToolCall(call));
        assert_eq!(whole.entries[1].body_bytes, None);
        assert_eq!(whole.system_prompt.as_deref(), Some("Be brief."));
    }

    #[test]
    fn a_permission_keeps_its_tool_calls_id_not_a_copy_and_reads_join_it_back() {
        let dir = TempDir::new();
        let store = open(&dir.db());
        let session = new_session(&store, "s-1");
        let call = large_call("call-1", 50_000);
        let request = |id, tool_call| PermissionRequest {
            id: RequestId(id),
            session: SessionId("s-1".into()),
            tool_call,
            options: vec![PermissionOption {
                id: "allow".into(),
                name: "Allow".into(),
                kind: PermissionKind::AllowOnce,
            }],
            title: None,
            description: None,
            command: None,
        };
        // The same tool call; then one with its own title.
        let same = request(1, Some(call.clone()));
        let mut titled = call.clone();
        titled.title = Some("Edit src/lib.rs".into());
        let other = request(2, Some(titled.clone()));
        apply(
            &store,
            session,
            &[
                Update::ToolCall(call.clone()),
                Update::PermissionRequested(same.clone()),
                Update::PermissionRequested(other.clone()),
            ],
            2,
        );

        let stored: Vec<i64> = rusqlite::Connection::open(dir.db())
            .unwrap()
            .prepare("SELECT length(content) FROM session_entries WHERE kind = 'permission' ORDER BY seq")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert!(stored.iter().all(|&bytes| bytes < 1_000), "{stored:?}");

        let read = entries(&store, session);
        assert_eq!(
            read[1..],
            [
                Entry::Permission {
                    request: same,
                    answer: None,
                    closed: None,
                },
                Entry::Permission {
                    request: other,
                    answer: None,
                    closed: None,
                },
            ]
        );
        // The tool call goes on: its permission follows it, what it asked beyond it kept.
        apply(
            &store,
            session,
            &[Update::ToolCall(ToolCall {
                id: "call-1".into(),
                status: Some(ToolStatus::Completed),
                ..ToolCall::default()
            })],
            3,
        );
        let read = entries(&store, session);
        let Entry::Permission { request, .. } = &read[2] else {
            panic!("{read:?}");
        };
        assert_eq!(request.tool_call.as_ref().unwrap().status, Some(ToolStatus::Completed));
        assert_eq!(request.tool_call.as_ref().unwrap().title, titled.title);
        assert_eq!(request.tool_call.as_ref().unwrap().content, call.content);
    }

    // ----- prompts: blocks, payloads apart -----

    fn picture(len: usize, seed: u8) -> Vec<u8> {
        (0..=u8::MAX)
            .cycle()
            .take(len)
            .map(|byte| byte.wrapping_mul(31).wrapping_add(seed))
            .collect()
    }

    fn image(data: &[u8]) -> PromptContent {
        PromptContent::Image {
            data: data.into(),
            mime_type: "image/png".into(),
            uri: Some("file:///work/widget/shot.png".into()),
        }
    }

    fn prompt_of_every_kind(picture: &[u8]) -> Vec<PromptContent> {
        vec![
            PromptContent::Text("Look at this".into()),
            image(picture),
            PromptContent::ResourceLink {
                uri: "file:///work/widget/README.md".into(),
                name: "README.md".into(),
                mime_type: Some("text/markdown".into()),
                title: Some("Read me".into()),
                description: Some("The widget".into()),
                size: Some(12),
            },
            PromptContent::Audio {
                data: b"RIFF....WAVE".as_slice().into(),
                mime_type: "audio/wav".into(),
            },
            PromptContent::Resource {
                uri: "https://github.com/acme/widget/issues/12".into(),
                mime_type: Some("text/markdown".into()),
                body: ResourceBody::Text("# It breaks".into()),
            },
            PromptContent::Resource {
                uri: "file:///work/widget/logo.bin".into(),
                mime_type: None,
                body: ResourceBody::Blob(vec![0, 1, 2, 255].into()),
            },
            PromptContent::Text("and this".into()),
        ]
    }

    fn prompt(store: &Store, session: SessionKey, prompt: &[PromptContent], at: i64) -> Vec<Change> {
        store
            .write(|w| w.add_user_prompt(session, prompt, Timestamp(at)))
            .unwrap()
            .1
            .changes
    }

    fn payloads(path: &Path) -> i64 {
        rusqlite::Connection::open(path)
            .unwrap()
            .query_row("SELECT count(*) FROM prompt_payloads", [], |row| row.get(0))
            .unwrap()
    }

    #[test]
    fn a_prompts_blocks_are_kept_described_and_each_payload_read_on_demand() {
        let dir = TempDir::new();
        let store = open(&dir.db());
        let session = new_session(&store, "s-1");
        let bytes = picture(100_000, 5);
        let blocks = prompt_of_every_kind(&bytes);

        let changes = prompt(&store, session, &blocks, 2);

        assert_eq!(changes, entries_changed(session, 1));
        let entry = store
            .read(|r| r.transcript_window(session, Window::Last(10)))
            .unwrap()
            .unwrap()
            .entries
            .remove(0);
        assert_eq!(
            entry.entry,
            Entry::Message {
                role: MessageRole::User,
                id: None,
                text: "Look at this\n\nand this".into(),
                content: blocks.iter().map(PromptContent::block).collect(),
            }
        );
        assert!(matches!(
            &entry.entry,
            Entry::Message { content, .. } if content[1] == PromptBlock::Image {
                mime_type: "image/png".into(),
                uri: Some("file:///work/widget/shot.png".into()),
                bytes: 100_000,
            }
        ));
        // The whole transcript describes them the same way.
        let whole = store.read(|r| r.transcript(session)).unwrap().unwrap();
        assert_eq!(whole.entries[0].entry, entry.entry);
        // Each block, whole, on demand: the payloads round-trip.
        for (index, block) in blocks.iter().enumerate() {
            assert_eq!(
                store.read(|r| r.prompt_content(session, 1, index)).unwrap().as_ref(),
                Some(block),
                "block {index}"
            );
        }
        assert_eq!(store.read(|r| r.prompt_content(session, 1, 7)).unwrap(), None);
        assert_eq!(store.read(|r| r.prompt_content(session, 2, 0)).unwrap(), None);
    }

    #[test]
    fn a_prompt_of_one_text_is_a_plain_message() {
        let dir = TempDir::new();
        let store = open(&dir.db());
        let session = new_session(&store, "s-1");

        prompt(&store, session, &[PromptContent::Text("hello".into())], 2);

        assert_eq!(entries(&store, session), [message(MessageRole::User, None, "hello")]);
        assert_eq!(store.read(|r| r.prompt_content(session, 1, 0)).unwrap(), None);
        assert_eq!(payloads(&dir.db()), 0);
    }

    #[test]
    fn reading_a_transcript_never_reads_a_payload() {
        let dir = TempDir::new();
        let store = open(&dir.db());
        let session = new_session(&store, "s-1");
        let blocks = prompt_of_every_kind(&picture(1000, 1));
        prompt(&store, session, &blocks, 2);
        apply(&store, session, &[chunk(MessageRole::Agent, Some("m"), "Seen")], 3);
        // The payloads gone (behind the store's back): what reads a transcript does not notice.
        let raw = rusqlite::Connection::open(dir.db()).unwrap();
        raw.execute_batch(
            "PRAGMA foreign_keys = OFF; DROP TRIGGER prompt_payloads_unused; DELETE FROM prompt_payloads;",
        )
        .unwrap();

        let window = store
            .read(|r| r.transcript_window(session, Window::Last(10)))
            .unwrap()
            .unwrap();
        assert!(matches!(&window.entries[0].entry, Entry::Message { content, .. } if content.len() == blocks.len()));
        let whole = store.read(|r| r.transcript(session)).unwrap().unwrap();
        assert_eq!(whole.entries.len(), 2);
        // Reading a payload does.
        assert!(store.read(|r| r.prompt_content(session, 1, 1)).is_err());
        // A block without a payload still reads.
        assert_eq!(
            store.read(|r| r.prompt_content(session, 1, 0)).unwrap(),
            Some(PromptContent::Text("Look at this".into()))
        );
    }

    #[test]
    fn the_same_image_twice_is_stored_once_and_goes_with_its_last_block() {
        let dir = TempDir::new();
        let store = open(&dir.db());
        let (first, second) = (new_session(&store, "s-1"), new_session(&store, "s-2"));
        let bytes = picture(50_000, 9);

        prompt(&store, first, &[image(&bytes), PromptContent::Text("one".into())], 2);
        prompt(&store, first, &[PromptContent::Text("again".into()), image(&bytes)], 3);
        prompt(&store, second, &[image(&bytes)], 4);
        prompt(&store, second, &[image(&picture(10, 1))], 5);

        assert_eq!(payloads(&dir.db()), 2);
        assert_eq!(
            store.read(|r| r.prompt_content(first, 2, 1)).unwrap(),
            Some(image(&bytes))
        );
        store.write(|w| w.delete_session(first)).unwrap();
        assert_eq!(payloads(&dir.db()), 2, "still used by the second session");
        assert_eq!(
            store.read(|r| r.prompt_content(second, 1, 0)).unwrap(),
            Some(image(&bytes))
        );
        store.write(|w| w.delete_session(second)).unwrap();
        assert_eq!(payloads(&dir.db()), 0);
    }

    #[test]
    fn a_block_too_large_is_refused_and_nothing_written() {
        let dir = TempDir::new();
        let store = open(&dir.db());
        let session = new_session(&store, "s-1");
        let big = vec![0u8; gargouille_model::agent::MAX_BLOCK_BYTES + 1];

        let refused =
            store.write(|w| w.add_user_prompt(session, &[PromptContent::Text("x".into()), image(&big)], Timestamp(2)));

        assert!(matches!(refused, Err(crate::Error::Unstorable { .. })), "{refused:?}");
        assert_eq!(entries(&store, session), []);
        assert_eq!(payloads(&dir.db()), 0);
    }

    #[test]
    fn a_single_text_too_large_is_refused_and_nothing_written() {
        let dir = TempDir::new();
        let store = open(&dir.db());
        let session = new_session(&store, "s-1");
        let big = "x".repeat(gargouille_model::agent::MAX_BLOCK_BYTES + 1);

        let refused = store.write(|w| w.add_user_prompt(session, &[PromptContent::Text(big)], Timestamp(2)));

        assert!(matches!(refused, Err(crate::Error::Unstorable { .. })), "{refused:?}");
        assert_eq!(entries(&store, session), []);
    }

    #[test]
    fn a_prompt_too_large_in_all_is_refused_and_nothing_written() {
        use gargouille_model::agent::{MAX_BLOCK_BYTES, MAX_PROMPT_BYTES};
        let dir = TempDir::new();
        let store = open(&dir.db());
        let session = new_session(&store, "s-1");
        let full = vec![0u8; MAX_BLOCK_BYTES];
        let mut blocks: Vec<PromptContent> = (0..MAX_PROMPT_BYTES / MAX_BLOCK_BYTES).map(|_| image(&full)).collect();
        blocks.push(PromptContent::Text("x".into()));

        let refused = store.write(|w| w.add_user_prompt(session, &blocks, Timestamp(2)));

        assert!(matches!(refused, Err(crate::Error::Unstorable { .. })), "{refused:?}");
        assert_eq!(entries(&store, session), []);
        assert_eq!(payloads(&dir.db()), 0);
    }

    #[test]
    fn an_empty_prompt_is_refused_and_nothing_written() {
        let dir = TempDir::new();
        let store = open(&dir.db());
        let session = new_session(&store, "s-1");

        let refused = store.write(|w| w.add_user_prompt(session, &[], Timestamp(2)));

        assert!(matches!(refused, Err(crate::Error::Unstorable { .. })), "{refused:?}");
        assert_eq!(entries(&store, session), []);
    }

    #[test]
    fn a_link_with_metadata_too_large_is_refused_and_nothing_written() {
        let dir = TempDir::new();
        let store = open(&dir.db());
        let session = new_session(&store, "s-1");
        let link = PromptContent::ResourceLink {
            uri: "https://example.com".into(),
            name: "example".into(),
            mime_type: None,
            title: None,
            description: Some("x".repeat(gargouille_model::agent::MAX_BLOCK_BYTES + 1)),
            size: None,
        };

        let refused =
            store.write(|w| w.add_user_prompt(session, &[PromptContent::Text("x".into()), link], Timestamp(2)));

        assert!(matches!(refused, Err(crate::Error::Unstorable { .. })), "{refused:?}");
        assert_eq!(entries(&store, session), []);
    }

    #[test]
    fn the_system_prompt_is_pending_until_claimed() {
        let dir = TempDir::new();
        let store = open(&dir.db());
        let with = new_session(&store, "s-1");
        let id = SessionId("s-2".into());
        let without = store
            .write(|w| {
                w.create_session(&NewSession {
                    agent: "fake",
                    agent_session: &id,
                    folder: Path::new("/work"),
                    additional_directories: &[],
                    about: None,
                    agent_title: None,
                    system_prompt: None,
                    system_prompt_sent: None,
                    status: SessionStatus::Open,
                    created_at: Timestamp(1),
                    updated_at: Timestamp(1),
                    starting: false,
                })
            })
            .unwrap()
            .0;

        assert_eq!(store.read(|r| r.pending_system_prompt(without)).unwrap(), None);
        assert_eq!(store.read(|r| r.pending_system_prompt(SessionKey(999))).unwrap(), None);
        assert_eq!(
            store.read(|r| r.pending_system_prompt(with)).unwrap().as_deref(),
            Some("Be brief.")
        );
        assert!(store.write(|w| w.mark_system_prompt_sent(with)).unwrap().0);
        assert_eq!(store.read(|r| r.pending_system_prompt(with)).unwrap(), None);
        assert_uses(
            &dir.db(),
            crate::sessions::sql::PENDING_SYSTEM_PROMPT,
            "INTEGER PRIMARY KEY",
        );
    }

    #[test]
    fn prompt_queries_search_their_indexes_and_sort_nothing() {
        let dir = TempDir::new();
        drop(open(&dir.db()));
        let db = dir.db();
        assert_uses(
            &db,
            crate::sessions::sql::PROMPT_BLOCKS,
            "sqlite_autoindex_session_prompt_blocks_1",
        );
        assert_uses(
            &db,
            crate::sessions::sql::PROMPT_CONTENT,
            "sqlite_autoindex_session_prompt_blocks_1",
        );
        assert_uses(&db, crate::sessions::sql::PROMPT_CONTENT, "INTEGER PRIMARY KEY");
        assert_uses(
            &db,
            crate::sessions::sql::PAYLOAD_BY_HASH,
            "sqlite_autoindex_prompt_payloads_1",
        );
        // Windows never read a payload.
        assert!(!crate::sessions::sql::PROMPT_BLOCKS.contains("prompt_payloads"));
        // The trigger finds whether a payload is still used through its index.
        assert_uses(
            &db,
            "SELECT 1 FROM session_prompt_blocks WHERE payload = ?1",
            "session_prompt_blocks_payload",
        );
    }

    #[test]
    fn a_database_at_the_third_migration_gains_prompt_blocks_and_keeps_its_transcripts() {
        let dir = TempDir::new();
        {
            let mut connection = rusqlite::Connection::open(dir.db()).unwrap();
            let transaction = connection.transaction().unwrap();
            for migration in &crate::MIGRATIONS[..3] {
                transaction.execute_batch(migration).unwrap();
            }
            transaction.pragma_update(None, "user_version", 3).unwrap();
            transaction
                .execute_batch(
                    "INSERT INTO meta (name, value) VALUES ('revision', '2');
                     INSERT INTO sessions (id, agent, agent_session, folder, created_at, updated_at, status, rev)
                       VALUES (1, 'fake', 's-1', '/work/widget', 1, 1, 'detached', 1);
                     INSERT INTO session_entries (session, seq, kind, role, text, at, updated_at)
                       VALUES (1, 1, 'message', 'user', 'hello', 1, 1);",
                )
                .unwrap();
            transaction.commit().unwrap();
        }

        let store = open(&dir.db());
        let session = SessionKey(1);
        assert_eq!(entries(&store, session), [message(MessageRole::User, None, "hello")]);
        prompt(&store, session, &[PromptContent::Text("look".into()), image(b"png")], 2);
        assert_eq!(
            store.read(|r| r.prompt_content(session, 2, 1)).unwrap(),
            Some(image(b"png"))
        );
    }
}

mod background;
mod briefs;
mod folds;
mod item_events;
mod llm_calls;
mod review;
mod search;
mod subagents;
mod views;
mod worktrees;

/// A connection's repositories are cached in the order listed, with when they were read; a new
/// list replaces the old one whole; another connection's stays; none listed yet: `None`.
#[test]
fn a_connections_repositories_are_cached_and_replaced_whole() {
    use gargouille_model::agent::ListedRepository;
    let dir = TempDir::new();
    let store = Store::open(&dir.db()).unwrap();
    let listed = |paths: &[&str]| -> Vec<ListedRepository> {
        paths
            .iter()
            .map(|path| ListedRepository {
                path: (*path).to_owned(),
                default_branch: Some("main".into()),
            })
            .collect()
    };
    assert_eq!(store.read(|r| r.repositories("github")).unwrap(), None);

    let ((), commit) = store
        .write(|w| w.set_repositories("github", &listed(&["acme/widget", "acme/api"]), Timestamp(10)))
        .unwrap();
    assert!(commit.changes.contains(&Change {
        entity: Entity::Connection,
        key: "github".into(),
        from_seq: None,
    }));
    store
        .write(|w| w.set_repositories("gitlab", &listed(&["group/app"]), Timestamp(11)))
        .unwrap();
    let cached = store.read(|r| r.repositories("github")).unwrap().unwrap();
    assert_eq!(cached.read_at, Timestamp(10));
    assert_eq!(cached.repositories, listed(&["acme/widget", "acme/api"]));

    store
        .write(|w| w.set_repositories("github", &listed(&["acme/api"]), Timestamp(20)))
        .unwrap();
    let cached = store.read(|r| r.repositories("github")).unwrap().unwrap();
    assert_eq!(cached.read_at, Timestamp(20));
    assert_eq!(cached.repositories, listed(&["acme/api"]));
    assert_eq!(
        store.read(|r| r.repositories("gitlab")).unwrap().unwrap().repositories,
        listed(&["group/app"])
    );
}

#[test]
fn a_stack_keeps_how_far_it_is_and_says_when_it_moves() {
    use gargouille_model::{ItemType, StackProgress};

    let dir = TempDir::new();
    let store = open(&dir.db());
    let stack = |merged| Item {
        key: ItemKey::stack("github", "github.com", "acme/widget", 56),
        item_type: ItemType::Stack,
        stack: Some(StackProgress { changes: 3, merged }),
        ..item(1, 100)
    };
    store.write(|w| w.put_item(&stack(1))).unwrap();
    let read = store.read(|r| r.item(&stack(1).key)).unwrap();
    assert_eq!(read, Some(stack(1)));

    let ((), same) = store.write(|w| w.put_item(&stack(1))).unwrap();
    assert!(same.changes.is_empty(), "the same progress changes nothing");
    let ((), moved) = store.write(|w| w.put_item(&stack(2))).unwrap();
    assert!(moved.changes.iter().any(|change| change.entity == Entity::Item));
}
