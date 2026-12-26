//! The full-text index of stored items: what the command palette searches.

use std::time::{Duration, Instant};

use gargouille_model::{Comment, Discussion, Item, ItemKey, ItemType, Label, Section, Timestamp};

use super::sessions::{assert_uses, plan};
use super::{TempDir, item, key, open};
use crate::{CACHE_VERSION, SearchField, Store, TextHit};

fn search(store: &Store, text: &str) -> Vec<TextHit> {
    store.read(|r| r.search_text(text, 20)).unwrap()
}

fn keys(hits: &[TextHit]) -> Vec<ItemKey> {
    hits.iter().map(|hit| hit.item.key.clone()).collect()
}

/// What a snippet marks, as text.
fn marked(hit: &TextHit) -> Vec<&str> {
    hit.snippet
        .marks
        .iter()
        .map(|range| &hit.snippet.text[range.clone()])
        .collect()
}

fn comment(author: &str, body: &str) -> Comment {
    Comment {
        id: format!("{author}-1"),
        author: author.into(),
        author_is_bot: false,
        body: body.into(),
        at: Timestamp(10),
        avatar: None,
        review: None,
        on_code: false,
    }
}

fn details(description: &str, comments: &[Comment]) -> Vec<Section> {
    vec![
        Section::Description(description.into()),
        Section::Discussion(Discussion {
            comments: comments.to_vec(),
            total: None,
        }),
    ]
}

fn titled(number: u64, title: &str) -> Item {
    Item {
        title: title.into(),
        ..item(number, 100)
    }
}

#[test]
fn a_stored_item_is_found_by_its_title_reference_author_repository_and_labels() {
    let dir = TempDir::new();
    let store = open(&dir.db());
    let mut ticket = titled(2, "Something else");
    ticket.key = ItemKey::ticket("jira", "issues.example.com", "KAFKA-77");
    ticket.item_type = ItemType::Ticket;
    ticket.author = Some("ada".into());
    ticket.labels = vec![Label {
        name: "flaky-test".into(),
        color: None,
    }];
    store
        .write(|w| {
            w.put_item(&titled(1, "Crash when the cache is cold"))?;
            w.put_item(&ticket)
        })
        .unwrap();

    let hits = search(&store, "cold");
    assert_eq!(keys(&hits), [key(1)]);
    assert_eq!(hits[0].field, SearchField::Title);
    assert_eq!(marked(&hits[0]), ["cold"]);
    assert_eq!(
        hits[0].snippet.text, "Crash when the cache is cold",
        "a short field whole"
    );

    let ticket_key = ItemKey::ticket("jira", "issues.example.com", "KAFKA-77");
    assert_eq!(
        keys(&search(&store, "KAFKA-77")),
        std::slice::from_ref(&ticket_key),
        "its reference"
    );
    assert_eq!(search(&store, "KAFKA-77")[0].field, SearchField::Reference);
    let by_author = search(&store, "ada");
    assert_eq!(
        (keys(&by_author), by_author[0].field),
        (vec![ticket_key.clone()], SearchField::Author)
    );
    let by_repository = search(&store, "acme/widget");
    assert_eq!(
        (keys(&by_repository), by_repository[0].field),
        (vec![key(1)], SearchField::Repository)
    );
    let by_label = search(&store, "flaky");
    assert_eq!(
        (keys(&by_label), by_label[0].field),
        (vec![ticket_key], SearchField::Labels)
    );
    // Every word must match, each as a word's start, whatever the case.
    assert_eq!(keys(&search(&store, "CRASH co")), [key(1)]);
    assert_eq!(keys(&search(&store, "crash ada")), [], "every word must match");
    assert!(search(&store, "rash").is_empty(), "inside a word is no match");
}

