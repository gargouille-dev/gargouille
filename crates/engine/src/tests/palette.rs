//! The command palette's search: references typed, links pasted, free text over the full-text
//! index of stored items, and a search at the source only when asked.

use std::sync::Arc;

use futures::executor::block_on;
use gargouille_model::{Comment, Discussion, Item, ItemKey, ItemType, LinkTarget, Reason, Section, Timestamp};
use gargouille_source::Error as SourceError;

use super::{Script, TempDir, changes_from_now, entry, key, poll, start_idle};
use crate::{AgentsConfig, Engine, PaletteMatch, PaletteResults, RoundQuery, SearchField};

fn titled(number: u64, title: &str) -> Item {
    Item {
        title: title.into(),
        ..entry(number, Reason::Other, Timestamp(100)).item
    }
}

fn store(engine: &Engine, items: &[Item]) {
    engine
        .shared
        .store
        .write(|w| items.iter().try_for_each(|item| w.put_item(item)))
        .unwrap();
}

fn search(engine: &Engine, text: &str) -> PaletteResults {
    block_on(engine.palette_search(text.into())).unwrap()
}

fn found(results: &PaletteResults) -> Vec<(ItemKey, PaletteMatch)> {
    results
        .items
        .iter()
        .map(|found| (found.item.key.clone(), found.found.clone()))
        .collect()
}

fn keys(results: &PaletteResults) -> Vec<ItemKey> {
    results.items.iter().map(|found| found.item.key.clone()).collect()
}

/// What each item was found by: its reference, its link, or the field the text matched in.
fn by(results: &PaletteResults) -> Vec<(ItemKey, Option<SearchField>)> {
    results
        .items
        .iter()
        .map(|found| {
            let field = match &found.found {
                PaletteMatch::Text { field, .. } => Some(*field),
                PaletteMatch::Reference | PaletteMatch::Link | PaletteMatch::Recent => None,
            };
            (found.item.key.clone(), field)
        })
        .collect()
}

fn ticket(id: &str, title: &str) -> Item {
    Item {
        key: ItemKey::ticket("fake", "example.com", id),
        item_type: ItemType::Ticket,
        ..titled(0, title)
    }
}

#[test]
fn a_typed_reference_comes_first_exactly() {
    let dir = TempDir::new();
    let script = Arc::new(Script::default());
    let engine = start_idle(&dir, &script);
    store(
        &engine,
        &[
            titled(12, "Cache is cold"),
            titled(120, "Mentions 12 in its title"),
            Item {
                key: ItemKey::change("fake", "example.com", "other/thing", 12),
                ..titled(12, "Another twelve")
            },
            ticket("KEY-12", "A ticket"),
        ],
    );

    let results = search(&engine, "acme/widget#12");
    assert_eq!(found(&results)[0], (key(12), PaletteMatch::Reference));
    assert_eq!(
        keys(&results).iter().filter(|found| **found == key(12)).count(),
        1,
        "listed once"
    );

    let results = search(&engine, "#12");
    let references: Vec<ItemKey> = found(&results)
        .into_iter()
        .filter(|(_, by)| *by == PaletteMatch::Reference)
        .map(|(key, _)| key)
        .collect();
    assert_eq!(references.len(), 2, "#12 of every repository, not #120: {references:?}");
    assert!(references.contains(&key(12)));

    assert_eq!(
        found(&search(&engine, "widget#12"))[0],
        (key(12), PaletteMatch::Reference)
    );
    assert_eq!(
        found(&search(&engine, "key-12"))[0],
        (
            ItemKey::ticket("fake", "example.com", "KEY-12"),
            PaletteMatch::Reference
        ),
        "whatever the case"
    );
    assert!(
        script.looked_up.lock().unwrap().is_empty(),
        "a reference typed never reads the source"
    );
}

#[test]
fn a_link_is_read_by_its_source_with_what_it_points_at() {
    let dir = TempDir::new();
    let engine = start_idle(&dir, &Arc::new(Script::default()));
    let url = "https://example.com/acme/widget/pull/9#comment-5";

    let link = engine.link(url).unwrap();

    assert_eq!(link.key, key(9));
    assert_eq!(link.target, Some(LinkTarget::Comment("5".into())));
    assert_eq!(link.url, url);
    assert_eq!(
        engine.link("https://example.com/acme/widget/pull/9").unwrap().target,
        None
    );
    assert_eq!(engine.link("https://elsewhere.example/acme/widget/pull/9"), None);
}

