//! The Jira source against recorded responses: no network.

use std::sync::Arc;

use futures::executor::block_on;
use gargouille_model::{Happened, ItemKey, ItemState, ItemType, Reason, Relation, Section, Timestamp, Transition};
use gargouille_source::http::{Method, Response, Transport};
use gargouille_source::replay::{Recorded, Replay, ok, status};
use gargouille_source::{
    Auth, ConnectionConfig, Connector as _, Error, FeedConfig, FeedState, Fetched, Secrets, SourceKind as _, TokenUse,
    Unreported,
};

use crate::{Api, Jira, JiraConnector, time};

macro_rules! fixture {
    ($name:literal) => {
        include_str!(concat!("../tests/fixtures/", $name))
    };
}

fn connector(api: Api, signed_in: bool) -> (JiraConnector, Arc<Replay>) {
    let (connector, read, _) = connector_writing(api, signed_in);
    (connector, read)
}

fn connector_writing(api: Api, signed_in: bool) -> (JiraConnector, Arc<Replay>, Arc<Replay>) {
    let (read, write) = (Arc::new(Replay::default()), Arc::new(Replay::default()));
    let site = match api {
        Api::Cloud => "acme.atlassian.net",
        Api::Server => "issues.example.com",
    };
    let connector = JiraConnector::new(
        "jira",
        site,
        api,
        signed_in,
        Arc::clone(&read) as Arc<dyn Transport>,
        Arc::clone(&write) as Arc<dyn Transport>,
    );
    (connector, read, write)
}

fn feed(options: &serde_json::Value) -> FeedConfig {
    let mut feed = serde_json::json!({"id": "bugs", "connection": "jira"});
    feed.as_object_mut()
        .unwrap()
        .extend(options.as_object().unwrap().clone());
    serde_json::from_value(feed).unwrap()
}

