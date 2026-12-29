//! Settings › a connection's feeds.

use std::sync::Arc;

use gargouille::Setup;
use gargouille_model::Reason;
use gargouille_source::{ConnectionConfig, Connector, FeedKind, Secrets, SourceKind};
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AppContext as _, TestAppContext};

use super::open_settings;
use crate::support::{
    Fake, FakeKind, SOURCES, TempDir, child_of, click, dialog_action, engine_of, entry, inbox_rows, labels, menu_items,
    open_connection, open_workspace, row_id, said, said_by, setup, type_in, wait_until,
};

#[gpui_kit::test]
fn a_feed_added_in_the_settings_is_saved_with_its_settings(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let setup = setup(&dir, &fake, SOURCES);
    let sources = setup.sources.clone();
    let (window, workspace) = open_settings(cx, setup);
    let before = engine_of(cx, &workspace);
    open_connection(cx, window, "fake");

    click(cx, window, "add-feed");
    wait_until(cx, window, |window, _| window.try_find("feed-name").is_some());
    click(cx, window, dialog_action(1));
    let error = child_of("feed-name-field", "error");
    wait_until(cx, window, |window, _| {
        said(window, error.clone()).as_deref() == Some("The feed needs a name.")
    });

    type_in(cx, window, "feed-name", "Team inbox");
    type_in(cx, window, "feed-option-days", "7");
    click(cx, window, dialog_action(1));
    wait_until(cx, window, |window, _| window.try_find("feed-team-inbox").is_some());
    cx.update_window(window, |_, window, _| {
        assert!(window.try_find("feed-name").is_none(), "the dialog closes");
    })
    .unwrap();
    let written = std::fs::read_to_string(&sources).unwrap();
    assert!(written.contains("id = \"team-inbox\""), "{written}");
    assert!(written.contains("name = \"Team inbox\""), "{written}");
    assert!(written.contains("days = 7"), "a number: {written}");
    cx.update_window(window, |_, window, _| {
        assert!(
            said(window, child_of("feed-team-inbox", "description"))
                .is_some_and(|said| said.ends_with(" · In the inbox")),
            "where it goes"
        );
    })
    .unwrap();
    cx.run_until_parked();
    wait_until(cx, window, |_, cx| {
        let status = workspace.read(cx).engine().unwrap().status();
        status
            .borrow()
            .feeds
            .get("team-inbox")
            .is_some_and(|feed| feed.polls > 0)
    });
    assert_eq!(engine_of(cx, &workspace), before, "read by the engine that ran");
}

/// The fake source with GitHub's feeds and their options: the dialog offers what GitHub
/// declares, while nothing reaches the network.
struct LikeGitHub(FakeKind);

impl SourceKind for LikeGitHub {
    fn identity(&self) -> gargouille_model::SourceIdentity {
        self.0.identity()
    }

    fn id(&self) -> &'static str {
        "fake"
    }

    fn feed_kinds(&self) -> &'static [FeedKind] {
        gargouille_github::GitHub.feed_kinds()
    }

    fn feed_options(&self, feed: &str) -> &'static [&'static str] {
        gargouille_github::GitHub.feed_options(feed)
    }

    fn reads_without_account(&self) -> bool {
        true
    }

    fn connect(
        &self,
        connection: &ConnectionConfig,
        secrets: &dyn Secrets,
    ) -> gargouille_source::Result<Arc<dyn Connector>> {
        self.0.connect(connection, secrets)
    }
}

