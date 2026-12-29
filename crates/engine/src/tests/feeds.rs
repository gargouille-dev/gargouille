//! Event feeds and list feeds (#418): what happened that concerns the user (a notification)
//! reaches the inbox, the tray, notifications and briefs; what matches a query now (a search, a
//! board) only views. An item both bring is one item: in the view always, in the inbox through
//! its event.

use std::sync::Arc;
use std::time::Duration;

use futures::executor::block_on;
use gargouille_model::{FeedEntry, ItemKey, Reason, Timestamp};

use super::{FakeKind, FakeTokens, Script, TempDir, entry, key, poll};
use crate::{AgentsConfig, Engine, EngineOptions, InboxQuery, SourcesConfig, ViewId};

/// The notifications (an event feed), a search and a board (list feeds), through one connection.
const SOURCES: &str = r#"
version = 1

[[connection]]
id = "fake"
kind = "fake"
url = "https://example.com"

[[feed]]
id = "inbox"
connection = "fake"
kind = "notifications"

[[feed]]
id = "mine"
connection = "fake"
kind = "search"
name = "Mine"

[[feed]]
id = "roadmap"
connection = "fake"
kind = "board"
name = "Roadmap"
"#;

fn start(dir: &TempDir, script: &Arc<Script>, sources: &str) -> Engine {
    Engine::start(EngineOptions {
        database: dir.0.join("gargouille.db"),
        sources: SourcesConfig::parse(sources).unwrap(),
        agents: AgentsConfig::default(),
        providers: dir.0.join("providers.toml"),
        llm: Arc::new(gargouille_llm::HttpConnect),
        kinds: vec![Arc::new(FakeKind(Arc::clone(script)))],
        tokens: Arc::new(FakeTokens::default()),
        poll_interval: Duration::from_secs(3600),
        git: crate::GitOptions::new(dir.0.join("data")),
        avatars: dir.0.join("avatars"),
        images: dir.0.join("images"),
        pictures: Arc::new(super::Offline),
        host: super::host(),
    })
    .unwrap()
}

fn put(engine: &Engine, feed: &str, entries: &[FeedEntry]) {
    engine
        .shared
        .store
        .write(|w| w.put_feed(feed, "fake", entries, true))
        .unwrap();
}

fn keys(rows: impl IntoIterator<Item = ItemKey>) -> Vec<ItemKey> {
    rows.into_iter().collect()
}

#[test]
fn a_list_feeds_items_are_in_views_and_never_in_the_inbox() {
    let dir = TempDir::new();
    let engine = start(&dir, &Arc::new(Script::default()), SOURCES);
    put(
        &engine,
        "mine",
        &[
            entry(1, Reason::ReviewRequested, Timestamp(10)),
            entry(2, Reason::Author, Timestamp(20)),
        ],
    );
    put(&engine, "roadmap", &[entry(3, Reason::Assigned, Timestamp(30))]);
    // Item 2 also through an event: someone commented on it.
    put(&engine, "inbox", &[entry(2, Reason::Comment, Timestamp(20))]);

    let inbox = block_on(engine.inbox(InboxQuery::default())).unwrap().rows;
    assert_eq!(
        keys(inbox.iter().map(|row| row.item.key.clone())),
        [key(2)],
        "only what an event brought"
    );
    assert_eq!(inbox[0].feeds, ["inbox"], "through its event only");
    assert_eq!(inbox[0].reasons, [Reason::Comment]);

    let view = |id| {
        keys(
            block_on(engine.view(id))
                .unwrap()
                .into_iter()
                .map(|row| row.row.item.key),
        )
    };
    assert_eq!(view(ViewId::ReviewRequests), [key(1)]);
    assert_eq!(view(ViewId::Authored), [key(2)], "in the view always");
    assert_eq!(view(ViewId::Assigned), [key(3)]);
    assert_eq!(view(ViewId::Board("roadmap".into())), [key(3)]);

    // Opened from a view, the item is shown with every feed it is in.
    let opened = block_on(engine.item(key(1))).unwrap().expect("item 1");
    assert_eq!(opened.row.feeds, ["mine"]);
}

#[test]
fn a_list_feeds_items_are_neither_notified_briefed_nor_read_in_the_background() {
    let dir = TempDir::new();
    let script = Arc::new(Script::default());
    *script.in_background.lock().unwrap() = true;
    let fresh = Timestamp(Timestamp::now().0 + 60_000);
    script.by_feed.lock().unwrap().insert(
        "mine".into(),
        [Ok(poll(vec![entry(1, Reason::ReviewRequested, fresh)], "e1"))].into(),
    );
    script.by_feed.lock().unwrap().insert(
        "inbox".into(),
        [Ok(poll(vec![entry(2, Reason::ReviewRequested, fresh)], "e1"))].into(),
    );
    let engine = start(&dir, &script, SOURCES);
    let mut notifications = engine.notifications();

    block_on(engine.sync_once()).unwrap();

    let told: Vec<ItemKey> = std::iter::from_fn(|| notifications.try_recv().ok())
        .map(|notification| notification.key)
        .collect();
    assert_eq!(told, [key(2)], "the event is told; the list's item is not");
    assert!(
        engine.shared.store.read(|r| r.brief(&key(1))).unwrap().is_none(),
        "no brief of a list's item"
    );
    assert!(
        engine.shared.store.read(|r| r.brief(&key(2))).unwrap().is_some(),
        "the event's item is briefed"
    );
    assert!(
        !script
            .details_read
            .lock()
            .unwrap()
            .iter()
            .any(|(read, _)| *read == key(1)),
        "a list's item is not read in the background"
    );
}

#[test]
fn each_list_feed_is_a_view_of_its_own() {
    let dir = TempDir::new();
    let engine = start(&dir, &Arc::new(Script::default()), SOURCES);
    // Watching: no built-in view keeps them, the list's own view does.
    put(
        &engine,
        "mine",
        // The older first: the view orders them.
        &[
            entry(1, Reason::Watching, Timestamp(10)),
            entry(2, Reason::Watching, Timestamp(20)),
        ],
    );
    put(&engine, "inbox", &[entry(9, Reason::Mention, Timestamp(90))]);

    let views = block_on(engine.views()).unwrap();
    let ids: Vec<&ViewId> = views.iter().map(|view| &view.id).collect();
    assert_eq!(
        ids,
        [
            &ViewId::ReviewRequests,
            &ViewId::Authored,
            &ViewId::Assigned,
            &ViewId::List("mine".into()),
            &ViewId::Board("roadmap".into()),
        ],
        "the lists in the configuration's order; the notifications are no view"
    );
    let mine = &views[3];
    assert_eq!(mine.count, 2);
    assert_eq!(mine.feed.as_ref().and_then(|feed| feed.name.as_deref()), Some("Mine"));

    let rows = block_on(engine.view(ViewId::List("mine".into()))).unwrap();
    assert_eq!(
        keys(rows.iter().map(|row| row.row.item.key.clone())),
        [key(2), key(1)],
        "newest first"
    );
    assert!(rows.iter().all(|row| row.card.is_none()), "no columns");
    assert!(
        block_on(engine.view(ViewId::List("inbox".into()))).unwrap().is_empty(),
        "an event feed is not a list"
    );
}
