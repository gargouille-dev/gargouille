//! The connections on their own: no engine, no store. Their feeds' reads are the test's.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use gargouille_source::TokenUse;
use tokio::sync::{Semaphore, mpsc};

use super::*;
use crate::tests::{FakeKind, Script};

/// What the connections told, in order.
#[derive(Debug, PartialEq, Eq)]
enum Told {
    /// A feed's read began.
    Reads(String),
    /// A feed's read was dropped.
    Dropped(String),
    Changed(Vec<String>),
    Tried(String),
}

/// A keychain that answers about some connections only once let go on.
#[derive(Default)]
struct Keychain(HashMap<&'static str, Semaphore>);

impl TokenStore for Keychain {
    fn get<'a>(&'a self, account: &'a str) -> BoxFuture<'a, Result<Option<String>>> {
        Box::pin(async move {
            if let Some(held) = self.0.get(account) {
                held.acquire().await.unwrap().forget();
            }
            Ok(Some("token".to_owned()))
        })
    }
}

/// The connections, and what they told.
struct Fixture {
    connections: Arc<Connections>,
    status: watch::Receiver<Status>,
    told: mpsc::UnboundedReceiver<Told>,
}

/// Says a feed's read was dropped.
struct Dropping(String, mpsc::UnboundedSender<Told>);

impl Drop for Dropping {
    fn drop(&mut self) {
        let _ = self.1.send(Told::Dropped(std::mem::take(&mut self.0)));
    }
}

impl Fixture {
    /// Of `sources`, their tokens in `keychain`; nothing begun yet.
    fn new(sources: &str, keychain: Arc<Keychain>) -> Self {
        let (tell, told) = mpsc::unbounded_channel();
        let (reads, changed, tried) = (tell.clone(), tell.clone(), tell);
        let hooks = Hooks {
            read_feed: Box::new(move |feed| {
                let tell = reads.clone();
                Box::pin(async move {
                    let _dropping = Dropping(feed.config.id.clone(), tell.clone());
                    let _ = tell.send(Told::Reads(feed.config.id.clone()));
                    std::future::pending::<()>().await;
                })
            }),
            changed: Box::new(move |ended| {
                let changed = changed.clone();
                Box::pin(async move {
                    // Not at once: what begins before it would be told first.
                    for _ in 0..20 {
                        tokio::task::yield_now().await;
                    }
                    let _ = changed.send(Told::Changed(ended));
                })
            }),
            tried: Box::new(move |id| {
                let _ = tried.send(Told::Tried(id));
                Box::pin(async {})
            }),
        };
        let kinds: Vec<Arc<dyn SourceKind>> = vec![Arc::new(FakeKind(Arc::new(Script::default())))];
        let (sender, status) = watch::channel(Status::default());
        Self {
            connections: Arc::new(Connections::new(config(sources), kinds, keychain, sender, hooks)),
            status,
            told,
        }
    }

    /// Of `ids`, each connected and its feed read.
    async fn running(ids: &[&str]) -> Self {
        let mut fixture = Self::new(&sources(ids), Arc::default());
        fixture.connections.start().await;
        fixture.connections.read_feeds();
        let mut told = fixture.next(2 * ids.len()).await;
        told.retain(|told| matches!(told, Told::Reads(_)));
        assert_eq!(told.len(), ids.len());
        fixture
    }

    /// The next `count` things told.
    async fn next(&mut self, count: usize) -> Vec<Told> {
        let mut told = Vec::new();
        for _ in 0..count {
            told.push(self.told.recv().await.unwrap());
        }
        told
    }

    /// Gives `sources`; resolves once they are settled.
    async fn give(&self, sources: &str) {
        let asked = self.connections.set_sources(config(sources)).unwrap();
        self.connections.settle(asked).await;
    }
}

/// Connections `ids`, each with one feed, `<id>-feed`.
fn sources(ids: &[&str]) -> String {
    let each = ids.iter().map(|id| {
        format!(
            "[[connection]]\nid = \"{id}\"\nkind = \"fake\"\nurl = \"https://{id}.example.com\"\n\
             [[feed]]\nid = \"{id}-feed\"\nconnection = \"{id}\"\nkind = \"notifications\"\n"
        )
    });
    std::iter::once("version = 1\n".to_owned()).chain(each).collect()
}

fn config(sources: &str) -> SourcesConfig {
    SourcesConfig::parse(sources).unwrap()
}

fn ids(ids: &[&str]) -> Vec<String> {
    ids.iter().map(|&id| id.to_owned()).collect()
}

/// `work`, which would wait for ever if what it waits for never came.
async fn soon<T>(work: impl Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(10), work)
        .await
        .expect("it never came")
}