#[test]
fn a_jql_feed_reads_every_cloud_page_and_knows_what_is_mine() {
    let (connector, read) = connector(Api::Cloud, true);
    read.on(
        Method::Get,
        "/myself",
        ok(r#"{"accountId": "me-1", "displayName": "Me"}"#, &[]),
    )
    .on(Method::Get, "/search/jql", ok(fixture!("cloud-search-1.json"), &[]))
    .on(Method::Get, "/search/jql", ok(fixture!("cloud-search-2.json"), &[]));

    let poll = block_on(connector.poll(
        &feed(&serde_json::json!({"kind": "jql", "query": "project = OCPBUGS ORDER BY rank"})),
        &FeedState::default(),
        &Unreported,
    ))
    .unwrap();

    let summary: Vec<_> = poll
        .entries
        .iter()
        .map(|entry| {
            (
                entry.item.key.to_string(),
                entry.item.state,
                entry.reason,
                entry.position,
            )
        })
        .collect();
    assert_eq!(
        summary,
        [
            (
                "jira:acme.atlassian.net/OCPBUGS-12".to_owned(),
                ItemState::Open,
                Some(Reason::Assigned),
                Some(0)
            ),
            (
                "jira:acme.atlassian.net/OCPBUGS-9".to_owned(),
                ItemState::Done,
                Some(Reason::Watching),
                Some(1)
            ),
        ]
    );
    let first = &poll.entries[0].item;
    assert_eq!(first.item_type, ItemType::Ticket);
    assert_eq!(first.url, "https://acme.atlassian.net/browse/OCPBUGS-12");
    assert_eq!(
        first.author_avatar.as_deref(),
        Some("https://avatar-management--avatars.us-west-2.prod.public.atl-paas.net/r-1/48")
    );
    assert_eq!(
        first.updated_at,
        Timestamp::parse("2026-11-30T09:00:00Z").unwrap(),
        "+0100 read as an offset"
    );
    let sent = read.sent();
    assert!(
        sent[1]
            .query
            .contains(&("jql".to_owned(), "project = OCPBUGS ORDER BY rank".to_owned()))
    );
    assert!(
        sent[2]
            .query
            .contains(&("nextPageToken".to_owned(), "page-2".to_owned()))
    );
}

#[test]
fn a_public_server_project_reads_without_an_account() {
    let (connector, read) = connector(Api::Server, false);
    read.on(Method::Get, "/search", ok(fixture!("server-search.json"), &[]));

    let poll = block_on(connector.poll(
        &feed(&serde_json::json!({"kind": "filter", "filter": 12345})),
        &FeedState::default(),
        &Unreported,
    ))
    .unwrap();

    assert_eq!(poll.entries.len(), 1);
    assert_eq!(
        poll.entries[0].reason,
        Some(Reason::Watching),
        "without an account nothing is mine"
    );
    let sent = read.sent();
    assert_eq!(sent.len(), 1, "no /myself without an account");
    assert!(sent[0].query.contains(&("jql".to_owned(), "filter = 12345".to_owned())));
    assert!(sent[0].query.contains(&("startAt".to_owned(), "0".to_owned())));
    assert!(matches!(block_on(connector.account()), Err(Error::Unauthorized(_))));
}

#[test]
fn a_feed_without_its_query_says_so() {
    let (connector, _) = connector(Api::Server, false);
    let outcome = block_on(connector.poll(
        &feed(&serde_json::json!({"kind": "jql"})),
        &FeedState::default(),
        &Unreported,
    ));
    assert!(matches!(outcome, Err(Error::Other(message)) if message.contains("needs a `query`")));
    let outcome = block_on(connector.poll(
        &feed(&serde_json::json!({"kind": "filter", "filter": "1 OR 1=1"})),
        &FeedState::default(),
        &Unreported,
    ));
    assert!(matches!(outcome, Err(Error::Other(message)) if message.contains("`filter` id")));
}

#[test]
fn a_ticket_has_its_description_facts_links_and_comments() {
    let (connector, read) = connector(Api::Cloud, true);
    read.on(Method::Get, "/issue/OCPBUGS-12", ok(fixture!("cloud-issue.json"), &[]))
        .on(Method::Get, "/myself", ok(ME, &[]));
    let key = ItemKey::ticket("jira", "acme.atlassian.net", "OCPBUGS-12");

    let Fetched::Fresh { value: sections, .. } = block_on(connector.details(&key, None)).unwrap() else {
        panic!("details are always read");
    };

    let [
        Section::Description(description),
        Section::Facts(facts),
        Section::Links(links),
        Section::Discussion(discussion),
        Section::Transitions(transitions),
        Section::Events(_),
    ] = sections.as_slice()
    else {
        panic!("unexpected sections: {sections:#?}");
    };
    assert_eq!(discussion.total, Some(12), "as Jira counts them, past those embedded");
    let comments = &discussion.comments;
    let asked = read
        .sent()
        .into_iter()
        .find(|request| request.path == "/issue/OCPBUGS-12")
        .unwrap();
    assert!(
        asked
            .query
            .contains(&("expand".to_owned(), "transitions,changelog".to_owned())),
        "read with where it may move, and what happened to it"
    );
    assert_eq!(
        transitions,
        &[
            Transition {
                id: "21".into(),
                to: "In Review".into()
            },
            Transition {
                id: "31".into(),
                to: "Done".into()
            },
        ],
        "where it is already is not a move"
    );
    assert_eq!(description, "Steps: log in.");
    let facts: Vec<_> = facts
        .iter()
        .map(|fact| (fact.label.as_str(), fact.value.as_str()))
        .collect();
    assert_eq!(
        facts,
        [
            ("status", "In Progress"),
            ("type", "Bug"),
            ("priority", "Major"),
            ("assignee", "Me"),
            ("reporter", "Rae"),
            ("fix versions", "4.18, 4.17.z")
        ]
    );
    let links: Vec<_> = links.iter().map(|link| (link.relation, link.key.to_string())).collect();
    assert_eq!(
        links,
        [
            (Relation::Parent, "jira:acme.atlassian.net/OCPBUGS-1".to_owned()),
            (Relation::Blocks, "jira:acme.atlassian.net/OCPBUGS-20".to_owned()),
            (Relation::BlockedBy, "jira:acme.atlassian.net/OCPBUGS-3".to_owned()),
            (Relation::Related, "jira:acme.atlassian.net/CONSOLE-5".to_owned()),
        ]
    );
    assert_eq!(
        (comments[0].author.as_str(), comments[0].body.as_str()),
        ("Rae", "Seen on 4.18.")
    );
    assert_eq!(
        comments[0].avatar.as_deref(),
        Some("https://acme.atlassian.net/secure/useravatar?ownerId=r-1"),
        "the 48×48 picture"
    );
    let comments: Vec<_> = comments
        .iter()
        .map(|comment| (comment.id.as_str(), comment.author_is_bot))
        .collect();
    assert_eq!(
        comments,
        [("10001", false), ("10002", true)],
        "each known by Jira's id; an app's account is a bot's"
    );
}

#[test]
fn a_failed_search_fails_the_poll() {
    let (connector, read) = connector(Api::Server, false);
    read.on(Method::Get, "/search", status(503));
    let outcome = block_on(connector.poll(
        &feed(&serde_json::json!({"kind": "jql", "query": "x"})),
        &FeedState::default(),
        &Unreported,
    ));
    assert!(matches!(outcome, Err(Error::Other(message)) if message.contains("503")));
}

/// Each page is reported before the next is read (#260): a page failing later keeps the ones
/// read.
#[test]
fn a_page_failing_keeps_the_pages_read_before_it() {
    let (connector, read) = connector(Api::Cloud, true);
    read.on(
        Method::Get,
        "/myself",
        ok(r#"{"accountId": "me-1", "displayName": "Me"}"#, &[]),
    )
    .on(Method::Get, "/search/jql", ok(fixture!("cloud-search-1.json"), &[]))
    .on(Method::Get, "/search/jql", status(502));
    let report = Recorded::default();

    let outcome = block_on(connector.poll(
        &feed(&serde_json::json!({"kind": "jql", "query": "project = OCPBUGS ORDER BY rank"})),
        &FeedState::default(),
        &report,
    ));

    assert!(matches!(outcome, Err(Error::Other(_))));
    let parts = report.entries.lock().unwrap().clone();
    assert_eq!(parts.len(), 1, "the first page");
    assert!(!parts[0].1, "not the whole feed: nothing leaves it");
    let positions: Vec<_> = parts[0].0.iter().map(|entry| entry.position).collect();
    assert_eq!(positions.first(), Some(&Some(0)), "in the feed's order");
}

#[test]
fn ticket_links_are_ours_on_any_host() {
    assert_eq!(
        Jira.parse_link("https://Issues.Example.com/browse/OCPBUGS-123?focusedCommentId=1")
            .map(|link| link.key),
        Some(ItemKey::ticket("jira", "issues.example.com", "OCPBUGS-123"))
    );
    for other in [
        "https://issues.example.com/browse/ocpbugs-1",
        "https://issues.example.com/browse/OCPBUGS-",
        "https://github.com/acme/app/issues/7",
        "http://issues.example.com/browse/OCPBUGS-1",
    ] {
        assert_eq!(Jira.parse_link(other), None, "{other}");
    }
}

#[test]
fn jira_times_have_offsets_without_a_colon() {
    assert_eq!(
        time("2026-11-30T10:00:00.000+0100"),
        Timestamp::parse("2026-11-30T09:00:00Z")
    );
    assert_eq!(time("2026-11-30T10:00:00Z"), Timestamp::parse("2026-11-30T10:00:00Z"));
    assert_eq!(time("yesterday"), None);
}

struct Tokens(Option<&'static str>);

impl Secrets for Tokens {
    fn token(&self, _connection: &str, _usage: TokenUse) -> Option<String> {
        self.0.map(str::to_owned)
    }
}

#[test]
fn cloud_needs_the_accounts_email_and_public_projects_need_nothing() {
    let connection = |value: serde_json::Value| -> ConnectionConfig { serde_json::from_value(value).unwrap() };
    let cloud = connection(serde_json::json!({"id": "jira", "kind": "jira", "url": "https://acme.atlassian.net"}));
    assert!(
        matches!(Jira.connect(&cloud, &Tokens(Some("t"))), Err(Error::Other(message)) if message.contains("email"))
    );
    let cloud = connection(serde_json::json!({
        "id": "jira", "kind": "jira", "url": "https://acme.atlassian.net", "email": "me@example.com"
    }));
    assert!(Jira.connect(&cloud, &Tokens(Some("t"))).is_ok());
    let mut public = connection(serde_json::json!({"id": "rh", "kind": "jira", "url": "https://issues.example.com"}));
    public.auth = Auth::None;
    assert!(Jira.connect(&public, &Tokens(None)).is_ok());
}

#[test]
fn a_board_lists_its_cards_in_order_with_their_column() {
    let (connector, read) = connector(Api::Server, false);
    let page = |start: u64, key: &str, status: &str, color: &str| {
        format!(
            r#"{{"startAt": {start}, "maxResults": 1, "total": 2, "issues": [{{"key": "{key}", "fields": {{
                "summary": "{key}", "status": {{"name": "{status}", "statusCategory": {{"key": "indeterminate", "colorName": "{color}"}}}},
                "updated": "2026-11-28T10:00:00.000+0000"}}}}]}}"#
        )
    };
    let path = "/rest/agile/1.0/board/42/issue";
    read.on(Method::Get, path, ok(&page(0, "RHEL-1", "In Review", "yellow"), &[]))
        .on(Method::Get, path, ok(&page(1, "RHEL-2", "To Do", "blue-gray"), &[]));

    let poll = block_on(connector.poll(
        &feed(&serde_json::json!({"kind": "board", "board": "42"})),
        &FeedState::default(),
        &Unreported,
    ))
    .unwrap();

    let cards: Vec<_> = poll
        .entries
        .iter()
        .map(|entry| {
            (
                entry.item.key.to_string(),
                entry.position,
                entry.board_status.as_deref(),
                entry.board_color.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        cards,
        [
            (
                "jira:issues.example.com/RHEL-1".to_owned(),
                Some(0),
                Some("In Review"),
                Some("yellow")
            ),
            (
                "jira:issues.example.com/RHEL-2".to_owned(),
                Some(1),
                Some("To Do"),
                Some("blue-gray")
            ),
        ]
    );
    let sent = read.sent();
    assert_eq!(sent[0].path, "https://issues.example.com/rest/agile/1.0/board/42/issue");
    assert!(sent[1].query.contains(&("startAt".to_owned(), "1".to_owned())));
    let outcome = block_on(connector.poll(
        &feed(&serde_json::json!({"kind": "board", "board": "x"})),
        &FeedState::default(),
        &Unreported,
    ));
    assert!(matches!(outcome, Err(Error::Other(message)) if message.contains("`board` id")));
}

#[test]
fn the_options_it_reads_are_declared() {
    // Undeclared options are left out of the config, with a warning.
    assert_eq!(Jira.connection_options(), ["email"]);
    assert_eq!(Jira.feed_options("jql"), ["query"]);
    assert_eq!(Jira.feed_options("filter"), ["filter"]);
    assert_eq!(Jira.feed_options("board"), ["board"]);
}

fn ticket(key: &str) -> ItemKey {
    ItemKey::ticket("jira", "acme.atlassian.net", key)
}

#[test]
fn a_comment_is_posted_with_the_write_token_as_the_api_writes_text() {
    let target = gargouille_source::Target {
        key: ticket("KEY-1288"),
        thread: None,
    };
    let comment = gargouille_model::Action::Comment {
        body: "Cut it Monday.\nThe notes are ready.\n\nThanks".into(),
    };

    let (cloud, read, write) = connector_writing(Api::Cloud, true);
    write.on(Method::Post, "/issue/KEY-1288/comment", ok(r#"{"id": "10001"}"#, &[]));
    block_on(cloud.perform(&target, &comment)).unwrap();
    assert_eq!(read.sent(), Vec::new());
    let document = write.sent()[0].body.clone().unwrap();
    assert_eq!(document["body"]["type"], "doc");
    assert_eq!(
        document["body"]["content"].as_array().unwrap().len(),
        2,
        "two paragraphs"
    );
    assert_eq!(
        crate::text::plain(&document["body"]),
        "Cut it Monday.\nThe notes are ready.\nThanks"
    );

    let (server, _, write) = connector_writing(Api::Server, true);
    write.on(Method::Post, "/issue/KEY-1288/comment", ok(r#"{"id": "10002"}"#, &[]));
    block_on(server.perform(&target, &comment)).unwrap();
    assert_eq!(
        write.sent()[0].body,
        Some(serde_json::json!({"body": "Cut it Monday.\nThe notes are ready.\n\nThanks"}))
    );
}

#[test]
fn a_ticket_is_commented_on_with_an_account_only() {
    let item = gargouille_model::Item {
        key: ticket("KEY-1"),
        connection: "jira".into(),
        item_type: ItemType::Ticket,
        title: "A ticket".into(),
        state: ItemState::Open,
        url: "https://acme.atlassian.net/browse/KEY-1".into(),
        author: None,
        author_is_bot: false,
        created_at: None,
        updated_at: Timestamp(0),
        labels: Vec::new(),
        stack: None,
        ext: None,
        author_avatar: None,
    };
    let (signed_in, _) = connector(Api::Cloud, true);
    assert_eq!(
        signed_in.actions(&item, &[]),
        [
            gargouille_model::Action::Comment { body: String::new() },
            gargouille_model::Action::AssignToMe
        ]
    );
    let (public, _) = connector(Api::Server, false);
    assert_eq!(public.actions(&item, &[]), []);
    assert!(matches!(
        block_on(signed_in.perform(
            &gargouille_source::Target {
                key: ticket("KEY-1"),
                thread: None
            },
            &gargouille_model::Action::MarkDone
        )),
        Err(Error::Unsupported)
    ));
}

#[test]
fn without_an_account_nothing_is_written() {
    let (public, read, write) = connector_writing(Api::Server, false);
    let comment = gargouille_model::Action::Comment { body: "Hello".into() };
    let target = gargouille_source::Target {
        key: ticket("KEY-1"),
        thread: None,
    };
    assert!(matches!(
        block_on(public.perform(&target, &comment)),
        Err(Error::Unauthorized(_))
    ));
    assert_eq!((read.sent(), write.sent()), (Vec::new(), Vec::new()));
}

#[test]
fn a_tickets_events_come_from_its_changelog_oldest_first() {
    let (connector, read) = connector(Api::Cloud, true);
    read.on(Method::Get, "/issue/OCPBUGS-12", ok(fixture!("cloud-issue.json"), &[]))
        .on(Method::Get, "/myself", ok(ME, &[]));
    let key = ItemKey::ticket("jira", "acme.atlassian.net", "OCPBUGS-12");

    let Fetched::Fresh { value: sections, .. } = block_on(connector.details(&key, None)).unwrap() else {
        panic!("details are always read");
    };

    let events: Vec<_> = sections
        .iter()
        .find_map(|section| match section {
            Section::Events(events) => Some(events),
            _ => None,
        })
        .expect("an events section")
        .iter()
        .map(|event| (event.actor.as_str(), event.by_me, event.what.clone()))
        .collect();
    assert_eq!(
        events,
        [
            (
                "Rae",
                false,
                Happened::Renamed {
                    from: "Console crash".into(),
                    to: "Console crashes on login".into()
                }
            ),
            (
                "Rae",
                false,
                Happened::Assigned {
                    assignee: "Me".into(),
                    to_me: true
                }
            ),
            ("Rae", false, Happened::Unlabelled { label: "wip".into() }),
            (
                "Rae",
                false,
                Happened::Labelled {
                    label: "regression".into()
                }
            ),
            (
                "Rae",
                false,
                Happened::Changed {
                    field: "priority".into(),
                    to: "Major".into()
                }
            ),
            (
                "Me",
                true,
                Happened::Moved {
                    from: "To Do".into(),
                    to: "In Progress".into()
                }
            ),
        ],
        "the description and the rank are not events worth showing"
    );
}

#[test]
fn a_server_tickets_changelog_knows_the_user_by_their_key_and_names_its_fields() {
    let (connector, read) = connector(Api::Server, true);
    let issue = serde_json::json!({
        "key": "KEY-1",
        "fields": {"summary": "Release", "status": {"name": "Open"}},
        "changelog": {"histories": [
            {"author": {"name": "rae", "key": "JIRAUSER1", "displayName": "Rae"},
             "created": "2026-11-28T10:00:00.000+0000",
             "items": [
                {"field": "assignee", "from": null, "fromString": null, "to": "JIRAUSER10100", "toString": "Ada Lovelace"},
                {"field": "issuetype", "fromString": "Task", "toString": "Bug"},
                {"field": "duedate", "fromString": null, "toString": "2026-12-20"},
                {"field": "Fix Version", "from": null, "fromString": null, "to": "10", "toString": "4.18"},
                {"field": "Fix Version", "from": "9", "fromString": "4.17", "to": null, "toString": null},
                {"field": "Component", "fromString": null, "toString": "console"},
                {"field": "Sprint", "fromString": "Sprint 1", "toString": "Sprint 1, Sprint 2"}
             ]},
            {"author": {"name": "ada", "key": "JIRAUSER10100", "displayName": "Ada Lovelace"},
             "created": "2026-11-29T10:00:00.000+0000",
             "items": [{"field": "priority", "fromString": "Major", "toString": null}]}
        ]}
    });
    read.on(Method::Get, "/issue/KEY-1", ok(&issue.to_string(), &[])).on(
        Method::Get,
        "/myself",
        ok(
            r#"{"name": "ada", "key": "JIRAUSER10100", "displayName": "Ada Lovelace"}"#,
            &[],
        ),
    );
    let key = ItemKey::ticket("jira", "issues.example.com", "KEY-1");

    let Fetched::Fresh { value: sections, .. } = block_on(connector.details(&key, None)).unwrap() else {
        panic!("details are always read");
    };

    let events: Vec<_> = sections
        .iter()
        .find_map(|section| match section {
            Section::Events(events) => Some(events),
            _ => None,
        })
        .expect("an events section")
        .iter()
        .map(|event| (event.by_me, event.what.clone()))
        .collect();
    let field = |field: &str, to: &str| Happened::Changed {
        field: field.into(),
        to: to.into(),
    };
    assert_eq!(
        events,
        [
            (
                false,
                Happened::Assigned {
                    assignee: "Ada Lovelace".into(),
                    to_me: true
                }
            ),
            (false, field("type", "Bug")),
            (false, field("due date", "2026-12-20")),
            (
                false,
                Happened::Added {
                    field: "fix versions".into(),
                    value: "4.18".into()
                }
            ),
            (
                false,
                Happened::Removed {
                    field: "fix versions".into(),
                    value: "4.17".into()
                }
            ),
            (
                false,
                Happened::Added {
                    field: "components".into(),
                    value: "console".into()
                }
            ),
            (true, field("priority", "")),
        ],
        "Server names the user by their key in a change, by their name as an author; fields as the facts name them"
    );
}

#[test]
fn a_ticket_whose_comments_jira_does_not_give_has_no_count() {
    let (connector, read) = connector(Api::Cloud, true);
    read.on(Method::Get, "/issue/OCPBUGS-7", ok(fixture!("ticket-7.json"), &[]))
        .on(Method::Get, "/myself", ok(ME, &[]));

    let Fetched::Fresh { value: sections, .. } = block_on(connector.details(&ticket("OCPBUGS-7"), None)).unwrap()
    else {
        panic!("details are always read");
    };

    let discussion = sections.iter().find_map(|section| match section {
        Section::Discussion(discussion) => Some(discussion),
        _ => None,
    });
    assert_eq!(
        discussion.map(|discussion| (discussion.comments.len(), discussion.total)),
        Some((0, None)),
        "no comment field: how many there are is not known"
    );
}

// ----- one item by its key -----

#[test]
fn a_ticket_is_read_by_its_key() {
    let (connector, read) = connector(Api::Cloud, true);
    read.on(Method::Get, "/issue/OCPBUGS-7", ok(fixture!("ticket-7.json"), &[]));

    let found = block_on(connector.lookup(&gargouille_source::Lookup::Reference(ticket("OCPBUGS-7")))).unwrap();

    assert_eq!(found.len(), 1);
    assert_eq!(found[0].key, ticket("OCPBUGS-7"));
    assert_eq!(
        (found[0].state, found[0].title.as_str()),
        (ItemState::Done, "Console crashes on login")
    );
    assert_eq!(found[0].url, "https://acme.atlassian.net/browse/OCPBUGS-7");
    assert!(
        read.sent()[0].query.iter().any(|(name, _)| name == "fields"),
        "only what an item needs"
    );

    read.on(Method::Get, "/issue/OCPBUGS-8", status(404));
    let missing = block_on(connector.lookup(&gargouille_source::Lookup::Reference(ticket("OCPBUGS-8")))).unwrap();
    assert_eq!(missing, Vec::new());
}

/// Jira has no conditional request: a ticket read again is read in full, as a lookup does.
#[test]
fn a_ticket_read_again_is_read_as_its_lookup_with_no_validator() {
    let (connector, read) = connector(Api::Cloud, true);
    read.on(
        Method::Get,
        "/issue/OCPBUGS-7",
        ok(fixture!("ticket-7.json"), &[("etag", "\"t1\"")]),
    );
    let cached = gargouille_source::Validator("\"t0\"".to_owned());

    let fetched = block_on(connector.item(&ticket("OCPBUGS-7"), Some(&cached))).unwrap();

    let Fetched::Fresh { value, validator } = fetched else {
        panic!("always a fresh ticket");
    };
    assert_eq!((value.key, value.state), (ticket("OCPBUGS-7"), ItemState::Done));
    assert_eq!(validator, None);
    assert_eq!(read.sent()[0].etag, None, "nothing conditional");

    read.on(Method::Get, "/issue/OCPBUGS-8", status(404));
    assert!(matches!(
        block_on(connector.item(&ticket("OCPBUGS-8"), None)),
        Err(Error::NotFound)
    ));
}

/// A ticket key from untrusted text that is not one reaches no endpoint.
#[test]
fn a_ticket_that_is_no_key_is_not_looked_up() {
    let (connector, read) = connector(Api::Cloud, true);
    for ticket in ["../myself", "OCPBUGS-7/../../x", "OCPBUGS-7?x=1"] {
        let found = block_on(connector.lookup(&gargouille_source::Lookup::Reference(ItemKey::ticket(
            "jira",
            "acme.atlassian.net",
            ticket,
        ))))
        .unwrap();
        assert_eq!(found, Vec::new());
    }
    assert_eq!(read.sent().len(), 0, "nothing sent");
}

fn on_ticket(key: &str) -> gargouille_source::Target {
    gargouille_source::Target {
        key: ticket(key),
        thread: None,
    }
}

#[test]
fn a_ticket_moves_along_the_transitions_its_details_carry() {
    let item = gargouille_model::Item {
        key: ticket("KEY-1"),
        connection: "jira".into(),
        item_type: ItemType::Ticket,
        title: "A ticket".into(),
        state: ItemState::Open,
        url: "https://acme.atlassian.net/browse/KEY-1".into(),
        author: None,
        author_is_bot: false,
        created_at: None,
        updated_at: Timestamp(0),
        labels: Vec::new(),
        stack: None,
        ext: None,
        author_avatar: None,
    };
    let sections = [Section::Transitions(vec![Transition {
        id: "21".into(),
        to: "In Review".into(),
    }])];
    let (writer, _, write) = connector_writing(Api::Cloud, true);
    let move_on = gargouille_model::Action::Transition {
        id: "21".into(),
        to: "In Review".into(),
    };
    assert!(writer.actions(&item, &sections).contains(&move_on));
    let (public, _) = connector(Api::Cloud, false);
    assert_eq!(
        public.actions(&item, &sections),
        [],
        "without an account, nothing moves"
    );

    write.on(Method::Post, "/issue/KEY-1/transitions", status(204));
    block_on(writer.perform(&on_ticket("KEY-1"), &move_on)).unwrap();
    assert_eq!(
        write.sent()[0].body,
        Some(serde_json::json!({"transition": {"id": "21"}}))
    );
    let bad = gargouille_model::Action::Transition {
        id: "../x".into(),
        to: "Done".into(),
    };
    assert!(
        block_on(writer.perform(&on_ticket("KEY-1"), &bad)).is_err(),
        "an id is a number"
    );
    assert_eq!(write.sent().len(), 1);
}

#[test]
fn assign_to_me_names_the_account_as_each_api_does() {
    let (cloud, read, write) = connector_writing(Api::Cloud, true);
    // The read token's account, asked (and kept) for the feeds; the write token's is another.
    read.on(
        Method::Get,
        "/myself",
        ok(r#"{"accountId": "reader", "displayName": "Bot"}"#, &[]),
    );
    assert_eq!(block_on(cloud.me()).unwrap().as_deref(), Some("reader"));
    write
        .on(
            Method::Get,
            "/myself",
            ok(r#"{"accountId": "5b10ac", "displayName": "Me"}"#, &[]),
        )
        .on(Method::Put, "/issue/KEY-1/assignee", status(204));
    block_on(cloud.perform(&on_ticket("KEY-1"), &gargouille_model::Action::AssignToMe)).unwrap();
    assert_eq!(
        write.sent()[1].body,
        Some(serde_json::json!({"accountId": "5b10ac"})),
        "assigned to whom writes, not to whom reads"
    );
    assert_eq!(read.sent().len(), 1);
    assert_eq!(
        block_on(cloud.me()).unwrap().as_deref(),
        Some("reader"),
        "the feeds' account is still the read token's"
    );

    let (server, _, write) = connector_writing(Api::Server, true);
    write
        .on(
            Method::Get,
            "/myself",
            ok(r#"{"name": "grace", "displayName": "Grace"}"#, &[]),
        )
        .on(Method::Put, "/issue/KEY-1/assignee", status(204));
    block_on(server.perform(&on_ticket("KEY-1"), &gargouille_model::Action::AssignToMe)).unwrap();
    assert_eq!(write.sent()[1].body, Some(serde_json::json!({"name": "grace"})));
}

#[test]
fn a_comment_posted_links_to_itself_on_the_tickets_page() {
    let (cloud, _, write) = connector_writing(Api::Cloud, true);
    write.on(Method::Post, "/issue/KEY-1288/comment", ok(r#"{"id": "10001"}"#, &[]));
    let receipt = block_on(cloud.perform(
        &on_ticket("KEY-1288"),
        &gargouille_model::Action::Comment { body: "Hi".into() },
    ))
    .unwrap();
    assert_eq!(
        receipt.link.as_deref(),
        Some("https://acme.atlassian.net/browse/KEY-1288?focusedCommentId=10001")
    );
}

// ----- the notifications feed (the bell), on Atlassian's GraphQL gateway -----

const TENANT: &str = "https://acme.atlassian.net/_edge/tenant_info";
const GATEWAY: &str = "https://acme.atlassian.net/gateway/api/graphql";
/// What the recorded responses are found by: the path.
const TENANT_PATH: &str = "/_edge/tenant_info";
const GATEWAY_PATH: &str = "/gateway/api/graphql";

fn notifications() -> FeedConfig {
    feed(&serde_json::json!({"kind": "notifications"}))
}

const ME: &str = r#"{"accountId": "me-1", "displayName": "Me"}"#;

/// Each entry's key, reason, whether unread, whether the stored item stays.
fn summary(poll: &gargouille_source::Poll) -> Vec<(String, Option<Reason>, bool, bool)> {
    poll.entries
        .iter()
        .map(|entry| {
            (
                entry.item.key.to_string(),
                entry.reason,
                entry.unread,
                entry.keep_stored_item,
            )
        })
        .collect()
}

/// The newest notification time the poll saw, from its cursor.
fn seen(poll: &gargouille_source::Poll) -> i64 {
    let cursor: serde_json::Value = serde_json::from_str(poll.state.cursor.as_deref().unwrap()).unwrap();
    cursor["seen"].as_i64().unwrap()
}

/// What the engine keeps for the next poll: the state, and each stored item's update time.
fn stored(poll: &gargouille_source::Poll) -> FeedState {
    let mut state = poll.state.clone();
    for entry in &poll.entries {
        state.known.insert(entry.item.key.clone(), entry.item.updated_at);
    }
    state
}

/// The bell's feed of this site, one entry per ticket, with the notification types seen on a real
/// site (`mentioned`, `updated`, `created`, `reacted`); the ticket is read like other feeds read
/// it, unless no notification about it came since the previous poll.
#[test]
fn the_notifications_feed_brings_this_sites_tickets_with_why() {
    let (connector, read) = connector(Api::Cloud, true);
    read.on(Method::Get, TENANT_PATH, ok(r#"{"cloudId": "0000-cloud"}"#, &[]))
        .on(Method::Post, GATEWAY_PATH, ok(fixture!("notifications-1.json"), &[]))
        .on(Method::Post, GATEWAY_PATH, ok(fixture!("notifications-2.json"), &[]))
        .on(Method::Get, "/myself", ok(ME, &[]))
        .on(Method::Get, "/issue/OCPBUGS-9", ok(fixture!("ticket-9.json"), &[]))
        .on(Method::Get, "/issue/OCPBUGS-7", ok(fixture!("ticket-7.json"), &[]))
        .on(Method::Get, "/issue/OCPBUGS-30", status(404));
    // OCPBUGS-12 is stored, and its newest notification was seen by the previous poll.
    let at = Timestamp::parse("2026-12-09T10:00:00Z").unwrap().0;
    let mut state = FeedState {
        cursor: Some(format!(r#"{{"seen": {at}}}"#)),
        ..FeedState::default()
    };
    state
        .known
        .insert(ticket("OCPBUGS-12"), Timestamp::parse("2026-11-01T00:00:00Z").unwrap());

    let poll = block_on(connector.poll(&notifications(), &state, &Unreported)).unwrap();

    let key = |key: &str| format!("jira:acme.atlassian.net/{key}");
    assert_eq!(
        summary(&poll),
        [
            (key("OCPBUGS-12"), Some(Reason::Mention), true, true),
            (key("OCPBUGS-9"), Some(Reason::Comment), false, false),
            (key("OCPBUGS-7"), Some(Reason::Assigned), false, false),
            (key("OCPBUGS-30"), Some(Reason::StateChange), false, false),
        ],
        "newest first; another site's and the wiki's left out; a comment on a ticket over watching \
         it; an update that leaves the ticket newly assigned to me is an assignment"
    );
    let nine = &poll.entries[1].item;
    assert_eq!(
        (nine.title.as_str(), nine.state, nine.url.as_str()),
        (
            "Dark mode toggle",
            ItemState::Open,
            "https://acme.atlassian.net/browse/OCPBUGS-9"
        ),
        "the same item as a JQL feed brings"
    );
    let gone = &poll.entries[3].item;
    assert_eq!(
        (gone.title.as_str(), gone.state, gone.updated_at),
        (
            "Login page is blank",
            ItemState::Unknown,
            Timestamp::parse("2026-12-08T14:00:00Z").unwrap()
        ),
        "a ticket that cannot be read stands in from its notification"
    );
    assert_eq!(poll.next_poll_after, Some(crate::notifications::EVERY), "paced");

    let sent = read.sent();
    let paths: Vec<_> = sent.iter().map(|request| request.path.as_str()).collect();
    assert_eq!(
        paths,
        [
            TENANT,
            GATEWAY,
            GATEWAY,
            "/myself",
            "/issue/OCPBUGS-9",
            "/issue/OCPBUGS-7",
            "/issue/OCPBUGS-30"
        ],
        "a stored ticket with no notification since the previous poll is not read again"
    );
    assert_eq!(seen(&poll), at, "the newest notification seen");
    let first = sent[1].body.clone().unwrap();
    assert_eq!(first["operationName"], "Feed");
    assert_eq!(first["variables"]["ari"], "ari:cloud:jira::site/0000-cloud");
    assert_eq!(first["variables"]["after"], serde_json::Value::Null);
    assert!(
        first["query"]
            .as_str()
            .unwrap()
            .contains("collabContextRoutingAri: $ari")
    );
    assert_eq!(sent[2].body.clone().unwrap()["variables"]["after"], "cursor-2");
}

#[test]
fn the_cloud_id_is_asked_once_per_connection() {
    let (connector, read) = connector(Api::Cloud, true);
    let empty =
        r#"{"data": {"notifications": {"notificationFeed": {"nodes": [], "pageInfo": {"hasNextPage": false}}}}}"#;
    read.on(Method::Get, TENANT_PATH, ok(r#"{"cloudId": "0000-cloud"}"#, &[]))
        .on(Method::Post, GATEWAY_PATH, ok(empty, &[]))
        .on(Method::Post, GATEWAY_PATH, ok(empty, &[]));

    for _ in 0..2 {
        let poll = block_on(connector.poll(&notifications(), &FeedState::default(), &Unreported)).unwrap();
        assert_eq!(poll.entries, Vec::new());
    }

    let tenants = read.sent().iter().filter(|request| request.path == TENANT).count();
    assert_eq!(tenants, 1);
}

#[test]
fn the_notifications_feed_reads_a_bounded_number_of_pages() {
    let (connector, read) = connector(Api::Cloud, true);
    let endless = r#"{"data": {"notifications": {"notificationFeed": {"nodes": [],
        "pageInfo": {"hasNextPage": true, "endCursor": "more"}}}}}"#;
    read.on(Method::Get, TENANT_PATH, ok(r#"{"cloudId": "0000-cloud"}"#, &[]));
    for _ in 0..=crate::notifications::MAX_PAGES {
        read.on(Method::Post, GATEWAY_PATH, ok(endless, &[]));
    }

    block_on(connector.poll(&notifications(), &FeedState::default(), &Unreported)).unwrap();

    let pages = read.sent().iter().filter(|request| request.path == GATEWAY).count();
    assert_eq!(pages, crate::notifications::MAX_PAGES);
}

#[test]
fn a_graphql_error_fails_the_poll() {
    let (connector, read) = connector(Api::Cloud, true);
    read.on(Method::Get, TENANT_PATH, ok(r#"{"cloudId": "0000-cloud"}"#, &[]))
        .on(
            Method::Post,
            GATEWAY_PATH,
            ok(
                r#"{"data": null, "errors": [{"message": "Field 'notificationFeed' is gone"}]}"#,
                &[],
            ),
        );

    let outcome = block_on(connector.poll(&notifications(), &FeedState::default(), &Unreported));

    assert!(matches!(outcome, Err(Error::Other(message)) if message.contains("notificationFeed")));
}

#[test]
fn notifications_need_an_account_on_jira_cloud() {
    for (api, signed_in) in [(Api::Cloud, false), (Api::Server, true)] {
        let (connector, read) = connector(api, signed_in);
        let outcome = block_on(connector.poll(&notifications(), &FeedState::default(), &Unreported));
        assert!(outcome.is_err(), "{api:?}, signed in: {signed_in}");
        assert_eq!(read.sent().len(), 0, "nothing sent");
    }

    let connection = |value: serde_json::Value| -> ConnectionConfig { serde_json::from_value(value).unwrap() };
    let cloud = connection(serde_json::json!({
        "id": "jira", "kind": "jira", "url": "https://acme.atlassian.net", "email": "me@example.com"
    }));
    assert!(Jira.offers_feed("notifications", &cloud));
    assert!(Jira.offers_feed("jql", &cloud));
    let mut public = cloud.clone();
    public.auth = Auth::None;
    assert!(!Jira.offers_feed("notifications", &public), "public: no bell");
    assert!(Jira.offers_feed("jql", &public));
    let server = connection(serde_json::json!({"id": "jira", "kind": "jira", "url": "https://issues.example.com"}));
    assert!(!Jira.offers_feed("notifications", &server), "no gateway on Server");
}

#[test]
fn the_notifications_feed_is_marked_experimental() {
    let kind = Jira
        .feed_kinds()
        .iter()
        .find(|kind| kind.id == "notifications")
        .expect("a notifications feed");
    assert_eq!(kind.label, "Notifications");
    assert!(!kind.board);
    assert!(kind.event, "an event feed: its tickets reach the inbox");
    assert!(kind.experimental.is_some_and(|why| why.contains("undocumented")));
    assert_eq!(Jira.feed_options("notifications"), [] as [&str; 0]);
    assert!(
        Jira.feed_kinds()[0].experimental.is_none(),
        "the kind the settings choose first is a documented one"
    );
    assert!(
        Jira.feed_kinds()
            .iter()
            .filter(|kind| kind.id != "notifications")
            .all(|kind| kind.experimental.is_none())
    );
}

/// Freshness comes from the notifications, not from the ticket's `updated` (which a notification
/// follows): a second poll with nothing new reads no ticket, and keeps why each is there.
#[test]
fn a_second_poll_with_no_new_notification_reads_no_ticket() {
    let (connector, read) = connector(Api::Cloud, true);
    read.on(Method::Get, TENANT_PATH, ok(r#"{"cloudId": "0000-cloud"}"#, &[]))
        .on(Method::Get, "/myself", ok(ME, &[]));
    for _ in 0..2 {
        read.on(Method::Post, GATEWAY_PATH, ok(fixture!("notifications-1.json"), &[]))
            .on(Method::Post, GATEWAY_PATH, ok(fixture!("notifications-2.json"), &[]));
    }
    read.on(Method::Get, "/issue/OCPBUGS-12", ok(fixture!("cloud-issue.json"), &[]))
        .on(Method::Get, "/issue/OCPBUGS-9", ok(fixture!("ticket-9.json"), &[]))
        .on(Method::Get, "/issue/OCPBUGS-7", ok(fixture!("ticket-7.json"), &[]))
        .on(Method::Get, "/issue/OCPBUGS-30", status(404));

    let first = block_on(connector.poll(&notifications(), &FeedState::default(), &Unreported)).unwrap();
    let reads = |read: &Replay| {
        read.sent()
            .iter()
            .filter(|request| request.path.starts_with("/issue/"))
            .count()
    };
    assert_eq!(reads(&read), 4);

    let second = block_on(connector.poll(&notifications(), &stored(&first), &Unreported)).unwrap();

    assert_eq!(reads(&read), 4, "no ticket read again");
    assert!(second.entries.iter().all(|entry| entry.keep_stored_item));
    let reasons = |poll: &gargouille_source::Poll| poll.entries.iter().map(|entry| entry.reason).collect::<Vec<_>>();
    assert_eq!(reasons(&second), reasons(&first), "an assignment found stays one");
}

/// An assignment arrives as a direct `updated`: it is one when the ticket became mine since the
/// previous read, not when another change comes on a ticket already mine.
#[test]
fn an_update_is_an_assignment_only_when_the_ticket_becomes_mine() {
    let (connector, read) = connector(Api::Cloud, true);
    let page = |at: &str| {
        format!(
            r#"{{"data": {{"notifications": {{"notificationFeed": {{"nodes": [{{"headNotification": {{
                "category": "direct", "readState": "unread", "timestamp": "{at}",
                "content": {{"type": "updated", "url": "https://acme.atlassian.net/browse/OCPBUGS-7"}}}}}}],
                "pageInfo": {{}}}}}}}}}}"#
        )
    };
    let other = fixture!("ticket-7.json").replace("me-1", "someone-else");
    read.on(Method::Get, TENANT_PATH, ok(r#"{"cloudId": "0000-cloud"}"#, &[]))
        .on(Method::Get, "/myself", ok(ME, &[]))
        .on(Method::Post, GATEWAY_PATH, ok(&page("2026-12-09T08:00:00.000Z"), &[]))
        .on(Method::Get, "/issue/OCPBUGS-7", ok(&other, &[]))
        .on(Method::Post, GATEWAY_PATH, ok(&page("2026-12-09T09:00:00.000Z"), &[]))
        .on(Method::Get, "/issue/OCPBUGS-7", ok(fixture!("ticket-7.json"), &[]))
        .on(Method::Post, GATEWAY_PATH, ok(&page("2026-12-09T10:00:00.000Z"), &[]))
        .on(Method::Get, "/issue/OCPBUGS-7", ok(fixture!("ticket-7.json"), &[]));

    let mut state = FeedState::default();
    let mut reasons = Vec::new();
    for _ in 0..3 {
        let poll = block_on(connector.poll(&notifications(), &state, &Unreported)).unwrap();
        reasons.push(poll.entries[0].reason);
        state = stored(&poll);
    }

    assert_eq!(
        reasons,
        [
            Some(Reason::StateChange),
            Some(Reason::Assigned),
            Some(Reason::StateChange)
        ],
        "someone else's; then mine; then a change on a ticket already mine"
    );
}

/// A ticket that fails to read is one ticket: the others are read and reported as they come,
/// and it is read again next poll.
#[test]
fn a_ticket_failing_to_read_keeps_the_poll() {
    let (connector, read) = connector(Api::Cloud, true);
    read.on(Method::Get, TENANT_PATH, ok(r#"{"cloudId": "0000-cloud"}"#, &[]))
        .on(Method::Post, GATEWAY_PATH, ok(fixture!("notifications-1.json"), &[]))
        .on(Method::Post, GATEWAY_PATH, ok(fixture!("notifications-2.json"), &[]))
        .on(Method::Get, "/myself", ok(ME, &[]))
        .on(Method::Get, "/issue/OCPBUGS-12", ok(fixture!("cloud-issue.json"), &[]))
        .on(Method::Get, "/issue/OCPBUGS-9", status(503))
        .on(Method::Get, "/issue/OCPBUGS-7", ok(fixture!("ticket-7.json"), &[]))
        .on(Method::Get, "/issue/OCPBUGS-30", ok(fixture!("ticket-7.json"), &[]));
    let report = Recorded::default();

    let poll = block_on(connector.poll(&notifications(), &FeedState::default(), &report)).unwrap();

    assert_eq!(poll.entries.len(), 4);
    let nine = &poll.entries[1];
    assert_eq!(
        (nine.item.title.as_str(), nine.item.state),
        ("Dark mode toggle", ItemState::Unknown),
        "as its notification says"
    );
    let parts = report.entries.lock().unwrap().clone();
    assert!(parts.len() >= 2, "the listing, then the tickets read");
    assert!(parts[0].1, "the listing is the whole feed");
    assert!(
        seen(&poll) < Timestamp::parse("2026-12-09T09:00:00Z").unwrap().0,
        "the failed ticket's notification is newer than what the next poll skips"
    );
}

#[test]
fn the_network_gone_stops_the_ticket_reads() {
    let (connector, read) = connector(Api::Cloud, true);
    read.on(Method::Get, TENANT_PATH, ok(r#"{"cloudId": "0000-cloud"}"#, &[]))
        .on(Method::Post, GATEWAY_PATH, ok(fixture!("notifications-2.json"), &[]))
        .on(Method::Get, "/myself", ok(ME, &[]))
        .unreachable(Method::Get, "/issue/OCPBUGS-7", "no route")
        .on(Method::Get, "/issue/OCPBUGS-9", ok(fixture!("ticket-9.json"), &[]))
        .on(Method::Get, "/issue/OCPBUGS-30", ok(fixture!("ticket-7.json"), &[]));
    let report = Recorded::default();

    let outcome = block_on(connector.poll(&notifications(), &FeedState::default(), &report));

    assert!(matches!(outcome, Err(Error::Unreachable(_))));
    let parts = report.entries.lock().unwrap().clone();
    assert_eq!(parts[0].0.len(), 3, "the listing was handed over first");
}

/// Why each type of notification brings its ticket, with the types seen on a real site (and
/// `assigned`, in case a site sends it): a mention or an assignment needs the user, the rest
/// can wait. The localized `message` is never read.
#[test]
fn each_notification_type_gives_its_reason() {
    let comment = "?focusedCommentId=10001";
    for (category, kind, after_key, mine, reason) in [
        ("direct", "mentioned", comment, false, Reason::Mention),
        ("direct", "assigned", "", true, Reason::Assigned),
        ("direct", "updated", "", true, Reason::Assigned),
        ("direct", "updated", "", false, Reason::StateChange),
        ("direct", "created", comment, false, Reason::Comment),
        ("direct", "created", "", false, Reason::StateChange),
        ("direct", "reacted", comment, false, Reason::Comment),
        ("direct", "something_new", "", false, Reason::StateChange),
        ("watching", "updated", "", true, Reason::Watching),
        ("watching", "created", comment, false, Reason::Watching),
    ] {
        let (connector, read) = connector(Api::Cloud, true);
        let page = format!(
            r#"{{"data": {{"notifications": {{"notificationFeed": {{"nodes": [{{"headNotification": {{
                "category": "{category}", "readState": "unread", "timestamp": "2026-12-09T10:00:00.000Z",
                "content": {{"type": "{kind}", "message": "vous a assigné un bug",
                "url": "https://acme.atlassian.net/browse/OCPBUGS-7{after_key}",
                "entity": {{"title": "A ticket"}}}}}}}}], "pageInfo": {{"hasNextPage": false}}}}}}}}}}"#
        );
        let ticket = if mine {
            fixture!("ticket-7.json").to_owned()
        } else {
            fixture!("ticket-7.json").replace("me-1", "someone-else")
        };
        read.on(Method::Get, TENANT_PATH, ok(r#"{"cloudId": "0000-cloud"}"#, &[]))
            .on(Method::Post, GATEWAY_PATH, ok(&page, &[]))
            .on(Method::Get, "/myself", ok(ME, &[]))
            .on(Method::Get, "/issue/OCPBUGS-7", ok(&ticket, &[]));
        let poll = block_on(connector.poll(&notifications(), &FeedState::default(), &Unreported)).unwrap();
        assert_eq!(
            poll.entries[0].reason,
            Some(reason),
            "{category} {kind}{after_key}, mine: {mine}"
        );
    }
}