#[test]
fn a_deep_match_in_a_comment_says_so_with_its_snippet() {
    let dir = TempDir::new();
    let store = open(&dir.db());
    store.write(|w| w.put_item(&titled(1, "Widget crashes"))).unwrap();
    store
        .write(|w| {
            w.put_details(
                &key(1),
                &details(
                    "Steps: open the widget and wait.",
                    &[
                        comment("ada", "I can reproduce it."),
                        comment(
                            "bob",
                            "It only happens when the segfault handler runs twice, after a reload of the whole page.",
                        ),
                    ],
                ),
                None,
                Timestamp(100),
                Timestamp(1),
            )
        })
        .unwrap();

    let hits = search(&store, "segfault");
    assert_eq!(keys(&hits), [key(1)]);
    assert_eq!(hits[0].field, SearchField::Comments);
    assert_eq!(marked(&hits[0]), ["segfault"]);
    assert!(
        hits[0].snippet.text.contains("the segfault handler"),
        "around the match"
    );

    // A word of its title and one of a comment: found too.
    assert_eq!(keys(&search(&store, "widget segfault")), [key(1)]);

    let hits = search(&store, "steps");
    assert_eq!(hits[0].field, SearchField::Description);
    assert_eq!(marked(&hits[0]), ["Steps"]);
}

#[test]
fn a_match_in_the_title_ranks_above_one_deep_in_the_text() {
    let dir = TempDir::new();
    let store = open(&dir.db());
    store
        .write(|w| {
            w.put_item(&titled(1, "Docs typo"))?;
            w.put_item(&titled(2, "Memory leak in the parser"))?;
            w.put_details(
                &key(1),
                &details("", &[comment("ada", "Looks like a memory leak to me, not a typo.")]),
                None,
                Timestamp(100),
                Timestamp(1),
            )
        })
        .unwrap();
    assert_eq!(keys(&search(&store, "memory leak")), [key(2), key(1)]);
}

#[test]
fn the_index_follows_an_item_and_its_details_when_they_change() {
    let dir = TempDir::new();
    let store = open(&dir.db());
    store.write(|w| w.put_item(&titled(1, "Old title"))).unwrap();
    store
        .write(|w| {
            w.put_details(
                &key(1),
                &details("", &[comment("ada", "first thought")]),
                None,
                Timestamp(100),
                Timestamp(1),
            )
        })
        .unwrap();
    assert_eq!(keys(&search(&store, "old")), [key(1)]);

    let mut renamed = titled(1, "New title");
    renamed.updated_at = Timestamp(200);
    store
        .write(|w| {
            w.put_item(&renamed)?;
            w.put_details(
                &key(1),
                &details("", &[comment("ada", "second thought")]),
                None,
                Timestamp(200),
                Timestamp(2),
            )
        })
        .unwrap();
    assert!(search(&store, "old").is_empty(), "its old title is gone");
    assert!(search(&store, "first").is_empty(), "its old comments too");
    assert_eq!(keys(&search(&store, "new")), [key(1)]);
    assert_eq!(keys(&search(&store, "second")), [key(1)]);
    assert_eq!(search(&store, "thought").len(), 1, "one row per item");
}

#[test]
fn a_wiped_cache_wipes_its_index_and_items_stored_again_are_found() {
    let dir = TempDir::new();
    let store = open(&dir.db());
    store.write(|w| w.put_item(&titled(1, "Searchable"))).unwrap();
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
    assert!(search(&store, "searchable").is_empty(), "nothing left of the old cache");
    store.write(|w| w.put_item(&titled(2, "Searchable again"))).unwrap();
    assert_eq!(keys(&search(&store, "searchable")), [key(2)]);
}

#[test]
fn what_the_query_language_reads_is_plain_text() {
    let dir = TempDir::new();
    let store = open(&dir.db());
    store
        .write(|w| w.put_item(&titled(1, "Say \"NOT\" AND mean it: col*umn (yes) hello")))
        .unwrap();
    // What each text finds: its words, as words, never as FTS5's syntax.
    for (text, expected) in [
        ("\"", vec![]),
        ("NOT", vec![key(1)]),
        ("AND", vec![key(1)]),
        ("mean OR", vec![]),
        ("NOT and", vec![key(1)]),
        ("col*", vec![key(1)]),
        ("(yes", vec![key(1)]),
        ("title:say", vec![]),
        ("-mean", vec![key(1)]),
        ("^say", vec![key(1)]),
        ("NEAR(say mean)", vec![]),
        ("#", vec![]),
        ("!", vec![]),
        ("", vec![]),
        ("   ", vec![]),
        // A control character separates words, as a space does.
        ("he\0llo", vec![]),
        ("say\0mean", vec![key(1)]),
        // A script newer than the tokenizer's Unicode tables: no token, no match, no error.
        ("\u{1E900}\u{1E901}", vec![]),
    ] {
        let hits = store.read(|r| r.search_text(text, 20));
        let hits = hits.unwrap_or_else(|error| panic!("{text:?} reads as text: {error}"));
        assert_eq!(keys(&hits), expected, "{text:?}");
    }
}