#[test]
fn an_items_source_alone_says_what_its_links_name() {
    let dir = TempDir::new();
    let engine = start_idle(&dir, &Arc::new(Script::default()));
    let unknown = ItemKey::change("another", "example.com", "acme/widget", 9);

    assert_eq!(engine.file_anchor(&key(9), "a.rs").as_deref(), Some("anchor of a.rs"));
    assert_eq!(engine.file_anchor(&unknown, "a.rs"), None);
    let link = engine.link("https://example.com/acme/widget/pull/9#comment-5").unwrap();
    assert!(engine.may_be_on_code(&link));
    let link = engine.link("https://example.com/acme/widget/pull/8#comment-5").unwrap();
    assert!(!engine.may_be_on_code(&link));
}

#[test]
fn a_pasted_link_opens_its_item_stored_or_not() {
    let dir = TempDir::new();
    let script = Arc::new(Script::default());
    script.found.lock().unwrap().push(titled(9, "Read from the source"));
    let engine = start_idle(&dir, &script);
    store(&engine, &[titled(1, "Stored already")]);

    let url = "https://example.com/acme/widget/pull/1#comment-3";
    let results = search(&engine, &format!("  {url} "));
    assert_eq!(found(&results), [(key(1), PaletteMatch::Link)]);
    assert_eq!(results.link, engine.link(url), "with what it points at");
    assert_eq!(results.link.unwrap().target, Some(LinkTarget::Comment("3".into())));
    assert!(
        script.looked_up.lock().unwrap().is_empty(),
        "stored: read from the store"
    );

    // Not stored: the search names it and reads nothing; opening it reads it.
    let results = search(&engine, "https://example.com/acme/widget/pull/9");
    assert_eq!(keys(&results), []);
    assert_eq!(results.link.map(|link| link.key), Some(key(9)), "named, to open");
    assert!(
        script.looked_up.lock().unwrap().is_empty(),
        "typing never reads the source"
    );
    let opened = block_on(engine.fetch_item(key(9))).unwrap().expect("read when chosen");
    assert_eq!(opened.title, "Read from the source");
    let results = search(&engine, "https://example.com/acme/widget/pull/9");
    assert_eq!(
        (found(&results), results.link.map(|link| link.key)),
        (vec![(key(9), PaletteMatch::Link)], Some(key(9)))
    );

    // No free text matched against a link's words.
    let results = search(&engine, "https://example.com/acme/widget/pull/404");
    assert_eq!(
        (keys(&results), results.link.map(|link| link.key)),
        (vec![], Some(key(404)))
    );
}

#[test]
fn free_text_is_ranked_through_the_index_with_where_it_matched() {
    let dir = TempDir::new();
    let script = Arc::new(Script::default());
    let engine = start_idle(&dir, &script);
    store(
        &engine,
        &[
            titled(1, "Docs typo"),
            titled(2, "Memory leak in the parser"),
            titled(3, "Unrelated"),
        ],
    );
    engine
        .shared
        .store
        .write(|w| {
            w.put_details(
                &key(1),
                &[
                    Section::Description("Found while chasing a memory leak.".into()),
                    Section::Discussion(Discussion {
                        comments: vec![Comment {
                            id: "c1".into(),
                            author: "ada".into(),
                            author_is_bot: false,
                            body: "Fixed by the leak sanitizer run on the nightly build.".into(),
                            at: Timestamp(5),
                            avatar: None,
                            review: None,
                            on_code: false,
                        }],
                        total: Some(1),
                    }),
                ],
                None,
                Timestamp(100),
                Timestamp(1),
            )
        })
        .unwrap();

    let results = search(&engine, "memory leak");
    assert_eq!(
        by(&results),
        [
            (key(2), Some(SearchField::Title)),
            (key(1), Some(SearchField::Description))
        ]
    );
    let PaletteMatch::Text { snippet, .. } = &results.items[0].found else {
        panic!("a text match")
    };
    let marked: Vec<&str> = snippet.marks.iter().map(|range| &snippet.text[range.clone()]).collect();
    assert_eq!(marked, ["Memory", "leak"]);

    // Deep: a word only one of its comments holds, with the comment around it.
    let results = search(&engine, "sanitizer");
    assert_eq!(by(&results), [(key(1), Some(SearchField::Comments))]);
    let PaletteMatch::Text { snippet, .. } = &results.items[0].found else {
        panic!("a text match")
    };
    assert!(snippet.text.contains("the leak sanitizer run"), "{snippet:?}");
    assert_eq!(&snippet.text[snippet.marks[0].clone()], "sanitizer");

    assert!(search(&engine, "   ").items.is_empty(), "nothing typed, nothing found");
    assert!(script.looked_up.lock().unwrap().is_empty() && script.searched.lock().unwrap().is_empty());
}

