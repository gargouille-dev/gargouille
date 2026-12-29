//! Default views (#420): a connection with an account gives its kind's views with no setup,
//! each read through a list feed created with it (`<connection>/<view>`), polled politely; the
//! user may hide one (`hidden_views`): not shown, not read.

use std::sync::Arc;
use std::time::Duration;

use futures::executor::block_on;
use gargouille_model::{ItemKey, Reason, Timestamp};

use gargouille_source::{ConnectionConfig, Connector, DefaultView, FeedKind, Secrets, SourceKind};

use super::{FakeKind, FakeTokens, Script, TempDir, entry, key, poll};
use crate::{AgentsConfig, Engine, EngineOptions, InboxQuery, SourcesConfig, ViewId};

/// The fake kind, with two default views read through its `search` feed.
struct WithDefaults(FakeKind);

impl SourceKind for WithDefaults {
    fn identity(&self) -> gargouille_model::SourceIdentity {
        self.0.identity()
    }

    fn id(&self) -> &'static str {
        self.0.id()
    }

    fn feed_kinds(&self) -> &'static [FeedKind] {
        self.0.feed_kinds()
    }

    fn default_views(&self) -> &'static [DefaultView] {
        &[
            DefaultView {
                id: "mine",
                name: "My changes",
                feed: "search",
                options: &[("search", "author:me")],
            },
            DefaultView {
                id: "reviews",
                name: "To review",
                feed: "search",
                options: &[("search", "reviewer:me")],
            },
        ]
    }

    fn connect(
        &self,
        connection: &ConnectionConfig,
        secrets: &dyn Secrets,
    ) -> gargouille_source::Result<Arc<dyn Connector>> {
        self.0.connect(connection, secrets)
    }
}

const CONNECTION: &str = r#"
version = 1

[[connection]]
id = "fake"
kind = "fake"
url = "https://example.com"
"#;

fn start(dir: &TempDir, script: &Arc<Script>, sources: &str, poll_interval: Duration) -> Engine {
    Engine::start(EngineOptions {
        database: dir.0.join("gargouille.db"),
        sources: SourcesConfig::parse(sources).unwrap(),
        agents: AgentsConfig::default(),
        providers: dir.0.join("providers.toml"),
        llm: Arc::new(gargouille_llm::HttpConnect),
        kinds: vec![Arc::new(WithDefaults(FakeKind(Arc::clone(script))))],
        tokens: Arc::new(FakeTokens::default()),
        poll_interval,
        git: crate::GitOptions::new(dir.0.join("data")),
        avatars: dir.0.join("avatars"),
        images: dir.0.join("images"),
        pictures: Arc::new(super::Offline),
        host: super::host(),
    })
    .unwrap()
}

fn views(engine: &Engine) -> Vec<(ViewId, Option<String>, Option<&'static str>)> {
    block_on(engine.views())
        .unwrap()
        .into_iter()
        .map(|view| (view.id, view.feed.and_then(|feed| feed.name), view.default_view))
        .collect()
}

#[test]
fn a_new_connection_yields_its_kinds_default_views_read_as_lists() {
    let dir = TempDir::new();
    let script = Arc::new(Script::default());
    let fresh = Timestamp(Timestamp::now().0 + 60_000);
    script.by_feed.lock().unwrap().insert(
        "fake/reviews".into(),
        [Ok(poll(vec![entry(1, Reason::ReviewRequested, fresh)], "e1"))].into(),
    );
    let sources =
        format!("{CONNECTION}\n[[feed]]\nid = \"team\"\nconnection = \"fake\"\nkind = \"search\"\nname = \"Team\"\n");
    let engine = start(&dir, &script, &sources, Duration::from_secs(60));

    assert_eq!(
        views(&engine)[3..],
        [
            (
                ViewId::List("fake/mine".into()),
                Some("My changes".into()),
                Some("mine")
            ),
            (
                ViewId::List("fake/reviews".into()),
                Some("To review".into()),
                Some("reviews")
            ),
            (ViewId::List("team".into()), Some("Team".into()), None),
        ],
        "after the built-in views: the connection's defaults, then its own lists"
    );

    let mut notifications = engine.notifications();
    block_on(engine.sync_once()).unwrap();
    let rows = block_on(engine.view(ViewId::List("fake/reviews".into()))).unwrap();
    assert_eq!(
        rows.iter()
            .map(|row| row.row.item.key.clone())
            .collect::<Vec<ItemKey>>(),
        [key(1)]
    );
    assert!(
        block_on(engine.inbox(InboxQuery::default())).unwrap().rows.is_empty(),
        "a list: never the inbox"
    );
    assert!(notifications.try_recv().is_err(), "nor notified");

    // Politely: not sooner than every ten minutes, whatever the poll interval.
    let status = engine.status().borrow().clone();
    let next = status.feeds["fake/reviews"].next_poll_at.unwrap();
    assert!(
        next.0 >= Timestamp::now().0 + 9 * 60_000,
        "a default view is read at most every ten minutes"
    );
    let own = status.feeds["team"].next_poll_at.unwrap();
    assert!(
        own.0 < Timestamp::now().0 + 2 * 60_000,
        "a list of the user's at the interval"
    );
}

#[test]
fn a_hidden_default_view_is_neither_shown_nor_read() {
    let dir = TempDir::new();
    let script = Arc::new(Script::default());
    let sources = format!("{CONNECTION}hidden_views = [\"mine\"]\n");
    let engine = start(&dir, &script, &sources, Duration::from_secs(3600));

    assert_eq!(
        views(&engine)[3..],
        [(
            ViewId::List("fake/reviews".into()),
            Some("To review".into()),
            Some("reviews")
        )]
    );
    block_on(engine.sync_once()).unwrap();
    let status = engine.status().borrow().clone();
    assert!(status.feeds.contains_key("fake/reviews"));
    assert!(!status.feeds.contains_key("fake/mine"), "not read");
}

#[test]
fn a_connection_without_an_account_has_no_default_views() {
    let dir = TempDir::new();
    let sources = format!("{CONNECTION}auth = \"none\"\n");
    let engine = start(&dir, &Arc::new(Script::default()), &sources, Duration::from_secs(3600));
    assert_eq!(views(&engine).len(), 3, "the built-in views only: no one is \"me\"");
}

/// A feed of the user's whose id is a default view's (`<connection>/<view>`, written by hand)
/// stays theirs: the default is left out, and the feed is neither paced nor hideable as one.
#[test]
fn a_feed_of_the_users_with_a_default_views_id_stays_theirs() {
    let dir = TempDir::new();
    let script = Arc::new(Script::default());
    let sources = format!(
        "{CONNECTION}\n[[feed]]\nid = \"fake/mine\"\nconnection = \"fake\"\nkind = \"search\"\nname = \"Mine, by hand\"\n"
    );
    let engine = start(&dir, &script, &sources, Duration::from_secs(60));

    assert_eq!(
        views(&engine)[3..],
        [
            (
                ViewId::List("fake/reviews".into()),
                Some("To review".into()),
                Some("reviews")
            ),
            (ViewId::List("fake/mine".into()), Some("Mine, by hand".into()), None),
        ]
    );
    block_on(engine.sync_once()).unwrap();
    let next = engine.status().borrow().feeds["fake/mine"].next_poll_at.unwrap();
    assert!(next.0 < Timestamp::now().0 + 2 * 60_000, "read at the poll interval");
}