#[tokio::test]
async fn a_feed_is_read_once_its_connection_was_tried_and_the_feeds_are_asked_for() {
    let mut fixture = Fixture::new(&sources(&["a"]), Arc::default());
    fixture.connections.start().await;
    assert_eq!(fixture.next(1).await, [Told::Tried("a".into())]);
    tokio::task::yield_now().await;
    assert!(fixture.told.is_empty(), "nobody asked for the feeds yet");

    fixture.connections.read_feeds();
    assert_eq!(soon(fixture.next(1)).await, [Told::Reads("a-feed".into())]);
}

#[tokio::test]
async fn what_does_not_change_goes_on_undisturbed() {
    let mut fixture = Fixture::running(&["a", "b"]).await;
    let before = fixture.connections.now();

    fixture.give(&sources(&["b", "c"])).await;

    let told = soon(fixture.next(4)).await;
    assert_eq!(
        told,
        [
            Told::Dropped("a-feed".into()),
            Told::Changed(ids(&["a"])),
            Told::Tried("c".into()),
            Told::Reads("c-feed".into()),
        ],
        "ended, forgotten, then begun"
    );
    assert!(fixture.told.is_empty(), "nothing of b");
    let now = fixture.connections.now();
    assert!(Arc::ptr_eq(
        now.connection("b").unwrap(),
        before.connection("b").unwrap()
    ));
    assert!(now.connection("a").is_err());
    assert!(before.connection("a").is_ok(), "a moment read does not change");
    let status = fixture.status.borrow();
    assert_eq!(status.connections.keys().collect::<Vec<_>>(), ["b", "c"]);
}

#[tokio::test]
async fn a_change_ends_once_the_writes_under_way_are_done() {
    let fixture = Fixture::running(&["a"]).await;
    let feed = Arc::clone(fixture.connections.now().feeds().next().unwrap());
    let written = Arc::new(AtomicBool::new(false));
    let (go_on, wait) = std::sync::mpsc::channel::<()>();
    // A write goes on when who asked for it is dropped.
    let held = feed.run(async { held() }).await.unwrap();
    std::thread::spawn({
        let written = Arc::clone(&written);
        move || {
            wait.recv().unwrap();
            written.store(true, Ordering::SeqCst);
            drop(held);
        }
    });

    let nothing = sources(&[]);
    let mut change = std::pin::pin!(fixture.give(&nothing));
    let early = tokio::time::timeout(Duration::from_millis(50), change.as_mut()).await;
    assert!(early.is_err(), "it waits for the write");
    go_on.send(()).unwrap();
    soon(change).await;
    assert!(written.load(Ordering::SeqCst));
    assert_eq!(feed.run(async {}).await, None, "nothing of it runs any more");
    assert_eq!(feed.connection.run(async {}).await, None);
}

#[tokio::test]
async fn changes_asked_together_are_made_once_and_both_are_told() {
    let mut fixture = Fixture::running(&["a"]).await;
    let first = fixture.connections.set_sources(config(&sources(&["a", "b"]))).unwrap();
    let last = fixture.connections.set_sources(config(&sources(&["a", "c"]))).unwrap();
    let written = fixture.connections.token_changed("a".into());

    soon(async {
        tokio::join!(
            fixture.connections.settle(first),
            fixture.connections.settle(last),
            fixture.connections.settle(written)
        )
    })
    .await;

    let told = soon(fixture.next(6)).await;
    assert_eq!(told.iter().filter(|told| matches!(told, Told::Changed(_))).count(), 1);
    assert!(told.contains(&Told::Tried("c".into())), "the last one given stays");
    assert!(told.contains(&Told::Tried("a".into())), "connected again");
    assert!(!told.contains(&Told::Tried("b".into())));
    assert!(fixture.connections.now().connection("b").is_err());
}