/// A mention wins over what else happened on the ticket, newer or not.
#[test]
fn a_mention_wins_over_newer_changes() {
    let (connector, read) = connector(Api::Cloud, true);
    let node = |category: &str, kind: &str, at: &str| {
        format!(
            r#"{{"headNotification": {{"category": "{category}", "readState": "read", "timestamp": "{at}",
                "content": {{"type": "{kind}", "url": "https://acme.atlassian.net/browse/OCPBUGS-7"}}}}}}"#
        )
    };
    let page = format!(
        r#"{{"data": {{"notifications": {{"notificationFeed": {{"nodes": [{}, {}], "pageInfo": {{}}}}}}}}}}"#,
        node("watching", "updated", "2026-12-09T10:00:00.000Z"),
        node("direct", "mentioned", "2026-12-09T09:00:00.000Z"),
    );
    read.on(Method::Get, TENANT_PATH, ok(r#"{"cloudId": "0000-cloud"}"#, &[]))
        .on(Method::Post, GATEWAY_PATH, ok(&page, &[]))
        .on(Method::Get, "/issue/OCPBUGS-7", ok(fixture!("ticket-7.json"), &[]));
    let poll = block_on(connector.poll(&notifications(), &FeedState::default(), &Unreported)).unwrap();
    assert_eq!(poll.entries[0].reason, Some(Reason::Mention));
}

#[test]
fn a_connections_default_views_query_the_users_open_and_reported_issues() {
    use gargouille_source::SourceKind as _;
    let views = Jira.default_views();
    assert_eq!(
        views.iter().map(|view| view.name).collect::<Vec<_>>(),
        ["Unresolved, assigned to me", "Reported by me"]
    );
    let mut asked = Vec::new();
    for view in views {
        let (connector, read) = connector(Api::Cloud, true);
        read.on(
            Method::Get,
            "/myself",
            ok(r#"{"accountId": "me-1", "displayName": "Me"}"#, &[]),
        )
        .on(Method::Get, "/search/jql", ok(fixture!("cloud-search-1.json"), &[]))
        .on(Method::Get, "/search/jql", ok(fixture!("cloud-search-2.json"), &[]));
        let feed = view.feed_config("jira");
        assert_eq!(feed.id, format!("jira/{}", view.id));

        let poll = block_on(connector.poll(&feed, &FeedState::default(), &Unreported)).unwrap();

        assert!(poll.complete && !poll.entries.is_empty(), "{}", view.id);
        let sent = read.sent();
        let search = sent
            .iter()
            .find(|request| request.path.ends_with("/search/jql"))
            .unwrap();
        asked.push(search.query.iter().find(|(name, _)| name == "jql").unwrap().1.clone());
    }
    assert_eq!(
        asked,
        [
            "assignee = currentUser() AND resolution = Unresolved ORDER BY updated DESC",
            "reporter = currentUser() ORDER BY updated DESC",
        ]
    );
}

/// A site's own pictures are read with the token; Atlassian's avatar host's without.
#[test]
fn a_picture_goes_through_the_connection_only_on_its_own_host() {
    let (connector, read) = connector(Api::Server, true);
    read.on(Method::Get, "/secure/useravatar?ownerId=rae", ok("png", &[]));
    let picture = connector
        .picture("https://issues.example.com/secure/useravatar?ownerId=rae", None)
        .expect("its own host");
    assert_eq!(block_on(picture).unwrap().body, b"png");
    assert!(
        connector
            .picture(
                "https://avatar-management--avatars.us-west-2.prod.public.atl-paas.net/r-1/48",
                None
            )
            .is_none()
    );
    assert_eq!(read.sent().len(), 1);
}

// ----- a search on demand (the palette's "Search Jira for …") -----

fn jql_sent(read: &Replay) -> Vec<String> {
    read.sent()
        .iter()
        .filter_map(|sent| {
            sent.query
                .iter()
                .find(|(name, _)| name == "jql")
                .map(|(_, jql)| jql.clone())
        })
        .collect()
}

/// Words are searched in the tickets' text (`text ~`), the latest updated first, one page; JQL is
/// asked as written.
#[test]
fn a_search_on_demand_searches_the_text_or_asks_jql_as_written() {
    let (connector, read) = connector(Api::Cloud, true);
    read.on(Method::Get, "/search/jql", ok(fixture!("cloud-search-1.json"), &[]))
        .on(Method::Get, "/search/jql", ok(fixture!("cloud-search-1.json"), &[]));

    let found = block_on(connector.lookup(&gargouille_source::Lookup::Search(" console crash ".into()))).unwrap();
    assert_eq!(
        found.iter().map(|item| item.key.clone()).collect::<Vec<_>>(),
        [ticket("OCPBUGS-12")],
        "one page"
    );
    assert_eq!(found[0].connection, "jira");
    block_on(connector.lookup(&gargouille_source::Lookup::Search(
        "project = OCPBUGS AND status = Open".into(),
    )))
    .unwrap();
    assert_eq!(
        jql_sent(&read),
        [
            r#"text ~ "console crash" ORDER BY updated DESC"#,
            "project = OCPBUGS AND status = Open",
        ]
    );
    assert!(
        read.sent()[0]
            .query
            .contains(&("maxResults".to_owned(), "20".to_owned()))
    );
}

/// What `text ~` is given: Lucene's special characters, a backslash and a quote escaped for
/// Lucene, then for JQL; whatever the text, the JQL string is closed.
#[test]
fn a_texts_special_characters_are_escaped_for_lucene_then_jql() {
    for (said, jql) in [
        ("console crash", r#"text ~ "console crash" ORDER BY updated DESC"#),
        (
            r#"say "hi" [x]: a-b"#,
            r#"text ~ "say \\\"hi\\\" \\[x\\]\\: a\\-b" ORDER BY updated DESC"#,
        ),
        (
            r"C:\Users\foo crash",
            r#"text ~ "C\\:\\\\Users\\\\foo crash" ORDER BY updated DESC"#,
        ),
        (r"ends with \", r#"text ~ "ends with \\\\" ORDER BY updated DESC"#),
        (
            r#"an "open phrase"#,
            r#"text ~ "an \\\"open phrase" ORDER BY updated DESC"#,
        ),
        ("(a|b)!*?", r#"text ~ "\\(a\\|b\\)\\!\\*\\?" ORDER BY updated DESC"#),
    ] {
        let (connector, read) = connector(Api::Cloud, true);
        read.on(Method::Get, "/search/jql", ok(fixture!("cloud-search-1.json"), &[]));
        block_on(connector.lookup(&gargouille_source::Lookup::Search(said.into()))).unwrap();
        assert_eq!(jql_sent(&read), [jql], "{said:?}");
    }
}

#[test]
fn a_search_on_demand_on_a_server_reads_its_first_page() {
    let (connector, read) = connector(Api::Server, false);
    read.on(Method::Get, "/search", ok(fixture!("server-search.json"), &[]));
    let found = block_on(connector.lookup(&gargouille_source::Lookup::Search("kernel".into()))).unwrap();
    assert_eq!(found.len(), 1);
    assert!(read.sent()[0].query.contains(&("startAt".to_owned(), "0".to_owned())));
}

/// Refused for its rate limit, the search fails with it; a blank text asks nothing.
#[test]
fn a_search_on_demand_respects_the_rate_limit_and_a_blank_text_asks_nothing() {
    let (refused, read) = connector(Api::Cloud, true);
    read.on(
        Method::Get,
        "/search/jql",
        Response {
            status: 429,
            headers: vec![("retry-after".into(), "30".into())],
            body: Vec::new(),
        },
    );
    let outcome = block_on(refused.lookup(&gargouille_source::Lookup::Search("crash".into())));
    assert!(matches!(outcome, Err(Error::RateLimited { reset_at: Some(_) })));

    let (blank, read) = connector(Api::Cloud, true);
    assert_eq!(
        block_on(blank.lookup(&gargouille_source::Lookup::Search(" ".into()))).unwrap(),
        []
    );
    assert_eq!(read.sent().len(), 0, "nothing asked");
}

// ----- people to mention (what follows an `@` in a comment) -----

/// Cloud: who can be assigned the ticket first, then the site's users; each once, by account id,
/// apps' and customers' accounts and inactive ones left out.
#[test]
fn people_to_mention_on_cloud_are_the_tickets_assignable_first_then_the_sites() {
    let (connector, read) = connector(Api::Cloud, true);
    read.on(
        Method::Get,
        "/user/assignable/search",
        ok(
            r#"[{"accountId": "5b10ac8d82e05b22cc7d4ef5", "accountType": "atlassian", "displayName": "Grace Hopper", "active": true,
                 "avatarUrls": {"48x48": "https://avatar-management.example/grace/48", "16x16": "https://avatar-management.example/grace/16"}},
                {"accountId": "557058:0f1d", "accountType": "app", "displayName": "Automation for Jira", "active": true, "avatarUrls": {}}]"#,
            &[],
        ),
    )
    .on(
        Method::Get,
        "/user/search",
        ok(
            r#"[{"accountId": "5b10ac8d82e05b22cc7d4ef5", "accountType": "atlassian", "displayName": "Grace Hopper", "active": true, "avatarUrls": {}},
                {"accountId": "6c21bd", "accountType": "atlassian", "displayName": "Grant Left", "active": false, "avatarUrls": {}},
                {"accountId": "7d32ce", "accountType": "atlassian", "displayName": "Greta", "active": true, "avatarUrls": {}}]"#,
            &[],
        ),
    );

    let found = block_on(connector.people(&ticket("OCPBUGS-12"), " gr ")).unwrap();

    let summary: Vec<_> = found
        .iter()
        .map(|person| (person.handle.as_str(), person.name.as_deref(), person.avatar.as_deref()))
        .collect();
    assert_eq!(
        summary,
        [
            (
                "5b10ac8d82e05b22cc7d4ef5",
                Some("Grace Hopper"),
                Some("https://avatar-management.example/grace/48")
            ),
            ("7d32ce", Some("Greta"), None),
        ]
    );
    assert_eq!(
        found[0].mention, "[~accountid:5b10ac8d82e05b22cc7d4ef5]",
        "what a comment writes to mention them: a mention once posted"
    );
    assert_eq!(found[0].shown, None, "an account id nobody reads: shown by name");
    let asked: Vec<_> = read
        .sent()
        .iter()
        .map(|sent| (sent.path.clone(), sent.query.clone()))
        .collect();
    let pairs = |pairs: &[(&str, &str)]| -> Vec<(String, String)> {
        pairs.iter().map(|(n, v)| ((*n).to_owned(), (*v).to_owned())).collect()
    };
    assert_eq!(
        asked,
        [
            (
                "/user/assignable/search".to_owned(),
                pairs(&[("issueKey", "OCPBUGS-12"), ("query", "gr"), ("maxResults", "20")])
            ),
            (
                "/user/search".to_owned(),
                pairs(&[("query", "gr"), ("maxResults", "20")])
            ),
        ]
    );
}

/// Server and Data Center name people by their user name, and search by it.
#[test]
fn people_to_mention_on_server_are_named_by_their_user_name() {
    let (connector, read) = connector(Api::Server, true);
    read.on(
        Method::Get,
        "/user/assignable/search",
        ok(
            r#"[{"name": "ghopper", "key": "JIRAUSER10100", "displayName": "Grace Hopper", "active": true,
                 "avatarUrls": {"48x48": "https://issues.example.com/secure/useravatar?ownerId=ghopper"}}]"#,
            &[],
        ),
    )
    .on(Method::Get, "/user/search", ok("[]", &[]));
    let key = ItemKey::ticket("jira", "issues.example.com", "OCPBUGS-12");
    let found = block_on(connector.people(&key, "gr")).unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(
        (found[0].handle.as_str(), found[0].name.as_deref()),
        ("ghopper", Some("Grace Hopper"))
    );
    assert_eq!(found[0].mention, "[~ghopper]", "Server's wiki markup");
    assert_eq!(found[0].shown.as_deref(), Some("ghopper"), "a user name people read");
    let sent = read.sent();
    assert!(
        sent.iter()
            .all(|sent| sent.query.iter().any(|(n, v)| n == "username" && v == "gr")),
        "Server searches by user name: {:?}",
        sent.iter().map(|sent| &sent.query).collect::<Vec<_>>()
    );
}