#[test]
fn a_round_reads_the_palette_with_the_rest_at_one_revision() {
    let dir = TempDir::new();
    let script = Arc::new(Script::default());
    let engine = start_idle(&dir, &script);
    store(&engine, &[titled(1, "Searchable")]);
    let round = block_on(engine.round(RoundQuery {
        palette: Some("searchable".into()),
        stored_items: vec![key(1)],
        ..RoundQuery::default()
    }))
    .unwrap();
    let palette = round.palette.expect("asked").unwrap();
    assert_eq!(palette.revision, round.revision);
    assert_eq!(keys(&palette), [key(1)]);
    assert_eq!(palette, search(&engine, "searchable"), "what palette_search answers");
}

#[test]
fn a_search_at_the_source_runs_only_when_asked_and_its_items_open_like_stored_ones() {
    let dir = TempDir::new();
    let script = Arc::new(Script::default());
    script
        .search_found
        .lock()
        .unwrap()
        .extend([titled(31, "Crash on start"), titled(32, "Crash on exit")]);
    let engine = start_idle(&dir, &script);

    assert!(search(&engine, "crash").items.is_empty(), "nothing stored yet");
    assert!(
        script.searched.lock().unwrap().is_empty(),
        "typing never searches the source"
    );

    let mut changes = changes_from_now(&engine);
    let items = block_on(engine.forge_search("fake".into(), "crash is:open".into())).unwrap();
    assert_eq!(
        items.iter().map(|item| item.key.clone()).collect::<Vec<_>>(),
        [key(31), key(32)]
    );
    assert_eq!(
        *script.searched.lock().unwrap(),
        ["crash is:open"],
        "in the source's own syntax"
    );
    block_on(changes.recv()).unwrap();
    let view = block_on(engine.item(key(31)))
        .unwrap()
        .expect("it opens like a stored item");
    assert_eq!(view.row.item.title, "Crash on start");
    let mut found = keys(&search(&engine, "crash"));
    found.sort();
    assert_eq!(found, [key(31), key(32)], "and the palette finds them now");

    // Nothing to search: the source is not asked.
    assert_eq!(block_on(engine.forge_search("fake".into(), "  ".into())).unwrap(), []);
    assert_eq!(script.searched.lock().unwrap().len(), 1);

    assert!(matches!(
        block_on(engine.forge_search("nowhere".into(), "crash".into())),
        Err(crate::Error::NotConnected(_))
    ));
}

#[test]
fn a_search_at_the_source_rate_limited_waits_for_its_quota() {
    let dir = TempDir::new();
    let script = Arc::new(Script::default());
    *script.lookup_error.lock().unwrap() = Some(SourceError::RateLimited {
        reset_at: Some(Timestamp(Timestamp::now().0 + 3_600_000)),
    });
    let engine = start_idle(&dir, &script);
    assert!(matches!(
        block_on(engine.forge_search("fake".into(), "crash".into())),
        Err(crate::Error::Source(SourceError::RateLimited { .. }))
    ));
    assert!(matches!(
        block_on(engine.forge_search("fake".into(), "crash".into())),
        Err(crate::Error::Source(SourceError::RateLimited { .. }))
    ));
    assert_eq!(
        script.searched.lock().unwrap().len(),
        1,
        "not asked again before its quota resets"
    );
}

