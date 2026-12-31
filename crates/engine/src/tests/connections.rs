//! The connections changed while the engine runs (#1073): what is added is read, what is removed is
//! not any more, what changed connects again, and the rest goes on; whatever is being read.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::channel::oneshot;
use futures::executor::block_on;
use futures::future::BoxFuture;
use gargouille_model::{Check, CheckStatus, FeedEntry, ItemKey, Reason, Section, Timestamp};
use gargouille_sandbox::fake::FakeProvider;
use gargouille_sandbox::{Forge, ForgeKind, SandboxProvider as _, SandboxSpec, Secret};
use gargouille_source::{Error as SourceError, Poll, Scopes};

use super::{
    Script, Staged, TempDir, entry, eventually, inbox, key, last_poll, launched, poll, polled_after, scripted_options,
};
use crate::{Changed, Engine, EngineOptions, Error, InboxQuery, SourcesConfig, TokenStore, ViewId};

/// Connections and their feeds: `(id, host, feeds)`, a feed `(id, kind)`.
type Declared<'a> = &'a [(&'a str, &'a str, &'a [(&'a str, &'a str)])];

const FAKE: (&str, &str, &[(&str, &str)]) = ("fake", "example.com", &[("inbox", "notifications")]);
const OTHER: (&str, &str, &[(&str, &str)]) = ("other", "other.example.com", &[("other-inbox", "notifications")]);

fn sources(declared: Declared<'_>) -> SourcesConfig {
    let mut text = "version = 1\n".to_owned();
    for (id, host, feeds) in declared {
        let _ = writeln!(
            text,
            "[[connection]]\nid = \"{id}\"\nkind = \"fake\"\nurl = \"https://{host}\""
        );
        for (feed, kind) in *feeds {
            let _ = writeln!(
                text,
                "[[feed]]\nid = \"{feed}\"\nconnection = \"{id}\"\nkind = \"{kind}\""
            );
        }
    }
    SourcesConfig::parse(&text).unwrap()
}

/// A keychain written to while the engine runs.
#[derive(Default)]
struct Keychain(Mutex<HashMap<String, String>>);

impl Keychain {
    fn with(account: &str, token: &str) -> Arc<Self> {
        let keychain = Arc::new(Self::default());
        keychain.write(account, token);
        keychain
    }

    fn write(&self, account: &str, token: &str) {
        self.0.lock().unwrap().insert(account.to_owned(), token.to_owned());
    }
}

impl TokenStore for Keychain {
    fn get<'a>(&'a self, account: &'a str) -> BoxFuture<'a, crate::Result<Option<String>>> {
        let token = self.0.lock().unwrap().get(account).cloned();
        Box::pin(async move { Ok(token) })
    }
}

/// An engine on `declared`, its tokens in `keychain`, its feeds read in the background.
fn start_on(dir: &TempDir, script: &Arc<Script>, declared: Declared<'_>, keychain: Arc<Keychain>) -> Engine {
    let engine = Engine::start(EngineOptions {
        sources: sources(declared),
        tokens: keychain,
        ..scripted_options(dir, script)
    })
    .unwrap();
    engine.sync_in_background();
    launched(&engine);
    engine
}

fn start(dir: &TempDir, script: &Arc<Script>, declared: Declared<'_>) -> Engine {
    start_on(dir, script, declared, Keychain::with("fake", "first"))
}

fn give(engine: &Engine, declared: Declared<'_>) {
    block_on(engine.set_sources(sources(declared))).unwrap();
}

/// What `feed`'s next read answers.
fn answer(script: &Script, feed: &str, answer: Result<Poll, SourceError>) {
    let mut feeds = script.by_feed.lock().unwrap();
    feeds.entry(feed.to_owned()).or_default().push_back(answer);
}

/// Item `number`, needing the user, read through connection `connection`.
fn item_of(connection: &str, number: u64) -> FeedEntry {
    let mut entry = entry(number, Reason::ReviewRequested, Timestamp(100));
    entry.item.connection = connection.to_owned();
    entry
}

fn listed(engine: &Engine) -> Vec<ItemKey> {
    let mut keys: Vec<ItemKey> = inbox(engine, InboxQuery::default())
        .into_iter()
        .map(|row| row.item.key)
        .collect();
    keys.sort();
    keys
}

fn stored(engine: &Engine, number: u64) -> bool {
    let item = engine.shared.store.read(|r| r.item(&key(number))).unwrap();
    item.is_some()
}

fn polls(engine: &Engine, feed: &str) -> u64 {
    engine.status().borrow().feeds.get(feed).map_or(0, |feed| feed.polls)
}

/// The next read of any feed lists `listed`, waits for what is given back, then lists `read` too.
fn stage(script: &Script, listed: Vec<FeedEntry>, read: Vec<FeedEntry>) -> oneshot::Sender<()> {
    let (go_on, gate) = oneshot::channel();
    *script.staged.lock().unwrap() = Some(Staged {
        listed,
        gate,
        outcome: Ok(poll(read.clone(), "staged")),
        read,
    });
    go_on
}

#[test]
fn a_connection_added_is_read_and_the_others_are_not_read_again() {
    let dir = TempDir::new();
    let script = Arc::new(Script::default());
    answer(&script, "inbox", Ok(poll(vec![item_of("fake", 1)], "e1")));
    answer(&script, "other-inbox", Ok(poll(vec![item_of("other", 2)], "e1")));
    let engine = start(&dir, &script, &[FAKE]);
    polled_after(&engine, 0);
    let before = last_poll(&engine);

    give(&engine, &[FAKE, OTHER]);

    assert_eq!(engine.connections().len(), 2);
    assert!(engine.status().borrow().connections["other"].connected);
    eventually(|| listed(&engine) == [key(1), key(2)]);
    assert_eq!(last_poll(&engine), before, "the one there already: not read again");
}

#[test]
fn a_connection_removed_leaves_the_lists_and_its_items_stay_to_be_opened() {
    let dir = TempDir::new();
    let script = Arc::new(Script::default());
    answer(&script, "inbox", Ok(poll(vec![item_of("fake", 1)], "e1")));
    answer(&script, "other-inbox", Ok(poll(vec![item_of("other", 2)], "e1")));
    let engine = start(&dir, &script, &[FAKE, OTHER]);
    eventually(|| listed(&engine) == [key(1), key(2)]);
    let mut changes = engine.changes();

    give(&engine, &[FAKE]);

    assert_eq!(listed(&engine), [key(1)]);
    let status = engine.status().borrow().clone();
    assert_eq!(status.connections.keys().collect::<Vec<_>>(), ["fake"]);
    assert!(!status.feeds.contains_key("other-inbox"));
    let told = std::iter::from_fn(|| changes.try_recv().ok())
        .flat_map(|commit| commit.changes)
        .any(|change| change.entity == Changed::Connections);
    assert!(told, "the lists are to be read again");

    // As after a start without it: stored, shown when opened, with nothing to do on it.
    let view = block_on(engine.item(key(2))).unwrap().expect("still stored");
    assert_eq!(view.actions, []);
    let refused = block_on(engine.refresh_details(key(2)));
    assert!(matches!(refused, Err(Error::NotConnected(_))));
    // Asked to read everything: not that one.
    let before = last_poll(&engine);
    engine.sync_now();
    polled_after(&engine, before);
    assert!(!engine.status().borrow().feeds.contains_key("other-inbox"));
}

#[test]
fn a_connection_changed_connects_again_alone() {
    let dir = TempDir::new();
    let script = Arc::new(Script::default());
    let engine = start(&dir, &script, &[FAKE, OTHER]);
    eventually(|| polls(&engine, "inbox") == 1 && polls(&engine, "other-inbox") == 1);
    let connection = |id: &str| Arc::clone(engine.shared.connections.now().connection(id).unwrap());
    let (fake, other) = (connection("fake"), connection("other"));

    give(&engine, &[FAKE, ("other", "elsewhere.example.com", OTHER.2)]);

    assert!(Arc::ptr_eq(&fake, &connection("fake")));
    assert!(!Arc::ptr_eq(&other, &connection("other")));
    assert_eq!(engine.connections()[1].url, "https://elsewhere.example.com");
    assert_eq!(polls(&engine, "inbox"), 1, "it goes on as it was");
    // Read when due, as after a start: its last read was fine.
    let next = || {
        let status = engine.status().borrow().clone();
        status.feeds.get("other-inbox").and_then(|feed| feed.next_poll_at)
    };
    eventually(|| next().is_some_and(|at| at.0 > Timestamp::now().0 + 3_000_000));
    assert_eq!(polls(&engine, "other-inbox"), 0);
}

#[test]
fn a_token_changed_is_the_one_used_from_then_on() {
    let dir = TempDir::new();
    let script = Arc::new(Script::default());
    let keychain = Keychain::with("fake", "first");
    let engine = start_on(&dir, &script, &[FAKE, OTHER], Arc::clone(&keychain));
    eventually(|| polls(&engine, "inbox") == 1 && polls(&engine, "other-inbox") == 1);
    let signed = || {
        let check = block_on(engine.account("fake".into())).unwrap();
        check.read.scopes == Scopes::Listed(vec!["second".into()])
    };
    assert!(!signed());

    keychain.write("fake", "second");
    assert!(!signed(), "read once, when connecting");
    block_on(engine.token_changed("fake".into())).unwrap();
    assert!(signed());
    assert_eq!(polls(&engine, "other-inbox"), 1, "the other goes on as it was");

    // Nothing to connect again: nothing happens.
    block_on(engine.token_changed("nowhere".into())).unwrap();
}

/// Each by its account: the token to write is the one to read until there is one.
#[test]
fn a_token_changed_or_removed_is_so_for_the_sandboxes_that_use_it() {
    let dir = TempDir::new();
    let provider = FakeProvider::default();
    let keychain = Keychain::with("fake", "first");
    let engine = Engine::start(EngineOptions {
        sources: sources(&[FAKE]),
        tokens: Arc::clone(&keychain) as Arc<dyn TokenStore>,
        host: Arc::new(provider.clone()),
        ..scripted_options(&dir, &Arc::default())
    })
    .unwrap();
    let using = |name: &str| {
        let forge = Forge {
            kind: ForgeKind::GitHub,
            git: "https://example.com".to_owned(),
            api: "https://example.com/api/v3".to_owned(),
            repositories: Vec::new(),
            graphql: false,
            token: Secret {
                name: name.to_owned(),
                value: "first".to_owned(),
            },
        };
        let spec = SandboxSpec {
            forges: vec![forge],
            ..SandboxSpec::default()
        };
        block_on(provider.create(&spec)).unwrap().id().clone()
    };
    let names = ["fake", "fake:write", "other"];
    let sandboxes = names.map(using);
    let kept = || {
        let kept = sandboxes.iter().zip(names).map(|(id, name)| provider.secret(id, name));
        kept.collect::<Vec<_>>()
    };
    let is = |tokens: [Option<&str>; 3]| kept() == tokens.map(|token| token.map(str::to_owned));

    keychain.write("fake", "second");
    block_on(engine.token_changed("fake".into())).unwrap();
    assert!(is([Some("second"), Some("second"), Some("first")]));

    keychain.write("fake:write", "third");
    block_on(engine.token_changed("fake".into())).unwrap();
    assert!(is([Some("second"), Some("third"), Some("first")]));

    keychain.0.lock().unwrap().clear();
    block_on(engine.token_changed("fake".into())).unwrap();
    assert!(is([None, None, Some("first")]));
}

/// A feed whose reads fail waits longer and longer: corrected, it is not left waiting.
#[test]
fn a_feed_that_failed_is_read_at_once_when_its_token_is_corrected() {
    let dir = TempDir::new();
    let script = Arc::new(Script::default());
    answer(&script, "inbox", Err(SourceError::Unauthorized("expired".into())));
    answer(&script, "inbox", Ok(poll(vec![item_of("fake", 1)], "e1")));
    let engine = start(&dir, &script, &[FAKE]);
    let failing = |engine: &Engine| {
        let status = engine.status().borrow().clone();
        status.connections.get("fake").is_some_and(|it| it.error.is_some())
    };
    eventually(|| failing(&engine));

    block_on(engine.token_changed("fake".into())).unwrap();

    eventually(|| listed(&engine) == [key(1)]);
    polled_after(&engine, 0);
    assert!(!failing(&engine));
}

/// Removed or changed while it is read: what was stored of it before stays, and nothing is after.
#[test]
fn a_read_in_flight_ends_with_its_connection() {
    for changed in [false, true] {
        let dir = TempDir::new();
        let script = Arc::new(Script::default());
        let go_on = stage(&script, vec![item_of("fake", 1)], vec![item_of("fake", 2)]);
        let engine = start(&dir, &script, &[FAKE]);
        eventually(|| stored(&engine, 1));
        let mut changes = engine.changes();

        if changed {
            block_on(engine.token_changed("fake".into())).unwrap();
        } else {
            give(&engine, &[]);
            assert!(engine.status().borrow().feeds.is_empty());
        }

        assert!(go_on.is_canceled(), "its read was dropped");
        if changed {
            // Not read whole: read again at once.
            polled_after(&engine, 0);
        } else {
            while let Ok(commit) = changes.try_recv() {
                assert!(commit.changes.iter().all(|change| change.entity != Changed::Item));
            }
        }
        assert!(!stored(&engine, 2));
    }
}

/// The same, once the source answered and before it is stored.
#[test]
fn a_read_about_to_be_stored_ends_with_its_connection() {
    let dir = TempDir::new();
    let script = Arc::new(Script::default());
    answer(&script, "other-inbox", Ok(poll(vec![item_of("other", 2)], "e1")));
    let engine = start(&dir, &script, &[FAKE]);
    polled_after(&engine, 0);
    let (there, reached) = oneshot::channel();
    let (go_on, held) = oneshot::channel();
    *engine.shared.hold_store_poll.lock().unwrap() = Some((there, held));
    give(&engine, &[FAKE, OTHER]);
    block_on(reached).unwrap();

    give(&engine, &[FAKE]);

    assert!(go_on.is_canceled());
    assert!(!stored(&engine, 2));
    let cursor = engine.shared.store.read(|r| r.feed_cursor("other-inbox")).unwrap();
    assert!(cursor.is_none());
}

#[test]
fn a_read_in_flight_goes_on_when_another_connection_changes() {
    let dir = TempDir::new();
    let script = Arc::new(Script::default());
    let go_on = stage(&script, vec![item_of("fake", 1)], vec![item_of("fake", 2)]);
    let engine = start(&dir, &script, &[FAKE]);
    eventually(|| stored(&engine, 1));

    give(&engine, &[FAKE, OTHER]);
    give(&engine, &[FAKE]);
    assert_eq!(last_poll(&engine), 0, "still being read");
    go_on.send(()).unwrap();

    polled_after(&engine, 0);
    assert!(stored(&engine, 2));
}

#[test]
fn of_two_changes_in_a_row_the_last_one_stays() {
    let dir = TempDir::new();
    let script = Arc::new(Script::default());
    let engine = start(&dir, &script, &[FAKE]);
    polled_after(&engine, 0);

    let (added, removed) = (sources(&[FAKE, OTHER]), sources(&[OTHER]));
    let (first, last) = (engine.set_sources(added), engine.set_sources(removed));
    block_on(first).unwrap();
    let ids = |engine: &Engine| -> Vec<String> { engine.connections().into_iter().map(|it| it.id).collect() };
    assert_eq!(ids(&engine), ["other"], "both were given before the first was made");
    block_on(last).unwrap();
    assert_eq!(ids(&engine), ["other"]);
    eventually(|| polls(&engine, "other-inbox") == 1);
    assert_eq!(engine.status().borrow().feeds.len(), 1);
}

#[test]
fn sources_that_do_not_hold_together_are_refused_and_nothing_changes() {
    let dir = TempDir::new();
    let engine = start(&dir, &Arc::new(Script::default()), &[FAKE]);
    let mut orphan = sources(&[OTHER]);
    orphan.connections.clear();
    let refused = block_on(engine.set_sources(orphan));
    assert!(matches!(refused, Err(Error::Config(_))));
    assert_eq!(engine.connections()[0].id, "fake");
}

#[test]
fn a_connection_that_cannot_connect_stops_no_other() {
    let dir = TempDir::new();
    let script = Arc::new(Script::default());
    script.refused.lock().unwrap().push("other".into());
    answer(&script, "inbox", Ok(poll(vec![item_of("fake", 1)], "e1")));
    let engine = start(&dir, &script, &[]);

    give(&engine, &[OTHER, FAKE]);

    let status = engine.status().borrow().clone();
    assert!(!status.connections["other"].connected && status.connections["other"].error.is_some());
    eventually(|| listed(&engine) == [key(1)]);
}

/// Its feeds are the views' and the inbox's: shown from then on, and no longer once removed.
#[test]
fn a_feed_comes_and_goes_without_connecting_again() {
    const WITH_SEARCH: (&str, &str, &[(&str, &str)]) =
        ("fake", "example.com", &[("inbox", "notifications"), ("mine", "search")]);
    let dir = TempDir::new();
    let script = Arc::new(Script::default());
    answer(&script, "mine", Ok(poll(vec![item_of("fake", 3)], "e1")));
    let engine = start(&dir, &script, &[FAKE]);
    polled_after(&engine, 0);
    let connection = Arc::clone(engine.shared.connections.now().connection("fake").unwrap());
    let view = ViewId::List("mine".into());
    let shown = |engine: &Engine| block_on(engine.views()).unwrap().iter().any(|it| it.id == view);

    give(&engine, &[WITH_SEARCH]);
    assert!(shown(&engine));
    eventually(|| block_on(engine.view(view.clone())).unwrap().len() == 1);
    give(&engine, &[FAKE]);
    assert!(!shown(&engine));

    assert!(Arc::ptr_eq(
        &connection,
        engine.shared.connections.now().connection("fake").unwrap()
    ));
    assert_eq!(last_poll(&engine), 1);
}

/// A key no connection could read is not asked again for a while: another connection may read it.
#[test]
fn an_item_no_connection_had_is_asked_of_the_one_added() {
    let dir = TempDir::new();
    let script = Arc::new(Script::default());
    *script.found.lock().unwrap() = vec![item_of("fake", 9).item];
    let engine = start(&dir, &script, &[]);
    assert!(block_on(engine.fetch_item(key(9))).unwrap().is_none());

    give(&engine, &[FAKE]);

    assert!(block_on(engine.fetch_item(key(9))).unwrap().is_some());
}

/// Who the user is goes with the token: another's is asked again.
#[test]
fn who_the_user_is_is_forgotten_with_the_connection() {
    let dir = TempDir::new();
    let engine = start(&dir, &Arc::new(Script::default()), &[FAKE]);
    block_on(engine.account("fake".into())).unwrap();
    let before = Arc::clone(engine.shared.connections.now().connection("fake").unwrap());
    assert!(before.login().is_some());

    block_on(engine.token_changed("fake".into())).unwrap();

    let now = Arc::clone(engine.shared.connections.now().connection("fake").unwrap());
    assert!(!Arc::ptr_eq(&before, &now));
    // One learned late through the one that ended says nothing of the other.
    before.learn("someone-else");
    assert_ne!(now.login(), before.login());
}

/// An item shown stops being watched when its token is refused: corrected, it is watched again.
#[test]
fn an_item_shown_is_watched_again_once_its_connection_is() {
    let dir = TempDir::new();
    let script = Arc::new(Script::default());
    *script.live_every.lock().unwrap() = Some(Duration::from_millis(10));
    *script.details_always.lock().unwrap() = Some(vec![Section::Checks(vec![running("test")])]);
    answer(&script, "inbox", Ok(poll(vec![item_of("fake", 1)], "e1")));
    let engine = start(&dir, &script, &[FAKE]);
    eventually(|| stored(&engine, 1));
    block_on(engine.refresh_details(key(1))).unwrap();
    let refused = Err(SourceError::Unauthorized("expired".into()));
    script.live_checks.lock().unwrap().push_back(refused);
    let _shown = engine.watch_details(key(1));
    eventually(|| script.live_read.lock().unwrap().len() == 1);
    let reads = script.live_read.lock().unwrap().len();

    block_on(engine.token_changed("fake".into())).unwrap();

    eventually(|| script.live_read.lock().unwrap().len() > reads + 1);
}

/// What looks wrong follows the file.
#[test]
fn the_warnings_are_those_of_the_sources_given_last() {
    let dir = TempDir::new();
    let engine = start(&dir, &Arc::new(Script::default()), &[FAKE]);
    assert_eq!(engine.config_warnings(), Vec::<String>::new());
    let mut odd = sources(&[FAKE]);
    odd.connections[0].options.insert("colour".into(), true.into());
    block_on(engine.set_sources(odd)).unwrap();
    assert_eq!(engine.config_warnings().len(), 1);
    give(&engine, &[FAKE]);
    assert_eq!(engine.config_warnings(), Vec::<String>::new());
}

/// Holds the store's writes from now on, until what is given back is dropped.
fn hold_writes(engine: &Engine) -> std::sync::mpsc::Sender<()> {
    let (release, released) = std::sync::mpsc::channel::<()>();
    let (there, held) = std::sync::mpsc::channel();
    let store = Arc::clone(&engine.shared.store);
    std::thread::spawn(move || {
        store.write(|_| {
            there.send(()).unwrap();
            // Until the sender is dropped.
            let _ = released.recv();
            Ok(())
        })
    });
    held.recv().unwrap();
    release
}

/// What a connection reads in the background and is storing as it ends: the change waits for it, and
/// it is told.
#[test]
fn a_change_waits_for_what_the_connection_is_storing() {
    type Reads = fn(&Engine) -> Option<crate::DetailsWatch>;
    let details: Reads = |engine| {
        drop(engine.spawn(|shared| {
            Box::pin(async move {
                crate::details::round(&shared, std::time::Instant::now()).await;
                Ok(())
            })
        }));
        None
    };
    let item: Reads = |engine| {
        drop(engine.refresh_items(vec![key(1)]));
        None
    };
    let live: Reads = |engine| Some(engine.watch_details(key(1)));
    for (what, reads) in [("details", details), ("an item", item), ("its checks", live)] {
        let dir = TempDir::new();
        let script = Arc::new(Script::default());
        answer(&script, "inbox", Ok(poll(vec![item_of("fake", 1)], "e1")));
        let engine = start(&dir, &script, &[FAKE]);
        eventually(|| stored(&engine, 1));
        *script.details_always.lock().unwrap() = Some(vec![Section::Checks(vec![running("before")])]);
        if what == "its checks" {
            block_on(engine.refresh_details(key(1))).unwrap();
        }
        polled_after(&engine, 0);
        *script.in_background.lock().unwrap() = what == "details";
        *script.live_every.lock().unwrap() = (what == "its checks").then_some(Duration::from_secs(60));
        script
            .live_checks
            .lock()
            .unwrap()
            .push_back(Ok(gargouille_source::Fetched::Fresh {
                value: vec![running("after")],
                validator: None,
            }));
        let mut renamed = item_of("fake", 1).item;
        renamed.title = "Renamed".into();
        script
            .items
            .lock()
            .unwrap()
            .push_back(Ok(gargouille_source::Fetched::Fresh {
                value: renamed,
                validator: None,
            }));
        let connection = Arc::clone(engine.shared.connections.now().connection("fake").unwrap());
        let release = hold_writes(&engine);
        let _shown = reads(&engine);
        // The source answered: it is being stored.
        eventually(|| connection.under_way() > 1 && asked(&script, what));

        let mut answer = std::pin::pin!(engine.token_changed("fake".into()));
        std::thread::sleep(Duration::from_millis(100));
        assert!(
            futures::FutureExt::now_or_never(answer.as_mut()).is_none(),
            "{what}: answered before it was stored"
        );
        let mut changes = engine.changes();
        drop(release);
        block_on(answer).unwrap();
        let told = std::iter::from_fn(|| changes.try_recv().ok())
            .flat_map(|commit| commit.changes)
            .any(|change| change.key == key(1).to_string());
        assert!(told, "{what}: stored, and told by then");
    }
}

/// Whether the source was asked for `what`.
fn asked(script: &Script, what: &str) -> bool {
    match what {
        "details" => !script.details_read.lock().unwrap().is_empty(),
        "an item" => !script.items_read.lock().unwrap().is_empty(),
        _ => !script.live_read.lock().unwrap().is_empty(),
    }
}

fn running(name: &str) -> Check {
    Check {
        name: name.into(),
        status: CheckStatus::InProgress,
        conclusion: None,
        url: None,
        run_id: None,
        job_id: Some("job".into()),
        started_at: None,
        completed_at: None,
        steps: Vec::new(),
    }
}

/// Who the user is, answered late through a connection that ended: nothing is told of it.
#[test]
fn a_login_learned_of_a_connection_that_ended_is_not_told() {
    let dir = TempDir::new();
    let engine = start(&dir, &Arc::new(Script::default()), &[FAKE]);
    let before = Arc::clone(engine.shared.connections.now().connection("fake").unwrap());
    block_on(engine.token_changed("fake".into())).unwrap();
    let mut changes = engine.changes();
    block_on(engine.spawn(move |shared| {
        Box::pin(async move {
            shared.learned_login(&before, "someone-else").await;
            Ok(())
        })
    }))
    .unwrap();
    let told = std::iter::from_fn(|| changes.try_recv().ok())
        .flat_map(|commit| commit.changes)
        .any(|change| change.entity == Changed::Connection);
    assert!(!told);
}

/// An image none could give may be a connection's just tried.
#[test]
fn an_image_that_failed_is_asked_again_once_a_connection_is_tried() {
    let dir = TempDir::new();
    let script = Arc::new(Script::default());
    let engine = start(&dir, &script, &[FAKE]);
    let url = "https://cdn.example/a.png";
    for _ in 0..2 {
        script.pictures.on(
            gargouille_source::http::Method::Get,
            "/a.png",
            gargouille_source::replay::status(404),
        );
    }
    let image = || block_on(engine.image(url.into(), None, true)).map(drop);
    assert!(image().is_err());
    let asked = script.pictures.sent().len();
    assert!(image().is_err());
    assert_eq!(
        script.pictures.sent().len(),
        asked,
        "failed a moment ago: not asked again"
    );
    // The hook alone: what a connection tried does.
    block_on(engine.spawn(|shared| {
        Box::pin(async move {
            crate::connection_tried(&shared).await;
            Ok(())
        })
    }))
    .unwrap();
    assert!(image().is_err());
    assert!(script.pictures.sent().len() > asked, "asked again");
}