#[gpui_kit::test]
fn an_issue_search_is_added_with_its_query_and_says_what_it_reads(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let mut setup = Arc::try_unwrap(setup(&dir, &fake, SOURCES)).ok().unwrap();
    setup.kinds = vec![Arc::new(LikeGitHub(FakeKind(Arc::clone(&fake))))];
    let sources = setup.sources.clone();
    let (window, _) = open_settings(cx, Arc::new(setup));
    open_connection(cx, window, "fake");

    click(cx, window, "add-feed");
    wait_until(cx, window, |window, _| window.try_find("feed-name").is_some());
    cx.update_window(window, |_, window, _| {
        assert_eq!(
            said(window, child_of("feed-goes-field", "description")).as_deref(),
            Some("In the inbox: the tray and notifications tell you."),
            "the notifications first"
        );
    })
    .unwrap();
    // A list for views: GitHub's board and search.
    click(cx, window, gpui_kit::ElementId::from(("feed-goes", 1usize)));
    cx.update_window(window, |_, window, _| {
        assert_eq!(
            said(window, child_of("feed-goes-field", "description")).as_deref(),
            Some("Shown in Views, never in the inbox.")
        );
        assert!(
            window.try_find("feed-option-days").is_none(),
            "the notifications' setting goes"
        );
    })
    .unwrap();
    // The second of the lists: the search.
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click("feed-kind", cx);
    })
    .unwrap();
    cx.run_until_parked();
    for key in ["down", "enter"] {
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.press(key, cx);
        })
        .unwrap();
        cx.run_until_parked();
    }
    wait_until(cx, window, |window, _| window.try_find("feed-option-search").is_some());
    cx.update_window(window, |_, window, _| {
        assert_eq!(
            said(window, child_of("feed-option-search-field", "label")).as_deref(),
            Some("Search")
        );
    })
    .unwrap();
    type_in(cx, window, "feed-name", "Mine");
    type_in(cx, window, "feed-option-search", "is:open assignee:@me");
    click(cx, window, dialog_action(1));
    wait_until(cx, window, |window, _| window.try_find("feed-mine").is_some());

    let written = std::fs::read_to_string(&sources).unwrap();
    assert!(written.contains("kind = \"issue_search\""), "{written}");
    assert!(written.contains("search = \"is:open assignee:@me\""), "{written}");
    cx.update_window(window, |_, window, _| {
        assert_eq!(
            said(window, child_of("feed-mine", "description")).as_deref(),
            Some("Issues matching is:open assignee:@me · In Views"),
            "where it goes"
        );
    })
    .unwrap();
}

/// The fake source with Jira's feeds: its notifications are experimental, and Jira Cloud's with
/// an account only.
struct LikeJira(FakeKind);

impl SourceKind for LikeJira {
    fn identity(&self) -> gargouille_model::SourceIdentity {
        self.0.identity()
    }

    fn id(&self) -> &'static str {
        "fake"
    }

    fn feed_kinds(&self) -> &'static [FeedKind] {
        gargouille_jira::Jira.feed_kinds()
    }

    fn offers_feed(&self, feed: &str, connection: &ConnectionConfig) -> bool {
        gargouille_jira::Jira.offers_feed(feed, connection)
    }

    fn feed_options(&self, feed: &str) -> &'static [&'static str] {
        gargouille_jira::Jira.feed_options(feed)
    }

    fn reads_without_account(&self) -> bool {
        true
    }

    fn connect(
        &self,
        connection: &ConnectionConfig,
        secrets: &dyn Secrets,
    ) -> gargouille_source::Result<Arc<dyn Connector>> {
        self.0.connect(connection, secrets)
    }
}

const EXPERIMENTAL: &str = "Uses an undocumented Atlassian API; it may stop working.";

/// A Jira Cloud connection with an account, and its notifications feed.
const JIRA_CLOUD: &str = "version = 1\n\n[[connection]]\nid = \"fake\"\nkind = \"fake\"\nurl = \"https://acme.atlassian.net\"\n\n[[feed]]\nid = \"bell\"\nconnection = \"fake\"\nkind = \"notifications\"\nname = \"Bell\"\n";