#[test]
fn accents_and_case_are_folded() {
    let dir = TempDir::new();
    let store = open(&dir.db());
    store
        .write(|w| {
            w.put_item(&titled(1, "Déjà vu"))?;
            w.put_item(&titled(2, "Crème brûlée"))
        })
        .unwrap();
    assert_eq!(keys(&search(&store, "deja")), [key(1)]);
    assert_eq!(keys(&search(&store, "CREME brulee")), [key(2)]);
    assert_eq!(keys(&search(&store, "DÉJÀ")), [key(1)]);
}

/// FTS5 segments written so far: a write to the index adds one.
fn index_writes(dir: &TempDir) -> i64 {
    rusqlite::Connection::open(dir.db())
        .unwrap()
        .query_row("SELECT count(*) FROM item_search_data", [], |row| row.get(0))
        .unwrap()
}

/// What an item says of itself or its details' text unchanged, the index is not written: an
/// update time, a state, the checks of a running pipeline rewrite nothing.
#[test]
fn the_index_is_written_only_when_its_text_changes() {
    let dir = TempDir::new();
    let store = open(&dir.db());
    let check = |status| {
        Section::Checks(vec![gargouille_model::Check {
            name: "ci".into(),
            status,
            conclusion: None,
            url: None,
            run_id: None,
            job_id: None,
            started_at: None,
            completed_at: None,
            steps: Vec::new(),
        }])
    };
    let with = |status| {
        let mut sections = details("A description", &[comment("ada", "A comment")]);
        sections.push(check(status));
        sections
    };
    store.write(|w| w.put_item(&titled(1, "Title"))).unwrap();
    store
        .write(|w| {
            w.put_details(
                &key(1),
                &with(gargouille_model::CheckStatus::Queued),
                None,
                Timestamp(100),
                Timestamp(1),
            )
        })
        .unwrap();
    let before = index_writes(&dir);

    let mut touched = titled(1, "Title");
    touched.updated_at = Timestamp(300);
    touched.state = gargouille_model::ItemState::Closed;
    touched.author_avatar = Some("https://example.com/a.png".into());
    store.write(|w| w.put_item(&touched)).unwrap();
    store
        .write(|w| {
            w.put_details(
                &key(1),
                &with(gargouille_model::CheckStatus::InProgress),
                None,
                Timestamp(300),
                Timestamp(2),
            )
        })
        .unwrap();
    assert_eq!(index_writes(&dir), before, "nothing indexed changed");

    store.write(|w| w.put_item(&titled(1, "Another title"))).unwrap();
    assert!(index_writes(&dir) > before, "a new title is written");
    assert_eq!(keys(&search(&store, "another")), [key(1)]);
}

#[test]
fn a_reviews_summary_is_searched_with_the_comments() {
    let dir = TempDir::new();
    let store = open(&dir.db());
    store.write(|w| w.put_item(&titled(1, "Widget"))).unwrap();
    let reviews = Section::Reviews(gargouille_model::Reviews {
        reviewers: vec![gargouille_model::Review {
            reviewer: "ada".into(),
            state: gargouille_model::ReviewState::ChangesRequested,
            body: Some("Please split the migration out.".into()),
            at: None,
            mine: false,
            outdated: false,
            avatar: None,
        }],
        rules: Vec::new(),
    });
    store
        .write(|w| w.put_details(&key(1), &[reviews], None, Timestamp(100), Timestamp(1)))
        .unwrap();
    let hits = search(&store, "migration");
    assert_eq!(keys(&hits), [key(1)]);
    assert_eq!(hits[0].field, SearchField::Comments);
}