/// The index follows what the feeds store: an item renamed is found by its new title only, and
/// after the cache is wiped (a new cache version) by what is read again.
#[test]
fn the_index_follows_an_update_and_a_cache_wipe() {
    let dir = TempDir::new();
    let script = Arc::new(Script::default());
    let renamed = |title: &str, updated_at: i64| {
        let mut entry = entry(1, Reason::Mention, Timestamp(updated_at));
        entry.item.title = title.into();
        entry
    };
    script.polls.lock().unwrap().extend([
        Ok(poll(vec![renamed("Alpha", 100)], "e1")),
        Ok(poll(vec![renamed("Beta", 200)], "e2")),
    ]);
    let engine = start_idle(&dir, &script);
    block_on(engine.sync_once()).unwrap();
    assert_eq!(keys(&search(&engine, "alpha")), [key(1)]);
    block_on(engine.sync_once()).unwrap();
    assert!(search(&engine, "alpha").items.is_empty(), "its old title is gone");
    assert_eq!(keys(&search(&engine, "beta")), [key(1)]);
    drop(engine);

    rusqlite::Connection::open(dir.0.join("gargouille.db"))
        .unwrap()
        .execute(
            "UPDATE meta SET value = ?1 WHERE name = 'cache_version'",
            [(gargouille_store::CACHE_VERSION - 1).to_string()],
        )
        .unwrap();
    script
        .polls
        .lock()
        .unwrap()
        .push_back(Ok(poll(vec![renamed("Beta", 200)], "e3")));
    let engine = super::start_with_agents(&dir, &script, AgentsConfig::default());
    assert!(search(&engine, "beta").items.is_empty(), "wiped with the cache");
    block_on(engine.sync_once()).unwrap();
    assert_eq!(keys(&search(&engine, "beta")), [key(1)], "read again, found again");
}

/// A search at a source has its own limit: spent, it passes by searches only, and an item's read
/// through the connection still goes; an item's read rate limited passes by item reads only.
#[test]
fn a_search_rate_limited_passes_by_searches_only() {
    let dir = TempDir::new();
    let script = Arc::new(Script::default());
    script.found.lock().unwrap().push(titled(9, "Read by its key"));
    let limit = || SourceError::RateLimited {
        reset_at: Some(Timestamp(Timestamp::now().0 + 3_600_000)),
    };
    *script.lookup_error.lock().unwrap() = Some(limit());
    let engine = start_idle(&dir, &script);
    assert!(block_on(engine.forge_search("fake".into(), "crash".into())).is_err());
    assert!(
        block_on(engine.fetch_item(key(9))).unwrap().is_some(),
        "an item is still read"
    );
    assert_eq!(*script.looked_up.lock().unwrap(), [key(9)]);

    *script.lookup_error.lock().unwrap() = Some(limit());
    assert_eq!(block_on(engine.fetch_item(key(8))).unwrap(), None, "item reads limited");
    let searched_before = script.searched.lock().unwrap().len();
    assert!(
        matches!(
            block_on(engine.forge_search("fake".into(), "crash".into())),
            Err(crate::Error::Source(SourceError::RateLimited { .. }))
        ),
        "searches still limited by their own"
    );
    assert_eq!(script.searched.lock().unwrap().len(), searched_before, "not asked");
    // The item reads' limit does not stop a search once its own limit is gone: a new engine.
    drop(engine);
    let dir = TempDir::new();
    let script = Arc::new(Script::default());
    *script.lookup_error.lock().unwrap() = Some(limit());
    let engine = start_idle(&dir, &script);
    assert_eq!(block_on(engine.fetch_item(key(8))).unwrap(), None);
    assert_eq!(
        block_on(engine.forge_search("fake".into(), "crash".into())).unwrap(),
        []
    );
    assert_eq!(*script.searched.lock().unwrap(), ["crash"], "a search still asked");
}