/// A keychain that does not answer about one connection (it asks the user, say) holds neither the
/// others nor the change that takes it away.
#[tokio::test]
async fn a_connection_that_does_not_answer_holds_no_other() {
    let keychain = Arc::new(Keychain(HashMap::from([("stuck", Semaphore::new(0))])));
    let mut fixture = Fixture::new(&sources(&["stuck", "a"]), keychain);
    let started = tokio::spawn(fixture.connections.start());
    fixture.connections.read_feeds();
    let told = soon(fixture.next(2)).await;
    assert_eq!(told, [Told::Tried("a".into()), Told::Reads("a-feed".into())]);
    let waits = tokio::spawn({
        let connections = Arc::clone(&fixture.connections);
        async move { connections.connected("stuck").await.map(|_| ()) }
    });

    soon(fixture.give(&sources(&["a"]))).await;
    assert!(soon(waits).await.unwrap().is_err(), "there is none any more");
    soon(started).await.unwrap();
    soon(fixture.connections.ready()).await;
}

#[tokio::test]
async fn who_waits_for_a_connection_changed_meanwhile_gets_the_one_that_took_its_place() {
    let keychain = Arc::new(Keychain(HashMap::from([("a", Semaphore::new(0))])));
    let fixture = Fixture::new(&sources(&["a"]), Arc::clone(&keychain));
    let _started = tokio::spawn(fixture.connections.start());
    let mut waits = std::pin::pin!(fixture.connections.connected("a"));
    let early = tokio::time::timeout(Duration::from_millis(20), waits.as_mut()).await;
    assert!(early.is_err());

    let before = fixture.connections.now();
    let written = fixture.connections.token_changed("a".into());
    let answer = async {
        // The keychain answers once the other took its place.
        while Arc::ptr_eq(&before, &fixture.connections.now()) {
            tokio::task::yield_now().await;
        }
        keychain.0["a"].add_permits(1);
    };
    let (connection, (), ()) = soon(async { tokio::join!(waits, fixture.connections.settle(written), answer) }).await;
    let now = fixture.connections.now();
    let connection = connection.unwrap();
    assert!(Arc::ptr_eq(&connection, now.connection("a").unwrap()));
    let token = gargouille_source::Secrets::token(connection.tokens().unwrap(), "a", TokenUse::Read);
    assert!(token.is_some());
}

#[tokio::test]
async fn a_connection_that_cannot_connect_says_why_and_stops_no_other() {
    let broken = sources(&["a", "b"]).replacen("kind = \"fake\"", "kind = \"other\"", 1);
    let fixture = Fixture::new(&broken, Arc::default());
    fixture.connections.start().await;
    assert!(fixture.connections.connected("a").await.is_err());
    assert!(fixture.connections.connected("b").await.is_ok());
    let error = fixture.status.borrow().connections["a"].error.clone();
    assert!(error.is_some_and(|error| error.contains("unknown source kind")));

    fixture.give(&sources(&["a", "b"])).await;
    assert!(fixture.connections.connected("a").await.is_ok(), "corrected");
    assert!(fixture.status.borrow().connections["a"].error.is_none());
}

#[tokio::test]
async fn sources_that_do_not_hold_together_change_nothing() {
    let mut fixture = Fixture::running(&["a"]).await;
    let mut twice = config(&sources(&["b"]));
    twice.connections.push(twice.connections[0].clone());
    assert!(fixture.connections.set_sources(twice).is_err());
    let mut orphan = config(&sources(&["b"]));
    orphan.connections.clear();
    assert!(fixture.connections.set_sources(orphan).is_err());
    assert!(fixture.connections.change().await.is_none(), "nothing to make");
    assert!(fixture.connections.now().connection("a").is_ok());
    assert!(fixture.told.try_recv().is_err());
}

/// A connection fails with its feeds: without the one that failed, it no longer does.
#[tokio::test]
async fn a_failing_feed_removed_leaves_its_connection_well() {
    let fixture = Fixture::running(&["a"]).await;
    let two = sources(&["a"]) + "[[feed]]\nid = \"second\"\nconnection = \"a\"\nkind = \"search\"\n";
    fixture.give(&two).await;
    let since = Some(Timestamp(5));
    fixture.connections.status.send_modify(|status| {
        let feed = status.feeds.entry("second".into()).or_default();
        (feed.error, feed.offline_since) = (Some("out of reach".into()), since);
        let connection = status.connections.get_mut("a").unwrap();
        (connection.error, connection.offline_since) = (Some("out of reach".into()), since);
    });

    fixture.give(&sources(&["a"])).await;
    let status = fixture.status.borrow();
    assert_eq!(status.connections["a"].error, None);
    assert_eq!(status.connections["a"].offline_since, None);
    assert!(status.connections["a"].connected);
    assert!(!status.feeds.contains_key("second"));
}