#[test]
fn items_are_found_by_their_number_whatever_the_case() {
    let dir = TempDir::new();
    let store = open(&dir.db());
    let mut ticket = titled(2, "A ticket");
    ticket.key = ItemKey::ticket("jira", "issues.example.com", "KAFKA-12");
    ticket.item_type = ItemType::Ticket;
    store
        .write(|w| {
            w.put_item(&titled(12, "A change"))?;
            w.put_item(&ticket)
        })
        .unwrap();
    let numbered = |number: &str| -> Vec<ItemKey> {
        store
            .read(|r| r.items_numbered(number))
            .unwrap()
            .into_iter()
            .map(|item| item.key)
            .collect()
    };
    assert_eq!(numbered("12"), [key(12)]);
    assert_eq!(
        numbered("kafka-12"),
        [ItemKey::ticket("jira", "issues.example.com", "KAFKA-12")]
    );
    assert_eq!(numbered("13"), []);
}

/// The index's queries search their indexes and sort nothing: a search is FTS5's own match, sorted
/// by FTS5 itself by rank (`ORDER BY rank LIMIT`: no temporary B-tree over the matches), each row
/// returned joined to its item by its id; a reference's candidates walk `items_number` in order;
/// the writer reaches its row by its rowid.
#[test]
fn the_index_queries_search_their_indexes_and_sort_nothing() {
    let dir = TempDir::new();
    drop(open(&dir.db()));
    let db = dir.db();
    let ranked = plan(&db, &crate::search::sql::RANKED);
    assert_eq!(ranked.len(), 2, "the match, then each row's item: {ranked:?}");
    // FTS5's plan: its index number holds FTS5_BI_ORDER_RANK (32), its string an `M` (a MATCH).
    let fts = &ranked[0];
    let (number, string) = fts
        .strip_prefix("SCAN item_search VIRTUAL TABLE INDEX ")
        .and_then(|index| index.split_once(':'))
        .unwrap_or_else(|| panic!("not FTS5's match: {fts}"));
    assert_ne!(number.parse::<i32>().unwrap() & 32, 0, "sorted by FTS5 by rank: {fts}");
    assert!(string.starts_with('M'), "a MATCH: {fts}");
    assert_eq!(ranked[1], "SEARCH items USING INTEGER PRIMARY KEY (rowid=?)");

    assert_uses(&db, &crate::search::sql::NUMBERED, "items_number");
    assert_uses(&db, crate::search::sql::ITEM_ID, "sqlite_autoindex_items_1");
    assert!(
        plan(&db, crate::search::sql::UPDATE_DEEP)
            .contains(&"SEARCH items USING COVERING INDEX sqlite_autoindex_items_1 (key=?)".to_owned()),
        "the item's id by its key"
    );
    // The hits' labels: each key of the list given (the hits, 40 at most) searched, in order.
    assert_eq!(
        plan(&db, crate::read::LABELS_OF),
        [
            "SEARCH item_labels USING INDEX sqlite_autoindex_item_labels_1 (key=?)",
            "LIST SUBQUERY 1",
            "SCAN json_each VIRTUAL TABLE INDEX 1:"
        ]
    );
    // The writer's row, by its rowid.
    for sql in [
        crate::search::sql::INDEXED_OWN,
        crate::search::sql::UPDATE_OWN,
        crate::search::sql::UPDATE_DEEP,
    ] {
        assert_eq!(
            plan(&db, sql)[0],
            "SCAN item_search VIRTUAL TABLE INDEX 0:=",
            "{sql} reads its row by its rowid"
        );
    }
}

/// However many items match, a search returns its limit, and what the items say of themselves
/// filling it, their descriptions and comments are not searched.
#[test]
fn a_search_returns_its_limit_however_many_items_match() {
    let dir = TempDir::new();
    let store = open(&dir.db());
    store
        .write(|w| {
            for number in 1..=200 {
                w.put_item(&titled(number, "Parser fails"))?;
                w.put_details(
                    &key(number),
                    &details("", &[comment("ada", "The parser again")]),
                    None,
                    Timestamp(100),
                    Timestamp(1),
                )?;
            }
            Ok(())
        })
        .unwrap();
    let hits = store.read(|r| r.search_text("parser", 20)).unwrap();
    assert_eq!(hits.len(), 20);
    assert!(
        hits.iter().all(|hit| hit.field == SearchField::Title),
        "the titles filled it"
    );
    assert_eq!(store.read(|r| r.search_text("again", 7)).unwrap().len(), 7, "deep too");
}