fn like_jira(dir: &TempDir, fake: &Arc<Fake>, sources: &str) -> Arc<Setup> {
    let mut setup = Arc::try_unwrap(setup(dir, fake, sources)).ok().unwrap();
    setup.kinds = vec![Arc::new(LikeJira(FakeKind(Arc::clone(fake))))];
    let vault = Arc::clone(&setup.vault);
    futures::executor::block_on(vault.set("fake".into(), "t".into())).unwrap();
    Arc::new(setup)
}

#[gpui_kit::test]
fn jira_notifications_are_offered_as_experimental(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let (window, _) = open_settings(cx, like_jira(&dir, &fake, JIRA_CLOUD));
    open_connection(cx, window, "fake");

    cx.update_window(window, |_, window, _| {
        assert_eq!(
            said_by(window, "feed-experimental-bell").as_deref(),
            Some("Experimental"),
            "the feed's row is marked"
        );
        assert_eq!(
            said(window, child_of("feed-bell", "description")).as_deref(),
            Some(format!("Notifications · In the inbox · {EXPERIMENTAL}").as_str())
        );
    })
    .unwrap();

    click(cx, window, "add-feed");
    wait_until(cx, window, |window, _| window.try_find("feed-name").is_some());
    cx.update_window(window, |_, window, _| {
        assert!(
            window.try_find("feed-option-query").is_some(),
            "a documented kind is chosen first: a list, a JQL query"
        );
        assert_eq!(said(window, child_of("feed-kind-field", "description")), None);
    })
    .unwrap();
    // Jira's only notifications are experimental: the dialog opens on a list, and they are
    // chosen on purpose.
    click(cx, window, gpui_kit::ElementId::from(("feed-goes", 0usize)));
    wait_until(cx, window, |window, _| {
        said(window, child_of("feed-kind-field", "description")).as_deref() == Some(EXPERIMENTAL)
    });
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click("feed-kind", cx);
    })
    .unwrap();
    wait_until(cx, window, |window, _| {
        window.try_find("feed-kind-experimental-notifications").is_some()
    });
}

/// Jira's notifications are an event feed (#418): what they bring reaches the inbox.
#[gpui_kit::test]
fn jira_notifications_reach_the_inbox(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::Mention)];
    let (window, _) = open_workspace(cx, like_jira(&dir, &fake, JIRA_CLOUD));
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_some());
    assert_eq!(inbox_rows(cx, window), [1]);
}

#[gpui_kit::test]
fn a_public_jira_offers_no_notifications(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let sources = "version = 1\n\n[[connection]]\nid = \"fake\"\nkind = \"fake\"\nurl = \"https://acme.atlassian.net\"\nauth = \"none\"\n";
    let (window, _) = open_settings(cx, like_jira(&dir, &fake, sources));
    open_connection(cx, window, "fake");

    click(cx, window, "add-feed");
    wait_until(cx, window, |window, _| window.try_find("feed-name").is_some());
    cx.update_window(window, |_, window, _| {
        assert!(
            window.try_find("feed-option-query").is_some(),
            "the first kind offered is a JQL query"
        );
        assert_eq!(said(window, child_of("feed-kind-field", "description")), None);
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_feed_removed_in_the_settings_leaves_its_connection(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let setup = setup(&dir, &fake, SOURCES);
    let sources = setup.sources.clone();
    let (window, _) = open_settings(cx, setup);
    open_connection(cx, window, "fake");
    cx.update_window(window, |_, window, _| {
        assert_eq!(
            window.find("feed-inbox").label(),
            Some("inbox"),
            "named by its id when it has no name"
        );
    })
    .unwrap();
    let items = menu_items(cx, window, "feed-more-inbox");
    assert_eq!(labels(&items), ["Remove"]);
    click(cx, window, items[0].1.clone());
    wait_until(cx, window, |window, _| window.try_find("feed-inbox").is_none());
    let written = std::fs::read_to_string(&sources).unwrap();
    assert!(
        !written.contains("[[feed]]") && written.contains("[[connection]]"),
        "{written}"
    );
}
