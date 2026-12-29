//! Views: the built-in ones over why the feeds bring items, a board feed's cards in columns.

use std::sync::Arc;
use std::time::Duration;

use futures::executor::block_on;
use gargouille_model::{Care, FeedEntry, ItemState, ItemType, Reason, Timestamp};

use super::{FakeKind, FakeTokens, Script, TempDir, entry, key};
use crate::{
    AgentsConfig, Display, Engine, EngineOptions, GroupBy, Origin, SourcesConfig, ViewDefinition, ViewId, ViewQuery,
};

/// A notifications feed and a board, read through one connection.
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
id = "roadmap"
connection = "fake"
kind = "board"
name = "Roadmap"
"#;

/// An engine on [`SOURCES`] that reads no feed: the tests store what the feeds said.
pub(super) fn start(dir: &TempDir) -> Engine {
    Engine::start(EngineOptions {
        database: dir.0.join("gargouille.db"),
        sources: SourcesConfig::parse(SOURCES).unwrap(),
        agents: AgentsConfig::default(),
        providers: dir.0.join("providers.toml"),
        llm: Arc::new(gargouille_llm::HttpConnect),
        kinds: vec![Arc::new(FakeKind(Arc::new(Script::default())))],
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

/// Stores `entries` as what feed `feed` holds now.
pub(super) fn put(engine: &Engine, feed: &str, entries: &[FeedEntry]) {
    engine
        .shared
        .store
        .write(|w| w.put_feed(feed, "fake", entries, true))
        .unwrap();
}

/// `number` as a card of column `status` at `position`.
fn card(number: u64, status: Option<&str>, position: u32) -> FeedEntry {
    FeedEntry {
        position: Some(position),
        board_status: status.map(str::to_owned),
        board_color: status.map(|_| "green".to_owned()),
        ..entry(number, Reason::Watching, Timestamp(100 + i64::from(position)))
    }
}

fn numbers(engine: &Engine, id: ViewId) -> Vec<u64> {
    block_on(engine.view(id))
        .unwrap()
        .into_iter()
        .map(|row| match row.row.item.key.item() {
            gargouille_model::ItemRef::Change(number) => *number,
            other => panic!("{other:?}"),
        })
        .collect()
}

#[test]
fn the_built_in_views_keep_items_by_why_the_feeds_bring_them() {
    let dir = TempDir::new();
    let engine = start(&dir);
    let merged = FeedEntry {
        item: gargouille_model::Item {
            state: ItemState::Merged,
            ..entry(5, Reason::ReviewRequested, Timestamp(50)).item
        },
        ..entry(5, Reason::ReviewRequested, Timestamp(50))
    };
    put(
        &engine,
        "inbox",
        &[
            entry(1, Reason::ReviewRequested, Timestamp(10)),
            entry(2, Reason::Author, Timestamp(20)),
            entry(3, Reason::Mention, Timestamp(30)),
            entry(4, Reason::ReviewRequested, Timestamp(40)),
            merged,
        ],
    );
    // Assigned on the board: a reason of another feed counts too.
    put(
        &engine,
        "roadmap",
        &[FeedEntry {
            reason: Some(Reason::Assigned),
            ..card(3, Some("Doing"), 1)
        }],
    );

    assert_eq!(
        numbers(&engine, ViewId::ReviewRequests),
        [4, 1],
        "newest first; a merged change is left out"
    );
    assert_eq!(numbers(&engine, ViewId::Authored), [2]);
    assert_eq!(numbers(&engine, ViewId::Assigned), [3]);

    // Done: out of the built-in views.
    block_on(engine.mark_done(key(4), Origin::Click)).unwrap();
    assert_eq!(numbers(&engine, ViewId::ReviewRequests), [1]);

    let counts: Vec<(ViewId, usize)> = block_on(engine.views())
        .unwrap()
        .into_iter()
        .map(|view| (view.id, view.count))
        .collect();
    assert_eq!(
        counts,
        [
            (ViewId::ReviewRequests, 1),
            (ViewId::Authored, 1),
            (ViewId::Assigned, 1),
            (ViewId::Board("roadmap".into()), 1),
        ]
    );
}

#[test]
fn a_board_feed_is_a_view_of_its_cards_in_the_boards_order() {
    let dir = TempDir::new();
    let engine = start(&dir);
    put(&engine, "inbox", &[entry(9, Reason::Mention, Timestamp(900))]);
    put(
        &engine,
        "roadmap",
        &[
            card(1, Some("Shipped"), 3),
            card(2, Some("Up next"), 1),
            card(3, None, 2),
            card(4, Some("Up next"), 0),
        ],
    );

    let views = block_on(engine.views()).unwrap();
    let board = views
        .iter()
        .find(|view| view.id == ViewId::Board("roadmap".into()))
        .expect("the board feed is a view");
    assert_eq!(board.count, 4);
    let feed = board.feed.as_ref().expect("with its feed");
    assert_eq!(
        (feed.name.as_deref(), feed.connection.as_str()),
        (Some("Roadmap"), "fake")
    );
    assert!(
        !views.iter().any(|view| view.id == ViewId::Board("inbox".into())),
        "a notifications feed is not a board"
    );

    let rows = block_on(engine.view(ViewId::Board("roadmap".into()))).unwrap();
    let cards: Vec<(u64, Option<String>)> = rows
        .iter()
        .map(|row| {
            let number = match row.row.item.key.item() {
                gargouille_model::ItemRef::Change(number) => *number,
                other => panic!("{other:?}"),
            };
            (number, row.card.as_ref().and_then(|card| card.status.clone()))
        })
        .collect();
    assert_eq!(
        cards,
        [
            (4, Some("Up next".into())),
            (2, Some("Up next".into())),
            (3, None),
            (1, Some("Shipped".into())),
        ],
        "by position, each with its column"
    );
    assert_eq!(
        rows[0].card.as_ref().and_then(|card| card.color.as_deref()),
        Some("green")
    );
    assert!(
        numbers(&engine, ViewId::Board("inbox".into())).is_empty(),
        "a feed that is not a board keeps nothing"
    );
}

/// What a view of the user's keeps: every filter at once narrows, each lets any of its values.
fn definition(query: ViewQuery) -> ViewDefinition {
    ViewDefinition {
        name: "Mine".into(),
        place: "Work".into(),
        query,
        group_by: GroupBy::State,
        display: Display::List,
    }
}

/// `number`, of `author` (a bot or not), labelled `labels`, in `path`.
fn made(number: u64, reason: Reason, author: &str, bot: bool, labels: &[&str], path: &str) -> FeedEntry {
    let mut entry = entry(number, reason, Timestamp(i64::try_from(number).unwrap() * 10));
    entry.item.key = gargouille_model::ItemKey::change("fake", "example.com", path, number);
    entry.item.author = Some(author.into());
    entry.item.author_is_bot = bot;
    entry.item.labels = labels
        .iter()
        .map(|name| gargouille_model::Label {
            name: (*name).into(),
            color: None,
        })
        .collect();
    entry
}

fn saved_numbers(engine: &Engine, query: ViewQuery) -> Vec<u64> {
    let id = block_on(engine.add_view(definition(query))).unwrap();
    let kept = numbers(engine, id.clone());
    let ViewId::Saved(saved) = id else { panic!("{id:?}") };
    assert!(block_on(engine.delete_view(saved)).unwrap());
    kept
}

/// The inbox's changes 1 to 5 (each its own author, labels, repository, type, state, reason)
/// and the board's cards 6 and 7.
fn store_varied(engine: &Engine) {
    let mut draft = made(3, Reason::ReviewRequested, "someone", false, &["bug"], "acme/widget");
    draft.item.state = ItemState::Draft;
    let mut issue = made(4, Reason::Assigned, "someone", false, &[], "acme/other");
    issue.item.item_type = ItemType::Issue;
    let mut merged = made(5, Reason::Author, "me", false, &[], "acme/widget");
    merged.item.state = ItemState::Merged;
    put(
        engine,
        "inbox",
        &[
            made(
                1,
                Reason::ReviewRequested,
                "someone",
                false,
                &["bug", "ui"],
                "acme/widget",
            ),
            made(2, Reason::Mention, "renovate", true, &["deps"], "acme/widget"),
            draft,
            issue,
            merged,
        ],
    );
    put(
        engine,
        "roadmap",
        &[card(6, Some("Doing"), 0), card(7, Some("Done"), 1)],
    );
}

#[test]
fn a_view_of_the_users_keeps_what_its_feeds_and_filters_let_through() {
    let dir = TempDir::new();
    let engine = start(&dir);
    store_varied(&engine);
    let all = |query: ViewQuery| saved_numbers(&engine, query);
    assert_eq!(
        all(ViewQuery::default()),
        [7, 6, 5, 4, 3, 2, 1],
        "nothing asked: every feed's, newest first"
    );
    assert_eq!(
        all(ViewQuery {
            feeds: vec!["roadmap".into()],
            ..ViewQuery::default()
        }),
        [7, 6],
        "a feed"
    );
    assert_eq!(
        all(ViewQuery {
            containers: vec!["acme/other".into()],
            ..ViewQuery::default()
        }),
        [4],
        "a repository"
    );
    assert_eq!(
        all(ViewQuery {
            types: vec![ItemType::Issue],
            ..ViewQuery::default()
        }),
        [4],
        "a type"
    );
    assert_eq!(
        all(ViewQuery {
            states: vec![ItemState::Draft, ItemState::Merged],
            ..ViewQuery::default()
        }),
        [5, 3],
        "states"
    );
    assert_eq!(
        all(ViewQuery {
            authors: vec!["me".into(), "renovate".into()],
            ..ViewQuery::default()
        }),
        [5, 2],
        "authors"
    );
    assert_eq!(
        all(ViewQuery {
            bot: Some(true),
            ..ViewQuery::default()
        }),
        [2],
        "bots"
    );
    assert_eq!(
        all(ViewQuery {
            labels: vec!["bug".into()],
            ..ViewQuery::default()
        }),
        [3, 1],
        "a label"
    );
    assert_eq!(
        all(ViewQuery {
            reasons: vec![Reason::ReviewRequested],
            ..ViewQuery::default()
        }),
        [3, 1],
        "why a feed brought it"
    );
    assert_eq!(
        all(ViewQuery {
            sources: vec!["github".into()],
            ..ViewQuery::default()
        }),
        Vec::<u64>::new(),
        "a source it has none of"
    );
    assert_eq!(
        all(ViewQuery {
            columns: vec!["Doing".into()],
            ..ViewQuery::default()
        }),
        [6],
        "a board's column"
    );
    assert_eq!(
        all(ViewQuery {
            states: vec![ItemState::Open, ItemState::Draft],
            labels: vec!["bug".into()],
            bot: Some(false),
            ..ViewQuery::default()
        }),
        [3, 1],
        "every filter at once"
    );
}

#[test]
fn a_view_of_the_users_keeps_by_care_and_leaves_what_is_done_out() {
    let dir = TempDir::new();
    let engine = start(&dir);
    store_varied(&engine);
    let all = |query: ViewQuery| saved_numbers(&engine, query);
    let needs_me = all(ViewQuery {
        cares: vec![Care::NeedsMe],
        ..ViewQuery::default()
    });
    let rest = all(ViewQuery {
        cares: vec![Care::Later, Care::Dismissed],
        ..ViewQuery::default()
    });
    assert_eq!(needs_me.len() + rest.len(), 7, "care: {needs_me:?} {rest:?}");
    assert!(needs_me.contains(&1), "a review asked needs the user");

    // Done: out, as from the built-in views.
    block_on(engine.mark_done(key(1), Origin::Click)).unwrap();
    assert_eq!(
        all(ViewQuery {
            reasons: vec![Reason::ReviewRequested],
            ..ViewQuery::default()
        }),
        [3]
    );
}

#[test]
fn a_view_of_the_users_shown_as_a_board_keeps_its_cards_in_the_boards_order() {
    let dir = TempDir::new();
    let engine = start(&dir);
    put(&engine, "inbox", &[entry(9, Reason::Mention, Timestamp(900))]);
    put(
        &engine,
        "roadmap",
        &[
            card(1, Some("Shipped"), 2),
            card(2, Some("Up next"), 0),
            card(3, None, 1),
        ],
    );
    let id = block_on(engine.add_view(ViewDefinition {
        display: Display::Board,
        ..definition(ViewQuery {
            feeds: vec!["roadmap".into()],
            ..ViewQuery::default()
        })
    }))
    .unwrap();
    let rows = block_on(engine.view(id)).unwrap();
    let cards: Vec<Option<String>> = rows
        .iter()
        .map(|row| row.card.as_ref().and_then(|card| card.status.clone()))
        .collect();
    assert_eq!(cards, [Some("Up next".into()), None, Some("Shipped".into())]);
}

#[test]
fn a_view_of_the_users_is_listed_edited_and_deleted() {
    let dir = TempDir::new();
    let engine = start(&dir);
    put(
        &engine,
        "inbox",
        &[
            entry(1, Reason::ReviewRequested, Timestamp(10)),
            entry(2, Reason::Mention, Timestamp(20)),
        ],
    );
    let mut changes = engine.changes();
    let asked = definition(ViewQuery {
        reasons: vec![Reason::ReviewRequested],
        ..ViewQuery::default()
    });
    let id = block_on(engine.add_view(asked.clone())).unwrap();
    let ViewId::Saved(saved) = id.clone() else {
        panic!("{id:?}")
    };
    let published = changes.try_recv().unwrap();
    assert!(
        published
            .changes
            .iter()
            .any(|change| change.entity == crate::Changed::View && change.key == saved.to_string()),
        "the change is published"
    );

    let listed = |engine: &Engine| -> Vec<(ViewId, Option<String>, usize)> {
        block_on(engine.views())
            .unwrap()
            .into_iter()
            .filter(|view| matches!(view.id, ViewId::Saved(_)))
            .map(|view| (view.id, view.saved.map(|saved| saved.name), view.count))
            .collect()
    };
    assert_eq!(
        listed(&engine),
        [(id.clone(), Some("Mine".into()), 1)],
        "after the boards"
    );
    let views = block_on(engine.views()).unwrap();
    assert!(matches!(views.last().map(|view| &view.id), Some(ViewId::Saved(_))));

    let renamed = ViewDefinition {
        name: "Everything".into(),
        query: ViewQuery::default(),
        ..asked.clone()
    };
    assert!(block_on(engine.edit_view(saved, renamed.clone())).unwrap());
    assert_eq!(listed(&engine), [(id.clone(), Some("Everything".into()), 2)]);
    let saved_view = block_on(engine.views())
        .unwrap()
        .into_iter()
        .find(|view| view.id == id)
        .and_then(|view| view.saved);
    assert_eq!(saved_view, Some(renamed), "read back as written");

    // A name or a place made of nothing is refused.
    for bad in [
        ViewDefinition {
            name: "  ".into(),
            ..asked.clone()
        },
        ViewDefinition {
            place: String::new(),
            ..asked.clone()
        },
    ] {
        assert!(block_on(engine.add_view(bad.clone())).is_err());
        assert!(block_on(engine.edit_view(saved, bad)).is_err());
    }

    assert!(block_on(engine.delete_view(saved)).unwrap());
    assert!(listed(&engine).is_empty(), "no longer listed");
    assert!(numbers(&engine, id).is_empty(), "a view gone keeps nothing");
    assert!(!block_on(engine.delete_view(saved)).unwrap());
    assert!(!block_on(engine.edit_view(saved, asked)).unwrap());
}

#[test]
fn a_definition_without_its_version_is_not_read() {
    assert!(
        ViewDefinition::from_stored("Mine", "Work", r#"{"query":{},"group_by":"state","display":"list"}"#).is_err()
    );
    assert!(
        ViewDefinition::from_stored(
            "Mine",
            "Work",
            r#"{"version":2,"query":{},"group_by":"state","display":"list"}"#
        )
        .is_err(),
        "nor one of a later version"
    );
    let read = ViewDefinition::from_stored(
        "Mine",
        "Work",
        r#"{"version":1,"query":{"feeds":["inbox"]},"group_by":"author","display":"list"}"#,
    )
    .unwrap();
    assert_eq!(read.query.feeds, ["inbox"]);
    assert_eq!(read.group_by, GroupBy::Author);
    assert_eq!(
        read.to_stored(),
        r#"{"version":1,"query":{"feeds":["inbox"],"sources":[],"containers":[],"types":[],"states":[],"authors":[],"bot":null,"labels":[],"reasons":[],"cares":[],"columns":[]},"group_by":"author","display":"list"}"#
    );
}

#[test]
fn the_choices_of_a_view_are_what_the_feeds_hold() {
    let dir = TempDir::new();
    let engine = start(&dir);
    put(
        &engine,
        "inbox",
        &[
            made(
                1,
                Reason::ReviewRequested,
                "someone",
                false,
                &["bug", "ui"],
                "acme/widget",
            ),
            made(2, Reason::Mention, "renovate", true, &["deps"], "acme/other"),
        ],
    );
    put(&engine, "roadmap", &[card(6, Some("Doing"), 0), card(7, None, 1)]);
    let choices = block_on(engine.view_choices()).unwrap();
    let feeds: Vec<(&str, bool)> = choices
        .feeds
        .iter()
        .map(|feed| (feed.feed.id.as_str(), feed.board))
        .collect();
    assert_eq!(feeds, [("inbox", false), ("roadmap", true)]);
    assert_eq!(choices.sources, ["fake"]);
    assert_eq!(choices.containers, ["acme/other", "acme/widget"]);
    assert_eq!(
        choices.authors,
        [("renovate".to_owned(), true), ("someone".to_owned(), false)]
    );
    assert_eq!(choices.labels, ["bug", "deps", "ui"]);
    assert_eq!(choices.columns, ["Doing"]);
}

#[test]
fn a_feed_removed_is_left_out_and_a_view_with_none_left_keeps_nothing() {
    let dir = TempDir::new();
    let engine = start(&dir);
    store_varied(&engine);
    // "gone" was a feed once: the configuration no longer has it.
    let both = block_on(engine.add_view(definition(ViewQuery {
        feeds: vec!["roadmap".into(), "gone".into()],
        ..ViewQuery::default()
    })))
    .unwrap();
    let only_gone = block_on(engine.add_view(definition(ViewQuery {
        feeds: vec!["gone".into()],
        ..ViewQuery::default()
    })))
    .unwrap();
    assert_eq!(numbers(&engine, both.clone()), [7, 6], "the feeds left are read");
    assert!(
        numbers(&engine, only_gone.clone()).is_empty(),
        "none left: nothing, not every feed"
    );
    let views = block_on(engine.views()).unwrap();
    let missing = |id: &ViewId| {
        views
            .iter()
            .find(|view| &view.id == id)
            .map(|view| (view.missing_feeds.clone(), view.count))
    };
    assert_eq!(missing(&both), Some((vec!["gone".to_owned()], 2)));
    assert_eq!(missing(&only_gone), Some((vec!["gone".to_owned()], 0)));
}