/// How long one search over 10 000 items with their descriptions and comments takes: a
/// measure, run on demand (`cargo test -p gargouille-store --release -- --ignored`), never in CI,
/// whose shared runners make any wall-clock bound flaky. What holds the speed in every run is
/// [`the_index_queries_search_their_indexes_and_sort_nothing`] and
/// [`a_search_returns_its_limit_however_many_items_match`]. The best of a few runs; every word in
/// every item, the worst case.
#[test]
#[ignore = "a measure, run on demand: wall-clock bounds are flaky on shared runners"]
fn one_search_over_ten_thousand_items_answers_within_a_frame() {
    const ITEMS: u64 = 10_000;
    let words = [
        "parser", "widget", "cache", "render", "network", "timeout", "crash", "layout", "theme", "token", "review",
        "branch", "commit", "release", "docs", "memory", "thread", "socket", "config", "import",
    ];
    let dir = TempDir::new();
    let store = open(&dir.db());
    store
        .write(|w| {
            for number in 1..=ITEMS {
                let word = |n: u64| words[usize::try_from((number * n) % 20).unwrap()];
                w.put_item(&titled(
                    number,
                    &format!("{} {} fails in {}", word(1), word(3), word(7)),
                ))?;
                let comments: Vec<Comment> = (0..5)
                    .map(|c| {
                        comment(
                            "ada",
                            &format!(
                                "Seen with {} and {} again, comment {c} of item {number}; the {} looks fine.",
                                word(11 + c),
                                word(13 + c),
                                word(17 + c)
                            ),
                        )
                    })
                    .collect();
                w.put_details(
                    &key(number),
                    &details(
                        &format!("When the {} meets the {}, the {} breaks.", word(5), word(9), word(19)),
                        &comments,
                    ),
                    None,
                    Timestamp(100),
                    Timestamp(1),
                )?;
            }
            Ok(())
        })
        .unwrap();

    for text in [
        "parser",
        "mem",
        "crash layout",
        "socket timeout config",
        "item 9999",
        "looks",
        "lo",
    ] {
        let mut best = Duration::MAX;
        for _ in 0..5 {
            let start = Instant::now();
            let hits = search(&store, text);
            best = best.min(start.elapsed());
            assert!(!hits.is_empty(), "{text:?} finds something");
        }
        eprintln!("{text:?}: {best:?}");
        assert!(best < Duration::from_millis(16), "{text:?} took {best:?}");
    }
}

#[test]
fn the_items_opened_lately_come_the_latest_first_change_nothing_and_outlive_a_restart() {
    let dir = TempDir::new();
    let keys_read = |store: &Store, limit: usize| -> Vec<ItemKey> {
        store
            .read(|r| r.items_opened_lately(limit))
            .unwrap()
            .into_iter()
            .map(|item| item.key)
            .collect()
    };
    {
        let store = open(&dir.db());
        store
            .write(|w| (1..=4).try_for_each(|number| w.put_item(&titled(number, "An item"))))
            .unwrap();
        assert!(keys_read(&store, 10).is_empty(), "none read yet");
        store.write(|w| w.mark_opened(&key(2), Timestamp(10))).unwrap();
        store.write(|w| w.mark_opened(&key(3), Timestamp(20))).unwrap();
        store.write(|w| w.mark_opened(&key(1), Timestamp(30))).unwrap();
        // Read again: it comes first, once.
        store.write(|w| w.mark_opened(&key(2), Timestamp(40))).unwrap();
        // Read, but not stored (a cache wiped): left out.
        store.write(|w| w.mark_opened(&key(9), Timestamp(50))).unwrap();
        assert_eq!(keys_read(&store, 10), [key(2), key(1), key(3)]);
        assert_eq!(keys_read(&store, 2), [key(2), key(1)], "the latest only");
        assert!(
            store
                .read(|r| r.changes_since(gargouille_model::Revision(0)))
                .unwrap()
                .iter()
                .all(|(_, change)| change.entity != crate::Entity::ItemState),
            "an item opened changes nothing a list shows: no round is woken"
        );
    }
    let store = open(&dir.db());
    assert_eq!(keys_read(&store, 10), [key(2), key(1), key(3)], "kept across a restart");
    // Opened within the same millisecond: still in the order they were opened.
    store.write(|w| w.mark_opened(&key(3), Timestamp(60))).unwrap();
    store.write(|w| w.mark_opened(&key(4), Timestamp(60))).unwrap();
    assert_eq!(keys_read(&store, 3), [key(4), key(3), key(2)], "the last opened first");
}