#[test]
fn a_blank_people_search_asks_nothing() {
    let (connector, read) = connector(Api::Cloud, true);
    assert_eq!(block_on(connector.people(&ticket("OCPBUGS-12"), " ")).unwrap(), []);
    assert_eq!(read.sent().len(), 0, "nothing asked");
}

/// A ticket the account cannot see (404 on who can be assigned it) still finds the site's users.
#[test]
fn people_to_mention_on_a_ticket_not_seen_are_the_sites() {
    let (connector, read) = connector(Api::Cloud, true);
    read.on(Method::Get, "/user/assignable/search", status(404)).on(
        Method::Get,
        "/user/search",
        ok(
            r#"[{"accountId": "7d32ce", "accountType": "atlassian", "displayName": "Greta", "active": true, "avatarUrls": {}}]"#,
            &[],
        ),
    );
    let found = block_on(connector.people(&ticket("OCPBUGS-12"), "gr")).unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].handle, "7d32ce");
}

#[test]
fn a_people_search_rate_limited_is_rate_limited() {
    let (connector, read) = connector(Api::Cloud, true);
    read.on(Method::Get, "/user/assignable/search", status(429))
        .on(Method::Get, "/user/search", status(429));
    let outcome = block_on(connector.people(&ticket("OCPBUGS-12"), "gr"));
    assert!(matches!(outcome, Err(Error::RateLimited { .. })));
}

/// Jira names people by their display name in a discussion: no mention can be made of it.
#[test]
fn a_display_name_in_a_discussion_is_no_mention() {
    assert_eq!(
        gargouille_source::SourceKind::person(&crate::Jira, "Grace Hopper"),
        None
    );
}