#[test]
fn a_link_the_user_opens_is_read_again_whatever_failed_before() {
    let dir = TempDir::new();
    let script = Arc::new(Script::default());
    *script.lookup_error.lock().unwrap() = Some(SourceError::Other("the forge is down".into()));
    let engine = start_idle(&dir, &script);

    assert!(block_on(engine.read_item(key(9))).is_err(), "the read failed");
    script.found.lock().unwrap().push(titled(9, "Read from the source"));
    assert_eq!(
        block_on(engine.fetch_item(key(9))).unwrap(),
        None,
        "what a text names is not asked again so soon"
    );
    assert_eq!(script.looked_up.lock().unwrap().len(), 1);
    let opened = block_on(engine.read_item(key(9)))
        .unwrap()
        .expect("asked by the user: read again");
    assert_eq!(opened.title, "Read from the source");
    assert_eq!(*script.looked_up.lock().unwrap(), [key(9), key(9)]);
}

#[test]
fn a_link_opened_twice_at_once_is_read_for_both() {
    let dir = TempDir::new();
    let script = Arc::new(Script::default());
    script.found.lock().unwrap().push(titled(9, "Read from the source"));
    let engine = start_idle(&dir, &script);

    let (first, second) = block_on(futures::future::join(
        engine.read_item(key(9)),
        engine.read_item(key(9)),
    ));
    assert_eq!(first.unwrap().map(|item| item.key), Some(key(9)));
    assert_eq!(
        second.unwrap().map(|item| item.key),
        Some(key(9)),
        "the second waits for the first"
    );
}

#[test]
fn nothing_typed_lists_the_items_opened_lately_the_latest_first_across_restarts() {
    let dir = TempDir::new();
    let script = Arc::new(Script::default());
    {
        let engine = start_idle(&dir, &script);
        store(&engine, &[titled(1, "First"), titled(2, "Second"), titled(3, "Third")]);
        assert!(search(&engine, "").items.is_empty(), "nothing opened yet");
        for number in [2, 1, 3, 1] {
            block_on(engine.item_opened(key(number))).unwrap();
        }
        let results = search(&engine, "");
        assert_eq!(
            found(&results),
            [
                (key(1), PaletteMatch::Recent),
                (key(3), PaletteMatch::Recent),
                (key(2), PaletteMatch::Recent)
            ],
            "the latest first, each once"
        );
        assert_eq!(
            found(&search(&engine, "  ")),
            found(&results),
            "blanks are nothing typed"
        );
    }
    let engine = start_idle(&dir, &script);
    assert_eq!(
        keys(&search(&engine, "")),
        [key(1), key(3), key(2)],
        "kept across a restart"
    );
}

#[test]
fn the_items_opened_lately_are_a_short_list() {
    let dir = TempDir::new();
    let script = Arc::new(Script::default());
    let engine = start_idle(&dir, &script);
    let items: Vec<Item> = (1..=10).map(|number| titled(number, "An item")).collect();
    store(&engine, &items);
    for number in 1..=10 {
        block_on(engine.item_opened(key(number))).unwrap();
    }
    let listed = keys(&search(&engine, ""));
    assert_eq!(listed.len(), crate::PALETTE_RECENT);
    assert_eq!(listed[0], key(10), "the latest first");
}

// ----- people to mention (what follows an `@` in a comment) -----

fn person(handle: &str) -> gargouille_source::Person {
    gargouille_source::Person {
        handle: handle.into(),
        shown: Some(handle.into()),
        mention: format!("@{handle}"),
        name: None,
        avatar: None,
    }
}

#[test]
fn people_to_mention_are_searched_at_the_items_source_only_when_asked() {
    let dir = TempDir::new();
    let script = Arc::new(Script::default());
    script
        .people_found
        .lock()
        .unwrap()
        .extend([person("grace"), person("grant")]);
    let engine = start_idle(&dir, &script);

    let found = block_on(engine.people(key(1), " gr ".into())).unwrap();
    assert_eq!(found, [person("grace"), person("grant")]);
    assert_eq!(
        *script.people_asked.lock().unwrap(),
        [(key(1), "gr".to_owned())],
        "through the item's connection, the text trimmed"
    );

    // Nothing to search: the source is not asked.
    assert_eq!(block_on(engine.people(key(1), "  ".into())).unwrap(), []);
    assert_eq!(script.people_asked.lock().unwrap().len(), 1);

    // No connection reads the item's host.
    let elsewhere = ItemKey::change("fake", "elsewhere.example", "acme/widget", 1);
    assert!(matches!(
        block_on(engine.people(elsewhere, "gr".into())),
        Err(crate::Error::NotConnected(_))
    ));
    assert_eq!(script.people_asked.lock().unwrap().len(), 1);
}

/// A people search has its own limit: met, people searches wait for it to reset, while searches
/// at the source and item reads still go; a search's limit met does not refuse people searches.
#[test]
fn a_people_search_has_its_own_limit() {
    let dir = TempDir::new();
    let script = Arc::new(Script::default());
    script.found.lock().unwrap().push(titled(9, "Read by its key"));
    let limit = || SourceError::RateLimited {
        reset_at: Some(Timestamp(Timestamp::now().0 + 3_600_000)),
    };
    *script.people_error.lock().unwrap() = Some(limit());
    let engine = start_idle(&dir, &script);
    for _ in 0..2 {
        assert!(matches!(
            block_on(engine.people(key(1), "gr".into())),
            Err(crate::Error::Source(SourceError::RateLimited { .. }))
        ));
    }
    assert_eq!(
        script.people_asked.lock().unwrap().len(),
        1,
        "not asked again before its quota resets"
    );
    assert!(block_on(engine.forge_search("fake".into(), "crash".into())).is_ok());
    assert_eq!(script.searched.lock().unwrap().len(), 1, "a search still goes");
    assert!(
        block_on(engine.fetch_item(key(9))).unwrap().is_some(),
        "an item is still read"
    );

    // The other way: a search's limit met leaves people searches be.
    let dir = TempDir::new();
    let script = Arc::new(Script::default());
    *script.lookup_error.lock().unwrap() = Some(limit());
    let engine = start_idle(&dir, &script);
    assert!(block_on(engine.forge_search("fake".into(), "crash".into())).is_err());
    assert!(block_on(engine.people(key(1), "gr".into())).is_ok());
    assert_eq!(script.people_asked.lock().unwrap().len(), 1);
}

/// Waits (5 s at most) until the source was asked `count` people searches.
fn people_asked(script: &Script, count: usize) {
    for _ in 0..500 {
        if script.people_asked.lock().unwrap().len() >= count {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("the source was not asked {count} people searches");
}

/// Asked as the user types: one at a time per connection, apart from item reads; a search nobody
/// waits for any more (its handle dropped) stops, and one still waiting its turn never asks.
#[test]
fn a_people_search_given_up_stops_and_never_holds_up_an_item() {
    let dir = TempDir::new();
    let script = Arc::new(Script::default());
    script.found.lock().unwrap().push(titled(9, "Read by its key"));
    script.people_found.lock().unwrap().push(person("grace"));
    let (_open, gate) = futures::channel::oneshot::channel::<()>();
    *script.people_gate.lock().unwrap() = Some(gate);
    let engine = start_idle(&dir, &script);

    let typed = engine.people(key(1), "gr".into());
    people_asked(&script, 1);
    // Held at the source: an item is still read, and the next text waits its turn.
    assert!(
        block_on(engine.fetch_item(key(9))).unwrap().is_some(),
        "an item is read while a people search is held"
    );
    let next = engine.people(key(1), "gre".into());
    std::thread::sleep(std::time::Duration::from_millis(50));
    drop(next);
    drop(typed);

    assert_eq!(
        block_on(engine.people(key(1), "grac".into())).unwrap(),
        [person("grace")],
        "the next one is answered"
    );
    let asked: Vec<String> = script
        .people_asked
        .lock()
        .unwrap()
        .iter()
        .map(|(_, text)| text.clone())
        .collect();
    assert_eq!(asked, ["gr", "grac"], "the one given up in its turn never asked");
}

/// Someone the discussion names is mentioned as their item's kind says; an item of no known kind
/// has no one to mention.
#[test]
fn a_login_of_a_discussion_is_mentioned_as_its_kind_says() {
    let dir = TempDir::new();
    let engine = start_idle(&dir, &Arc::new(Script::default()));
    let person = engine.known_person(&key(1), "grace");
    assert_eq!(person.map(|person| person.mention), Some("@grace".to_owned()));
    let elsewhere = ItemKey::change("nowhere", "example.com", "acme/widget", 1);
    assert_eq!(engine.known_person(&elsewhere, "grace"), None);
}
