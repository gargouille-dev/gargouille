//! The GitHub source against recorded responses: no network.

use std::sync::Arc;

use futures::executor::block_on;
use gargouille_model::{
    Action, Branch, Care, CheckStatus, CommentReview, Discussion, Happened, ItemKey, ItemState, LineComment, Link,
    LinkTarget, MergeMethod, MergeStatus, Reason, Relation, ReviewState, Section, Side, Verdict,
};
use gargouille_source::http::{Method, Response, Transport};
use gargouille_source::replay::{Recorded, Replay, ok, status};
use gargouille_source::{
    Account, Auth, ConnectionConfig, Connector as _, Error, FeedConfig, FeedLimit, FeedState, Fetched, Scopes, Secrets,
    SourceKind as _, Target, TokenUse, Unreported, Validator,
};

use crate::{GitHub, GitHubConnector, api_base};

macro_rules! fixture {
    ($name:literal) => {
        include_str!(concat!("../tests/fixtures/", $name))
    };
}

const NEXT: &str = r#"<https://api.github.com/notifications?page=2>; rel="next""#;
const QUOTA: [(&str, &str); 3] = [
    ("x-ratelimit-remaining", "4000"),
    ("x-ratelimit-limit", "5000"),
    ("x-ratelimit-reset", "1800000000"),
];

/// Two pages of notifications, and the subjects behind them.
fn first_round(read: &Replay) {
    read.on(
        Method::Get,
        "/notifications",
        ok(
            fixture!("notifications-1.json"),
            &[
                ("etag", "\"e1\""),
                ("x-poll-interval", "60"),
                ("link", NEXT),
                QUOTA[0],
                QUOTA[1],
                QUOTA[2],
            ],
        ),
    )
    .on(
        Method::Get,
        "/notifications?page=2",
        ok(fixture!("notifications-2.json"), &[]),
    )
    .on(
        Method::Get,
        "/repos/acme/widget/pulls/12",
        ok(fixture!("pull-12.json"), &[]),
    )
    .on(
        Method::Get,
        "/repos/acme/widget/issues/7",
        ok(fixture!("issue-7.json"), &[]),
    )
    .on(Method::Get, "/repos/acme/widget/issues/3", status(404));
}

fn connector() -> (GitHubConnector, Arc<Replay>, Arc<Replay>) {
    let (read, write) = (Arc::new(Replay::default()), Arc::new(Replay::default()));
    let connector = GitHubConnector::new(
        "github",
        "github.com",
        Arc::clone(&read) as Arc<dyn Transport>,
        Arc::clone(&write) as Arc<dyn Transport>,
    );
    (connector, read, write)
}

fn feed() -> FeedConfig {
    serde_json::from_value(serde_json::json!({"id": "inbox", "connection": "github", "kind": "notifications"})).unwrap()
}

fn pull(number: u64) -> ItemKey {
    ItemKey::change("github", "github.com", "acme/widget", number)
}

#[test]
fn a_first_poll_reads_every_page_and_each_subject() {
    let (connector, read, _) = connector();
    first_round(&read);

    let poll = block_on(connector.poll(&feed(), &FeedState::default(), &Unreported)).unwrap();

    assert!(poll.complete && !poll.unchanged);
    assert_eq!(poll.state.etag.as_deref(), Some("\"e1\""));
    assert_eq!(poll.next_poll_after, Some(std::time::Duration::from_secs(60)));
    assert_eq!(poll.quota.map(|quota| quota.remaining), Some(4000));
    // The release is left out until releases are items.
    let summary: Vec<_> = poll
        .entries
        .iter()
        .map(|entry| (entry.item.key.to_string(), entry.item.state, entry.reason, entry.unread))
        .collect();
    assert_eq!(
        summary,
        [
            (
                "github:github.com/acme/widget!12".to_owned(),
                ItemState::Open,
                Some(Reason::ReviewRequested),
                true
            ),
            (
                "github:github.com/acme/widget#7".to_owned(),
                ItemState::Done,
                Some(Reason::TeamMention),
                false
            ),
            (
                "github:github.com/acme/widget#3".to_owned(),
                ItemState::Unknown,
                Some(Reason::Mention),
                true
            ),
        ]
    );
    let change = &poll.entries[0].item;
    assert_eq!(change.author.as_deref(), Some("octocat"));
    assert_eq!(
        change.author_avatar.as_deref(),
        Some("https://avatars.githubusercontent.com/u/583231?v=4")
    );
    assert_eq!(change.labels[0].name, "perf");
    assert_eq!(
        change.updated_at,
        gargouille_model::Timestamp::parse("2026-11-30T11:00:00Z").unwrap()
    );
    assert!(poll.entries[1].item.author_is_bot);
    // Gone or hidden: still listed, with what the notification says, without replacing what is
    // stored.
    assert_eq!(poll.entries[2].item.url, "https://github.com/acme/widget/issues/3");
    assert!(poll.entries[2].keep_stored_item && !poll.entries[0].keep_stored_item);

    let first = &read.sent()[0];
    assert_eq!(first.etag, None);
    let since = first.query.iter().find(|(name, _)| name == "since").unwrap();
    assert!(since.1.ends_with("T00:00:00Z"), "a stable URL all day: {}", since.1);
}

#[test]
fn an_unchanged_inbox_costs_one_conditional_request() {
    let (connector, read, _) = connector();
    read.on(Method::Get, "/notifications", status(304));
    let state = FeedState {
        etag: Some("\"e1\"".into()),
        ..FeedState::default()
    };

    let poll = block_on(connector.poll(&feed(), &state, &Unreported)).unwrap();

    assert!(poll.unchanged && poll.entries.is_empty());
    assert_eq!(poll.state.etag.as_deref(), Some("\"e1\""));
    assert_eq!(read.sent().len(), 1);
    assert_eq!(read.sent()[0].etag.as_deref(), Some("\"e1\""));
}

#[test]
fn a_thread_the_store_has_as_recent_is_not_read_again() {
    let (connector, read, _) = connector();
    first_round(&read);
    let first = block_on(connector.poll(&feed(), &FeedState::default(), &Unreported)).unwrap();
    let before = read.sent().len();

    // A new process: the store says what it has, at which update time.
    let known = first
        .entries
        .iter()
        .map(|entry| (entry.item.key.clone(), entry.item.updated_at))
        .collect();
    read.on(
        Method::Get,
        "/notifications",
        ok(fixture!("notifications-1.json"), &[("etag", "\"e2\"")]),
    );
    // A new process: nothing in memory.
    let connector = GitHubConnector::new(
        "github",
        "github.com",
        Arc::clone(&read) as Arc<dyn Transport>,
        Arc::new(Replay::default()),
    );
    let poll = block_on(connector.poll(
        &feed(),
        &FeedState {
            known,
            ..FeedState::default()
        },
        &Unreported,
    ))
    .unwrap();

    assert_eq!(read.sent().len(), before + 1, "only the list");
    assert!(
        poll.entries.iter().all(|entry| entry.keep_stored_item),
        "the stored items stay"
    );
}

/// The listing is reported at once, before any subject is read (#260): the rows show while they
/// are; then each batch of subjects read updates its items.
#[test]
fn the_listing_is_reported_before_the_subjects_are_read() {
    let (connector, read, _) = connector();
    first_round(&read);
    let report = Recorded::default();

    let poll = block_on(connector.poll(&feed(), &FeedState::default(), &report)).unwrap();

    let parts = report.entries.lock().unwrap().clone();
    assert_eq!(parts.len(), 2, "the listing, then one batch");
    let (listing, complete) = &parts[0];
    assert!(complete, "the listing is the feed's every entry");
    assert_eq!(listing.len(), 3);
    assert!(
        listing
            .iter()
            .all(|entry| entry.keep_stored_item && entry.item.state == ItemState::Unknown),
        "as the notifications say, replacing nothing stored"
    );
    assert_eq!(listing[0].item.title, "Add a cache");
    assert_eq!(listing[0].reason, Some(Reason::ReviewRequested));
    let (batch, complete) = &parts[1];
    assert!(!complete);
    let read: Vec<_> = batch
        .iter()
        .map(|entry| (entry.item.key.to_string(), entry.item.state))
        .collect();
    assert_eq!(
        read,
        [
            ("github:github.com/acme/widget!12".to_owned(), ItemState::Open),
            ("github:github.com/acme/widget#7".to_owned(), ItemState::Done),
        ],
        "the gone one stays as listed"
    );
    assert_eq!(*report.progress.lock().unwrap(), [(0, 3), (3, 3)]);
    assert_eq!(poll.entries.len(), 3, "the result still carries every entry");
}

/// One subject failing no longer discards the others (#260): it stays as its notification says,
/// and the next poll lists everything again to read it.
#[test]
fn a_failed_subject_read_keeps_the_other_entries() {
    let (connector, read, _) = connector();
    read.on(
        Method::Get,
        "/notifications",
        ok(fixture!("notifications-1.json"), &[("etag", "\"e1\"")]),
    )
    .on(Method::Get, "/repos/acme/widget/pulls/12", status(502))
    .on(
        Method::Get,
        "/repos/acme/widget/issues/7",
        ok(fixture!("issue-7.json"), &[]),
    );

    let poll = block_on(connector.poll(&feed(), &FeedState::default(), &Unreported)).unwrap();

    let summary: Vec<_> = poll
        .entries
        .iter()
        .map(|entry| (entry.item.title.as_str(), entry.item.state, entry.keep_stored_item))
        .collect();
    assert_eq!(
        summary,
        [
            ("Add a cache", ItemState::Unknown, true),
            ("Crash on start", ItemState::Done, false)
        ]
    );
    assert!(poll.complete);
    assert_eq!(poll.state.etag, None, "no conditional request next time");
}

/// `count` notifications, of issues 1 to `count`.
fn many_notifications(count: u64) -> String {
    let notifications: Vec<_> = (1..=count)
        .map(|number| {
            serde_json::json!({
                "id": number.to_string(),
                "unread": true,
                "reason": "mention",
                "updated_at": "2026-11-30T10:00:00Z",
                "subject": {
                    "title": format!("Issue {number}"),
                    "url": format!("https://api.github.com/repos/acme/widget/issues/{number}"),
                    "type": "Issue"
                },
                "repository": { "full_name": "acme/widget", "html_url": "https://github.com/acme/widget" }
            })
        })
        .collect();
    serde_json::to_string(&notifications).unwrap()
}

fn issue_body(number: u64) -> String {
    serde_json::json!({
        "number": number,
        "title": format!("Issue {number}"),
        "state": "open",
        "html_url": format!("https://github.com/acme/widget/issues/{number}"),
        "user": { "login": "octocat", "type": "User" },
        "updated_at": "2026-11-30T09:00:00Z",
        "labels": [],
        "comments": 0
    })
    .to_string()
}

/// The quota spent half-way stops the subject reads for this round (#260): what was reported is
/// kept by the engine, and the poll fails so that it waits for the quota.
#[test]
fn a_spent_quota_half_way_stops_the_reads_and_keeps_what_was_reported() {
    let (connector, read, _) = connector();
    read.on(Method::Get, "/notifications", ok(&many_notifications(120), &[]));
    for number in 1..=120 {
        let path = format!("/repos/acme/widget/issues/{number}");
        if number == 51 {
            read.on(
                Method::Get,
                &path,
                Response {
                    status: 403,
                    headers: vec![
                        ("x-ratelimit-remaining".into(), "0".into()),
                        ("x-ratelimit-limit".into(), "5000".into()),
                        ("x-ratelimit-reset".into(), "1800000000".into()),
                    ],
                    body: Vec::new(),
                },
            );
        } else {
            read.on(Method::Get, &path, ok(&issue_body(number), &[]));
        }
    }
    let report = Recorded::default();

    let outcome = block_on(connector.poll(&feed(), &FeedState::default(), &report));

    assert!(matches!(outcome, Err(Error::RateLimited { reset_at: Some(_) })));
    let parts = report.entries.lock().unwrap().clone();
    let sizes: Vec<_> = parts
        .iter()
        .map(|(entries, complete)| (entries.len(), *complete))
        .collect();
    assert_eq!(sizes, [(120, true), (50, false)], "the listing, the first batch read");
    assert!(parts[1].0.iter().all(|entry| entry.item.state == ItemState::Open));
    assert_eq!(
        report.progress.lock().unwrap().last(),
        Some(&(50, 120)),
        "only the subjects read count"
    );
    let subjects = read.sent().len() - 1;
    assert!(subjects < 60, "no more reads after the quota is spent: {subjects}");
}

#[test]
fn a_spent_quota_stops_the_poll() {
    let (connector, read, _) = connector();
    read.on(
        Method::Get,
        "/notifications",
        Response {
            status: 403,
            headers: vec![
                ("x-ratelimit-remaining".into(), "0".into()),
                ("x-ratelimit-limit".into(), "5000".into()),
                ("x-ratelimit-reset".into(), "1800000000".into()),
            ],
            body: Vec::new(),
        },
    );
    let outcome = block_on(connector.poll(&feed(), &FeedState::default(), &Unreported));
    assert!(matches!(outcome, Err(Error::RateLimited { reset_at: Some(_) })));
}

/// The network gone half-way stops the subject reads too (#294): no more requests, each waiting
/// for its timeout, and the poll fails so that the engine says it is offline and backs off; what
/// was reported stays.
#[test]
fn the_network_gone_half_way_stops_the_reads_and_fails_the_poll() {
    let (connector, read, _) = connector();
    read.on(Method::Get, "/notifications", ok(&many_notifications(120), &[]));
    for number in 1..=120 {
        let path = format!("/repos/acme/widget/issues/{number}");
        if number == 51 {
            read.unreachable(Method::Get, &path, "VPN down");
        } else {
            read.on(Method::Get, &path, ok(&issue_body(number), &[]));
        }
    }
    let report = Recorded::default();

    let outcome = block_on(connector.poll(&feed(), &FeedState::default(), &report));

    assert!(matches!(outcome, Err(Error::Unreachable(_))), "{outcome:?}");
    let sizes: Vec<_> = report
        .entries
        .lock()
        .unwrap()
        .iter()
        .map(|(entries, complete)| (entries.len(), *complete))
        .collect();
    assert_eq!(sizes, [(120, true), (50, false)], "the listing, the first batch read");
    assert_eq!(report.progress.lock().unwrap().last(), Some(&(50, 120)));
    let subjects = read.sent().len() - 1;
    assert!(subjects < 60, "no more reads once the network is gone: {subjects}");
}

/// A subject the token may not see (a SAML-protected organisation answers 403) is one subject:
/// the others are still read.
#[test]
fn an_unauthorized_subject_does_not_stop_the_others() {
    let (connector, read, _) = connector();
    read.on(
        Method::Get,
        "/notifications",
        ok(fixture!("notifications-1.json"), &[("etag", "\"e1\"")]),
    )
    .on(Method::Get, "/repos/acme/widget/pulls/12", status(401))
    .on(
        Method::Get,
        "/repos/acme/widget/issues/7",
        ok(fixture!("issue-7.json"), &[]),
    );

    let poll = block_on(connector.poll(&feed(), &FeedState::default(), &Unreported)).unwrap();

    assert_eq!(poll.entries[1].item.state, ItemState::Done);
    assert_eq!(poll.state.etag, None);
}

/// Pull request 12 as GitHub serves it: 101 comments, check runs and a commit status.
fn pull_request_routes(read: &Replay) {
    pull_request_routes_with(read, fixture!("graphql-pull-12.json"));
}

/// Pull request 12's routes, `graphql` as GitHub's answer about its merge box.
fn pull_request_routes_with(read: &Replay, graphql: &str) {
    pull_request_routes_of(
        read,
        fixture!("pull-12.json"),
        fixture!("reviews-12.json"),
        Some("[]"),
        graphql,
    );
}

/// Pull request 12's routes: the pull request `pull`, its `reviews`, `graphql` as GitHub's
/// answer about its merge box.
/// The routes of pull request 12: `pull`, its `reviews`, the comments on its code
/// (`review_comments`), and `graphql`'s answer.
fn pull_request_routes_of(read: &Replay, pull: &str, reviews: &str, review_comments: Option<&str>, graphql: &str) {
    let last = r#"<https://api.github.com/repositories/1/issues/12/comments?page=3>; rel="last""#;
    let prev = r#"<https://api.github.com/repositories/1/issues/12/comments?page=2>; rel="prev""#;
    // 101 comments: the last page holds one, so the page before it is read too.
    let comments = |count: usize, from: usize| {
        let comments: Vec<_> = (from..from + count)
            .map(|n| {
                serde_json::json!({
                    "id": 1000 + n,
                    "user": {"login": format!("user{n}"), "type": "User",
                             "avatar_url": format!("https://avatars.githubusercontent.com/u/{n}?v=4")},
                    "body": if n == 100 { serde_json::Value::Null } else { format!("comment {n}").into() },
                    "created_at": "2026-11-30T10:05:00Z"
                })
            })
            .collect();
        serde_json::to_string(&comments).unwrap()
    };
    let page_2 = comments(50, 50);
    let page_3 = comments(1, 100);
    me_routes(read);
    if let Some(review_comments) = review_comments {
        read.on(
            Method::Get,
            "/repos/acme/widget/pulls/12/comments",
            ok(review_comments, &[]),
        );
    }
    read.on(
        Method::Get,
        "/repos/acme/widget/pulls/12",
        ok(pull, &[("etag", "\"p1\"")]),
    )
    .on(Method::Get, "/repos/acme/widget/pulls/12/reviews", ok(reviews, &[]))
    .on(Method::Get, "/repos/acme/widget", ok(fixture!("repo.json"), &[]))
    .on(
        Method::Get,
        "/repos/acme/widget/issues/12/comments",
        ok("[]", &[("link", last)]),
    )
    .on(
        Method::Get,
        "/repositories/1/issues/12/comments?page=3",
        ok(&page_3, &[("link", prev)]),
    )
    .on(
        Method::Get,
        "/repositories/1/issues/12/comments?page=2",
        ok(&page_2, &[]),
    )
    .on(
        Method::Get,
        "/repos/acme/widget/commits/abc123/check-runs",
        ok(fixture!("check-runs.json"), &[("etag", "W/\"r1\"")]),
    )
    // `test` runs: its run's jobs give its steps.
    .on(
        Method::Get,
        "/repos/acme/widget/actions/runs/900/jobs",
        ok(fixture!("run-900-jobs.json"), &[]),
    )
    .on(
        Method::Get,
        "/repos/acme/widget/commits/abc123/status",
        ok(
            r#"{"statuses": [{"context": "ci/legacy", "state": "pending", "target_url": null,
                "created_at": "2026-11-30T10:00:00Z", "updated_at": "2026-11-30T10:00:00Z"}]}"#,
            &[("etag", "\"s1\"")],
        ),
    )
    .on(Method::Post, "/graphql", ok(graphql, &[]))
    .on(
        Method::Get,
        "/repos/acme/widget/issues/12/timeline",
        ok(fixture!("timeline-12.json"), &[]),
    );
}

/// Who the token is, and its teams: `core` of the repository's organisation, and a team of
/// the same name elsewhere.
fn me_routes(read: &Replay) {
    read.on(Method::Get, "/user", ok(r#"{"login": "Me", "type": "User"}"#, &[]))
        .on(
            Method::Get,
            "/user/teams",
            ok(
                r#"[{"slug": "core", "organization": {"login": "Acme"}},
                    {"slug": "docs", "organization": {"login": "elsewhere"}}]"#,
                &[],
            ),
        );
}

/// Each review of `sections`: who, their verdict, whether it is the user's, whether out of date.
fn reviews_in(sections: &[Section]) -> Vec<(String, ReviewState, bool, bool)> {
    sections
        .iter()
        .find_map(|section| match section {
            Section::Reviews(reviews) => Some(
                reviews
                    .reviewers
                    .iter()
                    .map(|review| (review.reviewer.clone(), review.state, review.mine, review.outdated))
                    .collect(),
            ),
            _ => None,
        })
        .expect("a reviews section")
}

#[test]
fn reviews_asked_of_me_or_of_a_team_of_mine_are_mine_and_older_ones_outdated() {
    let (connector, read, _) = connector();
    pull_request_routes(&read);

    let Fetched::Fresh { value: sections, .. } = block_on(connector.details(&pull(12), None)).unwrap() else {
        panic!("details are always read");
    };

    assert_eq!(
        reviews_in(&sections),
        [
            ("alice".to_owned(), ReviewState::Approved, false, false),
            // Given on an earlier head commit: pushed since.
            ("bob".to_owned(), ReviewState::ChangesRequested, false, true),
            // Asked again after commenting: the request replaces the comment.
            ("me".to_owned(), ReviewState::Requested, true, true),
            ("@core".to_owned(), ReviewState::Requested, true, false),
        ]
    );

    // Asked once per connection: the next read asks nobody who the user is.
    pull_request_routes(&read);
    let before = read.sent().len();
    block_on(connector.details(&pull(12), None)).unwrap();
    let paths: Vec<_> = read
        .sent()
        .into_iter()
        .skip(before)
        .map(|request| request.path)
        .collect();
    assert!(
        !paths.iter().any(|path| path.starts_with("/user")),
        "who the user is, and their teams, are kept"
    );
    assert_eq!(block_on(connector.login()).unwrap(), "Me");
}

/// Pull request 12 asking for no one but `teams`, read once: its reviews.
fn reviews_with_teams(
    connector: &GitHubConnector,
    read: &Replay,
    teams: serde_json::Value,
) -> Vec<(String, ReviewState, bool, bool)> {
    reviews_with(connector, read, |body| body["requested_teams"] = teams)
}

/// Pull request 12 asking for no one, as `edit` changes it, read once: its reviews.
fn reviews_with(
    connector: &GitHubConnector,
    read: &Replay,
    edit: impl FnOnce(&mut serde_json::Value),
) -> Vec<(String, ReviewState, bool, bool)> {
    let mut body: serde_json::Value = serde_json::from_str(fixture!("pull-12.json")).unwrap();
    body["requested_reviewers"] = serde_json::json!([]);
    body["requested_teams"] = serde_json::json!([]);
    edit(&mut body);
    // Recorded before the usual routes: it answers first.
    read.on(Method::Get, "/repos/acme/widget/pulls/12", ok(&body.to_string(), &[]));
    pull_request_routes(read);
    let Fetched::Fresh { value: sections, .. } = block_on(connector.details(&pull(12), None)).unwrap() else {
        panic!("details are always read");
    };
    reviews_in(&sections)
}

#[test]
fn a_team_of_another_organisation_or_one_i_reviewed_for_is_not_pending_on_me() {
    let (connector, read, _) = connector();

    let reviews = reviews_with_teams(
        &connector,
        &read,
        serde_json::json!([{"slug": "core"}, {"slug": "docs"}]),
    );

    assert_eq!(
        reviews[2..],
        [
            ("me".to_owned(), ReviewState::Commented, true, false),
            ("@core".to_owned(), ReviewState::Requested, false, false),
            ("@docs".to_owned(), ReviewState::Requested, false, false),
        ],
        "I reviewed already, for core; docs is another organisation's team"
    );
}

#[test]
fn my_team_asked_on_my_own_pull_request_is_not_pending_on_me() {
    let (connector, read, _) = connector();
    // No review yet: recorded before the usual routes, it answers first.
    read.on(Method::Get, "/repos/acme/widget/pulls/12/reviews", ok("[]", &[]));

    let reviews = reviews_with(&connector, &read, |body| {
        body["user"] = serde_json::json!({"login": "me", "type": "User"});
        body["requested_teams"] = serde_json::json!([{"slug": "core"}]);
    });

    assert_eq!(
        reviews.last().unwrap(),
        &("@core".to_owned(), ReviewState::Requested, false, false),
        "CODEOWNERS asked my team on my own change"
    );
}

#[test]
fn a_dismissed_or_out_of_date_review_of_mine_leaves_my_team_asked() {
    for (state, commit) in [("DISMISSED", "abc123"), ("APPROVED", "old456")] {
        let (connector, read, _) = connector();
        let mine = serde_json::json!([{"id": 701, "user": {"login": "me", "type": "User"}, "state": state, "body": "",
            "submitted_at": "2026-11-24T08:00:00Z", "commit_id": commit}]);
        // Recorded before the usual routes: it answers first.
        read.on(
            Method::Get,
            "/repos/acme/widget/pulls/12/reviews",
            ok(&mine.to_string(), &[]),
        );

        let reviews = reviews_with_teams(&connector, &read, serde_json::json!([{"slug": "core"}]));

        assert_eq!(
            reviews.last().unwrap(),
            &("@core".to_owned(), ReviewState::Requested, true, false),
            "{state} on {commit}"
        );
    }
}

#[test]
fn teams_the_token_may_not_list_may_all_be_mine() {
    let (connector, read, _) = connector();
    // Without `read:org`, GitHub refuses the teams: a team asked may be the user's.
    read.on(
        Method::Get,
        "/user",
        ok(r#"{"login": "someone-else", "type": "User"}"#, &[]),
    )
    .on(Method::Get, "/user/teams", status(403));

    let reviews = reviews_with_teams(&connector, &read, serde_json::json!([{"slug": "docs"}]));

    assert_eq!(
        reviews.last().unwrap(),
        &("@docs".to_owned(), ReviewState::Requested, true, false)
    );
}

/// Pull request 12's details read once: what identifies them.
fn read_pull_request(connector: &GitHubConnector, read: &Replay) -> Validator {
    pull_request_routes(read);
    let Fetched::Fresh { validator, .. } = block_on(connector.details(&pull(12), None)).unwrap() else {
        panic!("details are always read without a validator");
    };
    validator.expect("the ETags of the pull request and of its head's checks")
}

/// The requests sent after the first `skip`: each path, with the `ETag` it was conditional on.
fn sent_after(read: &Replay, skip: usize) -> Vec<(String, Option<String>)> {
    read.sent()
        .into_iter()
        .skip(skip)
        .map(|request| (request.path, request.etag))
        .collect()
}

#[test]
fn unchanged_pull_request_details_cost_three_conditional_requests() {
    let (connector, read, _) = connector();
    let validator = read_pull_request(&connector, &read);
    let before = read.sent().len();
    read.on(Method::Get, "/repos/acme/widget/pulls/12", status(304))
        .on(Method::Get, "/repos/acme/widget/commits/abc123/check-runs", status(304))
        .on(Method::Get, "/repos/acme/widget/commits/abc123/status", status(304));

    let fetched = block_on(connector.details(&pull(12), Some(&validator))).unwrap();

    assert_eq!(fetched, Fetched::Unchanged);
    let mut sent = sent_after(&read, before);
    sent.sort();
    let etag = |etag: &str| Some(etag.to_owned());
    assert_eq!(
        sent,
        [
            (
                "/repos/acme/widget/commits/abc123/check-runs".to_owned(),
                etag("W/\"r1\"")
            ),
            ("/repos/acme/widget/commits/abc123/status".to_owned(), etag("\"s1\"")),
            ("/repos/acme/widget/pulls/12".to_owned(), etag("\"p1\"")),
        ],
        "each conditional on what was read: a 304 costs no quota"
    );
}

#[test]
fn checks_that_changed_read_the_details_again() {
    let (connector, read, _) = connector();
    let validator = read_pull_request(&connector, &read);
    let before = read.sent().len();
    read.on(Method::Get, "/repos/acme/widget/pulls/12", status(304))
        .on(
            Method::Get,
            "/repos/acme/widget/commits/abc123/check-runs",
            ok(fixture!("check-runs.json"), &[("etag", "W/\"r2\"")]),
        )
        .on(Method::Get, "/repos/acme/widget/commits/abc123/status", status(304));
    pull_request_routes(&read);

    let Fetched::Fresh { value, validator: next } = block_on(connector.details(&pull(12), Some(&validator))).unwrap()
    else {
        panic!("the checks changed");
    };

    assert!(
        value
            .iter()
            .any(|section| matches!(section, Section::Checks(checks) if checks.len() == 3))
    );
    assert!(next.is_some());
    let full: Vec<_> = sent_after(&read, before + 3);
    assert!(
        full.iter().all(|(_, etag)| etag.is_none()),
        "then read in full: {full:?}"
    );
}

#[test]
fn an_unchanged_issue_costs_one_conditional_request() {
    let (connector, read, _) = connector();
    read.on(
        Method::Get,
        "/repos/acme/widget/issues/7",
        ok(fixture!("issue-7.json"), &[("etag", "\"i1\"")]),
    )
    .on(Method::Get, "/repos/acme/widget/issues/7/comments", ok("[]", &[]))
    .on(Method::Get, "/repos/acme/widget/issues/7/timeline", ok("[]", &[]))
    .on(Method::Get, "/user", ok(r#"{"login": "Me", "type": "User"}"#, &[]))
    .on(Method::Get, "/user/teams", ok("[]", &[]))
    .on(
        Method::Post,
        "/graphql",
        ok(
            r#"{"data": {"repository": {"issue": {"closedByPullRequestsReferences": {"nodes": []}}}}}"#,
            &[],
        ),
    )
    .on(Method::Get, "/repos/acme/widget/issues/7", status(304));
    let key = ItemKey::issue("github", "github.com", "acme/widget", 7);
    let Fetched::Fresh { validator, .. } = block_on(connector.details(&key, None)).unwrap() else {
        panic!("read without a validator");
    };
    let before = read.sent().len();

    let fetched = block_on(connector.details(&key, validator.as_ref())).unwrap();

    assert_eq!(fetched, Fetched::Unchanged);
    assert_eq!(
        sent_after(&read, before),
        [("/repos/acme/widget/issues/7".to_owned(), Some("\"i1\"".to_owned()))]
    );
}

#[test]
fn open_pull_requests_that_need_me_are_read_in_the_background() {
    let (connector, read, _) = connector();
    first_round(&read);
    let poll = block_on(connector.poll(&feed(), &FeedState::default(), &Unreported)).unwrap();
    let pull_request = poll
        .entries
        .iter()
        .find(|entry| entry.item.item_type == gargouille_model::ItemType::PullRequest)
        .unwrap()
        .item
        .clone();
    let issue = poll
        .entries
        .iter()
        .find(|entry| entry.item.item_type == gargouille_model::ItemType::Issue)
        .unwrap()
        .item
        .clone();
    let with = |state| gargouille_model::Item {
        state,
        ..pull_request.clone()
    };

    let reads = |item: &gargouille_model::Item, care| connector.reads_in_background(item, Some(care));
    assert!(reads(&with(ItemState::Open), Care::NeedsMe));
    assert!(reads(&with(ItemState::Draft), Care::NeedsMe));
    assert!(!reads(&with(ItemState::Open), Care::Later));
    assert!(!reads(&with(ItemState::Merged), Care::NeedsMe));
    let issue = gargouille_model::Item {
        state: ItemState::Open,
        ..issue
    };
    assert!(!reads(&issue, Care::NeedsMe), "an issue: only when opened");
}

#[test]
fn a_pull_request_has_facts_merge_box_reviews_checks_and_comments() {
    let (connector, read, _) = connector();
    pull_request_routes(&read);

    let Fetched::Fresh { value: sections, .. } = block_on(connector.details(&pull(12), None)).unwrap() else {
        panic!("details are always read");
    };

    let [
        Section::Description(description),
        Section::Facts(facts),
        Section::Changes(changes),
        Section::Merge(merge),
        Section::Reviews(reviews),
        Section::Checks(checks),
        Section::Discussion(discussion),
        Section::Events(_),
    ] = sections.as_slice()
    else {
        panic!("unexpected sections: {sections:#?}");
    };
    let comments = &discussion.comments;
    assert_eq!(
        discussion.total,
        Some(108),
        "all of them as GitHub counts them: 101 comments and 7 on the code"
    );
    assert_eq!(description, "", "a null body is an empty description");
    let facts: Vec<_> = facts.iter().map(|fact| (fact.label.as_str(), fact.branch)).collect();
    assert_eq!(
        facts,
        [("base", Some(Branch::Base)), ("head", Some(Branch::Head))],
        "the changes are counted, not written; each branch said as such"
    );
    assert_eq!((changes.added, changes.removed, changes.files), (120, 4, 3));
    assert!(matches!(merge.status, MergeStatus::Blocked(_)));
    assert!(!merge.can_merge);
    assert_eq!(merge.methods, [MergeMethod::Rebase, MergeMethod::Squash]);
    assert_eq!(merge.head_sha, "abc123");
    let reviews: Vec<_> = reviews
        .reviewers
        .iter()
        .map(|review| (review.reviewer.as_str(), review.state))
        .collect();
    assert_eq!(
        reviews,
        [
            ("alice", ReviewState::Approved),
            ("bob", ReviewState::ChangesRequested),
            ("me", ReviewState::Requested),
            ("@core", ReviewState::Requested),
        ]
    );
    assert_eq!(checks[1].status, CheckStatus::InProgress);
    assert_eq!(
        (checks[1].run_id.as_deref(), checks[1].job_id.as_deref()),
        (Some("900"), Some("902"))
    );
    assert_eq!(comments.len(), 50, "the latest 50, across the last two pages");
    assert_eq!(
        (comments[0].author.as_str(), comments[49].author.as_str()),
        ("user51", "user100")
    );
    assert_eq!(comments[49].body, "", "a null comment body");
    assert_eq!(
        (comments[0].id.as_str(), comments[49].id.as_str()),
        ("1051", "1100"),
        "each known by GitHub's id, not by who and when (all in the same second here)"
    );
    assert_eq!(
        comments[0].avatar.as_deref(),
        Some("https://avatars.githubusercontent.com/u/51?v=4")
    );
    let avatars: Vec<_> = reviews_avatars(&sections);
    assert_eq!(
        avatars,
        [
            Some("https://avatars.githubusercontent.com/u/1001?v=4"),
            Some("https://avatars.githubusercontent.com/u/1002?v=4"),
            Some("https://avatars.githubusercontent.com/u/1003?v=4"),
            None,
        ],
        "a person's picture, none for a team"
    );
    assert_eq!(
        (checks.len(), checks[2].name.as_str(), checks[2].status),
        (3, "ci/legacy", CheckStatus::InProgress),
        "commit statuses are checks too"
    );

    assert!(connector.live(&pull(12), &sections).is_some(), "a check is running");
}

/// Pull request 12's routes with reviews of every kind (#885): commented with a body and
/// comments on the code, changes asked with none but one on the code, a bare approval, a pending
/// review, and a reply in a thread on the code (GitHub makes a review of each).
fn reviewed_pull_routes(read: &Replay) {
    let reviews = r#"[
      {"id": 501, "user": {"login": "alice", "type": "User"}, "state": "APPROVED", "body": "",
       "submitted_at": "2026-12-01T08:00:00Z", "commit_id": "abc123"},
      {"id": 502, "user": {"login": "benoitf", "type": "User", "avatar_url": "https://avatars.githubusercontent.com/u/7?v=4"},
       "state": "COMMENTED", "body": "A few things on the parser.",
       "submitted_at": "2026-12-01T09:00:00Z", "commit_id": "abc123"},
      {"id": 503, "user": {"login": "bob", "type": "User"}, "state": "CHANGES_REQUESTED", "body": null,
       "submitted_at": "2026-12-01T10:00:00Z", "commit_id": "abc123"},
      {"id": 504, "user": {"login": "carol", "type": "User"}, "state": "PENDING", "body": "draft",
       "commit_id": "abc123"},
      {"id": 505, "user": {"login": "benoitf", "type": "User"}, "state": "COMMENTED", "body": "",
       "submitted_at": "2026-12-01T11:00:00Z", "commit_id": "abc123"}
    ]"#;
    let on_code = r#"[
      {"id": 9001, "pull_request_review_id": 502, "user": {"login": "benoitf", "type": "User"},
       "body": "off by one", "created_at": "2026-12-01T09:00:00Z"},
      {"id": 9002, "pull_request_review_id": 502, "user": {"login": "benoitf", "type": "User"},
       "body": "and here", "created_at": "2026-12-01T09:00:00Z"},
      {"id": 9003, "pull_request_review_id": 503, "user": {"login": "bob", "type": "User"},
       "body": "needs a test", "created_at": "2026-12-01T10:00:00Z"},
      {"id": 9004, "pull_request_review_id": 505, "in_reply_to_id": 9003, "user": {"login": "benoitf", "type": "User"},
       "body": "agreed", "created_at": "2026-12-01T11:00:00Z"}
    ]"#;
    pull_request_routes_of(
        read,
        fixture!("pull-12.json"),
        reviews,
        Some(on_code),
        fixture!("graphql-pull-12.json"),
    );
}

/// A review that says something (its body) or comments on the code is in the Discussion, as its
/// reviewer's entry among the comments, by when it was given: its body, its verdict, and how many
/// comments on the code it holds. A bare approval says nothing more than Reviews does.
#[test]
fn a_review_with_a_body_or_comments_on_the_code_is_in_the_discussion() {
    let (connector, read, _) = connector();
    reviewed_pull_routes(&read);

    let Fetched::Fresh { value: sections, .. } = block_on(connector.details(&pull(12), None)).unwrap() else {
        panic!("details are always read");
    };
    let Some(discussion) = sections.iter().find_map(|section| match section {
        Section::Discussion(discussion) => Some(discussion),
        _ => None,
    }) else {
        panic!("a discussion: {sections:#?}");
    };
    let comments = &discussion.comments;
    assert_eq!(comments.len(), 50, "the latest 50, reviews among them");
    let last: Vec<_> = comments[48..]
        .iter()
        .map(|comment| {
            (
                comment.id.as_str(),
                comment.author.as_str(),
                comment.body.as_str(),
                comment.review,
            )
        })
        .collect();
    assert_eq!(
        last,
        [
            (
                "review-502",
                "benoitf",
                "A few things on the parser.",
                Some(CommentReview {
                    state: ReviewState::Commented,
                    on_code: 2
                })
            ),
            (
                "review-503",
                "bob",
                "",
                Some(CommentReview {
                    state: ReviewState::ChangesRequested,
                    on_code: 1
                })
            ),
        ],
        "after the comments said before them; alice's bare approval, carol's pending review and \
         benoitf's reply in a thread on the code (GitHub makes a review of each) are not"
    );
    let asked = read.sent();
    let on_code = asked
        .iter()
        .find(|request| request.path.ends_with("/pulls/12/comments"))
        .expect("the comments on the code are read");
    let query = |name: &str| {
        on_code
            .query
            .iter()
            .find(|(asked, _)| asked == name)
            .map(|(_, value)| value.as_str())
    };
    assert_eq!(
        (query("sort"), query("direction")),
        (Some("created"), Some("desc")),
        "the newest first: what a cap on pages leaves out is the oldest"
    );
    assert_eq!(
        comments[48].avatar.as_deref(),
        Some("https://avatars.githubusercontent.com/u/7?v=4")
    );
    assert!(
        comments[..48].iter().all(|comment| comment.review.is_none()),
        "comments are comments"
    );
}

/// A pull request with no comments on its code: they are not asked for.
#[test]
fn a_pull_request_without_comments_on_its_code_does_not_ask_for_them() {
    let (connector, read, _) = connector();
    let answer = fixture!("pull-12.json").replace("\"review_comments\": 7", "\"review_comments\": 0");
    assert_ne!(answer, fixture!("pull-12.json"));
    // No route for them: asked, the replay panics.
    pull_request_routes_of(
        &read,
        &answer,
        fixture!("reviews-12.json"),
        None,
        fixture!("graphql-pull-12.json"),
    );
    assert!(block_on(connector.details(&pull(12), None)).is_ok());
}

/// The events of `sections`, each as (who, by the user, what).
fn events_in(sections: &[Section]) -> Vec<(String, bool, Happened)> {
    sections
        .iter()
        .find_map(|section| match section {
            Section::Events(events) => Some(events),
            _ => None,
        })
        .expect("an events section")
        .iter()
        .map(|event| (event.actor.clone(), event.by_me, event.what.clone()))
        .collect()
}

#[test]
fn a_pull_requests_events_come_from_its_timeline_oldest_first() {
    let (connector, read, _) = connector();
    pull_request_routes(&read);

    let Fetched::Fresh { value: sections, .. } = block_on(connector.details(&pull(12), None)).unwrap() else {
        panic!("details are always read");
    };

    let ada = || "ada".to_owned();
    assert_eq!(
        events_in(&sections),
        [
            (
                ada(),
                false,
                Happened::Labelled {
                    label: "performance".into()
                }
            ),
            (
                ada(),
                false,
                Happened::ReviewRequested {
                    reviewer: "Me".into(),
                    of_me: true
                }
            ),
            (
                ada(),
                false,
                Happened::ReviewRequested {
                    reviewer: "@core".into(),
                    of_me: true
                }
            ),
            (
                "me".to_owned(),
                true,
                Happened::Reviewed {
                    verdict: ReviewState::Approved
                }
            ),
            ("Ada Lovelace".to_owned(), false, Happened::Pushed { commits: 2 }),
            (ada(), false, Happened::ForcePushed),
            (
                ada(),
                false,
                Happened::Assigned {
                    assignee: "ada".into(),
                    to_me: false
                }
            ),
            (
                ada(),
                false,
                Happened::Renamed {
                    from: "Cache".into(),
                    to: "Add a cache".into()
                }
            ),
            (ada(), false, Happened::MarkedReady),
            (String::new(), false, Happened::Unlabelled { label: "wip".into() }),
        ],
        "comments are the discussion's, a review only commenting too; a push is its commits together"
    );
    let timeline = read
        .sent()
        .into_iter()
        .find(|request| request.path == "/repos/acme/widget/issues/12/timeline")
        .expect("the timeline is read");
    assert_eq!(timeline.query, [("per_page".to_owned(), "100".to_owned())]);
}

#[test]
fn a_team_asked_is_the_users_only_when_their_teams_say_so() {
    let teams_asked = r#"[
        {"event": "review_requested", "actor": {"login": "ada"}, "requested_team": {"slug": "core"},
         "created_at": "2026-11-25T09:00:00Z"},
        {"event": "review_requested", "actor": {"login": "ada"}, "requested_team": {"slug": "security"},
         "created_at": "2026-11-25T09:01:00Z"}]"#;
    let asked = |sections: &[Section]| -> Vec<(String, bool)> {
        events_in(sections)
            .into_iter()
            .filter_map(|(_, _, what)| match what {
                Happened::ReviewRequested { reviewer, of_me } => Some((reviewer, of_me)),
                _ => None,
            })
            .collect()
    };
    // Their teams known: `core` of Acme is theirs, `security` is not.
    let (source, read, _) = connector();
    read.on(
        Method::Get,
        "/repos/acme/widget/issues/12/timeline",
        ok(teams_asked, &[]),
    );
    pull_request_routes(&read);
    let Fetched::Fresh { value, .. } = block_on(source.details(&pull(12), None)).unwrap() else {
        panic!("details are always read");
    };
    assert_eq!(
        asked(&value),
        [("@core".to_owned(), true), ("@security".to_owned(), false)]
    );
    // Their teams unknown (a token that may not list them): no team is said to be theirs.
    let (source, read, _) = connector();
    read.on(
        Method::Get,
        "/repos/acme/widget/issues/12/timeline",
        ok(teams_asked, &[]),
    )
    .on(Method::Get, "/user/teams", status(404));
    pull_request_routes(&read);
    let Fetched::Fresh { value, .. } = block_on(source.details(&pull(12), None)).unwrap() else {
        panic!("details are always read");
    };
    assert_eq!(
        asked(&value),
        [("@core".to_owned(), false), ("@security".to_owned(), false)]
    );
}

#[test]
fn the_latest_events_of_a_long_timeline_are_read_from_its_last_pages() {
    let (connector, read, _) = connector();
    let last = r#"<https://api.github.com/repositories/1/issues/12/timeline?page=3>; rel="last""#;
    let prev = r#"<https://api.github.com/repositories/1/issues/12/timeline?page=2>; rel="prev""#;
    let labels = |from: u32, count: u32| {
        let events: Vec<_> = (from..from + count)
            .map(|n| {
                serde_json::json!({"event": "labeled", "actor": {"login": "ada"}, "label": {"name": format!("l{n}")},
                                   "created_at": format!("2026-11-{:02}T10:{:02}:00Z", 1 + n / 60, n % 60)})
            })
            .collect();
        serde_json::to_string(&events).unwrap()
    };
    // Recorded before the usual routes: these answer first.
    read.on(
        Method::Get,
        "/repos/acme/widget/issues/12/timeline",
        ok("[]", &[("link", last)]),
    )
    .on(
        Method::Get,
        "/repositories/1/issues/12/timeline?page=3",
        ok(&labels(100, 5), &[("link", prev)]),
    )
    .on(
        Method::Get,
        "/repositories/1/issues/12/timeline?page=2",
        ok(&labels(0, 100), &[]),
    );
    pull_request_routes(&read);

    let Fetched::Fresh { value: sections, .. } = block_on(connector.details(&pull(12), None)).unwrap() else {
        panic!("details are always read");
    };

    let events = events_in(&sections);
    assert_eq!(events.len(), gargouille_model::LATEST_EVENTS);
    assert_eq!(events[0].2, Happened::Labelled { label: "l85".into() });
    assert_eq!(events[19].2, Happened::Labelled { label: "l104".into() });
}

/// Each reviewer's picture, in order.
fn reviews_avatars(sections: &[Section]) -> Vec<Option<&str>> {
    sections
        .iter()
        .find_map(|section| match section {
            Section::Reviews(reviews) => Some(
                reviews
                    .reviewers
                    .iter()
                    .map(|review| review.avatar.as_deref())
                    .collect(),
            ),
            _ => None,
        })
        .unwrap_or_default()
}

#[test]
fn done_deletes_the_notification_thread_with_the_write_token() {
    let (connector, read, write) = connector();
    first_round(&read);
    let poll = block_on(connector.poll(&feed(), &FeedState::default(), &Unreported)).unwrap();
    assert_eq!(poll.entries[0].thread.as_deref(), Some("101"));
    assert!(
        connector
            .actions(&poll.entries[0].item, &[])
            .contains(&Action::MarkDone)
    );
    write.on(Method::Delete, "/notifications/threads/101", status(205));

    let target = |thread: Option<&str>| Target {
        key: pull(12),
        thread: thread.map(str::to_owned),
    };
    block_on(connector.perform(&target(Some("101")), &Action::MarkDone)).unwrap();

    assert_eq!(write.sent().len(), 1);
    assert!(matches!(
        block_on(connector.perform(&target(None), &Action::MarkDone)),
        Err(Error::NotFound)
    ));
}

/// A connection without an account (`auth = "none"`) has nobody to ask about: the check says so
/// without asking (#60), where asking would be refused.
#[test]
fn a_connection_without_an_account_is_not_asked_who_it_is() {
    let (connector, read, write) = connector();
    read.on(Method::Get, "/user", status(401));
    let connector = connector.without_account();

    let outcome = block_on(connector.account());

    assert!(
        matches!(&outcome, Err(Error::Unauthorized(said)) if said.contains("no account")),
        "{outcome:?}"
    );
    assert!(read.sent().is_empty() && write.sent().is_empty(), "nothing is asked");
}

/// The account of a token answering `GET /user` with `scopes` in `X-OAuth-Scopes` (none: no
/// header, a fine-grained token).
fn account_with(scopes: Option<&str>) -> Account {
    let headers: Vec<(&str, &str)> = scopes.map(|scopes| ("x-oauth-scopes", scopes)).into_iter().collect();
    let (github, read, _) = connector();
    read.on(Method::Get, "/user", ok(r#"{"login": "me", "type": "User"}"#, &headers));
    block_on(github.account()).unwrap()
}

#[test]
fn a_classic_token_with_repo_reads_and_writes() {
    let account = account_with(Some("repo, read:org"));
    assert_eq!(account.login, "me");
    assert_eq!(account.scopes, Scopes::Listed(vec!["repo".into(), "read:org".into()]));
    assert!(account.can_read());
    assert_eq!(account.can_write(), Some(true));
    assert!(account.missing_to_read.is_empty() && account.missing_to_write.is_empty());
}

#[test]
fn a_classic_token_without_repo_reads_only_and_says_what_it_lacks() {
    let account = account_with(Some("notifications, read:org"));
    assert!(account.can_read());
    assert_eq!(account.can_write(), Some(false));
    assert_eq!(account.missing_to_write, ["repo"]);
    // public_repo acts on public repositories: enough to write.
    assert_eq!(account_with(Some("notifications, public_repo")).can_write(), Some(true));
}

#[test]
fn a_write_token_needs_what_marking_done_needs_too() {
    // Done deletes the notification's thread: `notifications` (or `repo`), whatever reads.
    let account = account_with(Some("public_repo"));
    assert_eq!(account.missing_to_write, ["notifications"]);
    assert_eq!(account.can_write(), Some(false));
    assert!(
        account_with(Some("repo")).missing_to_write.is_empty(),
        "repo covers both"
    );
}

#[test]
fn a_classic_token_without_any_scope_neither_reads_nor_writes() {
    let account = account_with(Some(""));
    assert_eq!(account.scopes, Scopes::Listed(Vec::new()));
    assert!(!account.can_read());
    assert_eq!(account.can_write(), Some(false), "not \"can write\"");
    assert_eq!(account.missing_to_read, ["notifications"]);
    assert_eq!(account.missing_to_write, ["repo"]);
}

#[test]
fn a_fine_grained_token_lists_no_scopes_and_is_not_guessed() {
    let account = account_with(None);
    assert_eq!(account.scopes, Scopes::FineGrained);
    assert_eq!(
        account.cannot_read,
        [FeedLimit {
            feed: "notifications".into(),
            why: "GitHub notifications need a classic token or your gh login".into(),
        }],
        "GitHub's notifications refuse fine-grained tokens"
    );
    assert_eq!(account.can_write(), None, "it does not say");
    assert!(account.missing_to_read.is_empty() && account.missing_to_write.is_empty());
}

#[test]
fn the_account_is_asked_with_the_read_token_only() {
    let (github, read, write) = connector();
    read.on(
        Method::Get,
        "/user",
        ok(r#"{"login": "me", "type": "User"}"#, &[("x-oauth-scopes", "repo")]),
    );
    block_on(github.account()).unwrap();
    assert!(
        write.sent().is_empty(),
        "a write token is checked through a connector of its own"
    );
    assert!(GitHub.writes(), "the settings offer a write token");
}

#[test]
fn only_github_links_are_ours() {
    let linked = |url| GitHub.parse_link(url).map(|link| link.key);
    assert_eq!(
        linked("https://github.com/acme/widget/pull/12/files#diff"),
        Some(pull(12))
    );
    assert_eq!(linked("https://GitHub.com/acme/widget/pull/12"), Some(pull(12)));
    assert_eq!(
        linked("https://acme.ghe.com/acme/widget/issues/7"),
        Some(ItemKey::issue("github", "acme.ghe.com", "acme/widget", 7))
    );
    for other in [
        "https://github.com/acme/widget/tree/main",
        "https://gitlab.com/acme/widget/issues/7",
        "https://github.com//widget/issues/7",
        "http://github.com/acme/widget/issues/7",
    ] {
        assert_eq!(GitHub.parse_link(other), None, "{other}");
    }
}

#[test]
fn each_kind_of_github_has_its_api_base() {
    assert_eq!(api_base("github.com"), "https://api.github.com");
    assert_eq!(api_base("acme.ghe.com"), "https://api.acme.ghe.com");
    assert_eq!(api_base("ghe.acme.com"), "https://ghe.acme.com/api/v3");
}

struct NoTokens;

impl Secrets for NoTokens {
    fn token(&self, _connection: &str, _usage: TokenUse) -> Option<String> {
        None
    }
}

#[test]
fn a_token_connection_without_a_token_does_not_connect() {
    let mut connection: ConnectionConfig =
        serde_json::from_value(serde_json::json!({"id": "github", "kind": "github", "url": "https://github.com"}))
            .unwrap();
    assert!(matches!(
        GitHub.connect(&connection, &NoTokens),
        Err(Error::Unauthorized(_))
    ));
    connection.auth = Auth::None;
    assert!(GitHub.connect(&connection, &NoTokens).is_ok());
    connection.url = "http://github.com".into();
    assert!(GitHub.connect(&connection, &NoTokens).is_err(), "no plain HTTP");
    connection.url = "https://GitHub.com".into();
    assert!(GitHub.connect(&connection, &NoTokens).is_ok());
}

#[test]
fn an_issue_has_its_description_and_comments() {
    let (connector, read, _) = connector();
    read.on(
        Method::Get,
        "/repos/acme/widget/issues/7",
        ok(
            r#"{"title": "Crash", "state": "open", "html_url": "https://github.com/acme/widget/issues/7",
              "user": null, "updated_at": "2026-11-02T08:00:00Z", "labels": null, "body": "It crashes.",
              "comments": 2}"#,
            &[],
        ),
    )
    .on(Method::Get, "/repos/acme/widget/issues/7/comments", ok("[]", &[]))
    .on(Method::Get, "/repos/acme/widget/issues/7/timeline", ok("[]", &[]))
    .on(Method::Get, "/user", ok(r#"{"login": "Me", "type": "User"}"#, &[]))
    .on(Method::Get, "/user/teams", ok("[]", &[]))
    .on(
        Method::Post,
        "/graphql",
        ok(
            r#"{"data": {"repository": {"issue": {"closedByPullRequestsReferences": {"nodes": [
                {"number": 12, "repository": {"nameWithOwner": "acme/widget"}},
                {"number": 3, "repository": {"nameWithOwner": "acme/docs"}}]}}}}}"#,
            &[],
        ),
    );
    let key = ItemKey::issue("github", "github.com", "acme/widget", 7);

    let Fetched::Fresh { value: sections, .. } = block_on(connector.details(&key, None)).unwrap() else {
        panic!("details are always read");
    };

    assert_eq!(
        sections,
        [
            Section::Description("It crashes.".into()),
            Section::Links(vec![
                Link {
                    relation: Relation::ClosedBy,
                    key: pull(12),
                },
                Link {
                    relation: Relation::ClosedBy,
                    key: ItemKey::change("github", "github.com", "acme/docs", 3),
                },
            ]),
            Section::Discussion(Discussion {
                comments: Vec::new(),
                total: Some(2),
            }),
            Section::Events(Vec::new()),
        ]
    );
    let query = read
        .sent()
        .into_iter()
        .find(|request| request.path == "/graphql")
        .unwrap();
    assert_eq!(
        query.body.as_ref().unwrap()["variables"],
        serde_json::json!({"owner": "acme", "name": "widget", "number": 7})
    );
}

#[test]
fn an_issues_events_say_what_was_done_to_the_user() {
    let (connector, read, _) = connector();
    read.on(
        Method::Get,
        "/repos/acme/widget/issues/7",
        ok(
            r#"{"title": "Crash", "state": "open", "html_url": "https://github.com/acme/widget/issues/7",
              "user": null, "updated_at": "2026-11-02T08:00:00Z", "labels": null, "body": "", "comments": 0}"#,
            &[],
        ),
    )
    .on(Method::Get, "/repos/acme/widget/issues/7/comments", ok("[]", &[]))
    .on(
        Method::Get,
        "/repos/acme/widget/issues/7/timeline",
        ok(
            r#"[{"event": "closed", "actor": {"login": "grace"}, "created_at": "2026-11-01T08:00:00Z"},
                {"event": "reopened", "actor": {"login": "me"}, "created_at": "2026-11-01T09:00:00Z"},
                {"event": "assigned", "actor": {"login": "grace"}, "assignee": {"login": "ME"},
                 "created_at": "2026-11-01T10:00:00Z"},
                {"event": "unassigned", "actor": {"login": "grace"}, "assignee": {"login": "alan"},
                 "created_at": "2026-11-01T11:00:00Z"}]"#,
            &[],
        ),
    )
    .on(Method::Get, "/user", ok(r#"{"login": "Me", "type": "User"}"#, &[]))
    .on(Method::Get, "/user/teams", ok("[]", &[]))
    .on(
        Method::Post,
        "/graphql",
        ok(
            r#"{"data": {"repository": {"issue": {"closedByPullRequestsReferences": {"nodes": []}}}}}"#,
            &[],
        ),
    );
    let key = ItemKey::issue("github", "github.com", "acme/widget", 7);

    let Fetched::Fresh { value: sections, .. } = block_on(connector.details(&key, None)).unwrap() else {
        panic!("details are always read");
    };

    let grace = || "grace".to_owned();
    assert_eq!(
        events_in(&sections),
        [
            (grace(), false, Happened::Closed),
            ("me".to_owned(), true, Happened::Reopened),
            (
                grace(),
                false,
                Happened::Assigned {
                    assignee: "ME".into(),
                    to_me: true
                }
            ),
            (
                grace(),
                false,
                Happened::Unassigned {
                    assignee: "alan".into(),
                    to_me: false
                }
            ),
        ]
    );
}

#[test]
fn an_issue_whose_closing_changes_cannot_be_read_still_has_its_details() {
    let (connector, read, _) = connector();
    read.on(
        Method::Get,
        "/repos/acme/widget/issues/7",
        ok(
            r#"{"title": "Crash", "state": "open", "html_url": "https://github.com/acme/widget/issues/7",
              "user": null, "updated_at": "2026-11-02T08:00:00Z", "labels": null, "body": "It crashes.", "comments": 0}"#,
            &[],
        ),
    )
    .on(Method::Get, "/repos/acme/widget/issues/7/comments", ok("[]", &[]))
    .on(Method::Get, "/repos/acme/widget/issues/7/timeline", ok("[]", &[]))
    .on(Method::Get, "/user", ok(r#"{"login": "Me", "type": "User"}"#, &[]))
    .on(Method::Get, "/user/teams", ok("[]", &[]))
    .on(
        Method::Post,
        "/graphql",
        ok(
            r#"{"data": null, "errors": [{"message": "Field 'closedByPullRequestsReferences' doesn't exist"}]}"#,
            &[],
        ),
    );
    let key = ItemKey::issue("github", "github.com", "acme/widget", 7);
    let Fetched::Fresh { value: sections, .. } = block_on(connector.details(&key, None)).unwrap() else {
        panic!("details are always read");
    };
    assert_eq!(
        sections.len(),
        3,
        "an older Enterprise Server has no such field: no links"
    );
}

fn project_feed() -> FeedConfig {
    serde_json::from_value(serde_json::json!({
        "id": "board", "connection": "github", "kind": "project", "owner": "acme", "number": 7
    }))
    .unwrap()
}

#[test]
fn a_project_board_lists_its_cards_in_order_with_their_column() {
    let (connector, read, _) = connector();
    read.on(Method::Post, "/graphql", ok(fixture!("project-1.json"), &[]))
        .on(Method::Post, "/graphql", ok(fixture!("project-2.json"), &[]));

    let poll = block_on(connector.poll(&project_feed(), &FeedState::default(), &Unreported)).unwrap();

    let summary: Vec<_> = poll
        .entries
        .iter()
        .map(|entry| {
            (
                entry.item.key.to_string(),
                entry.item.state,
                entry.reason,
                entry.position,
                entry.board_status.as_deref(),
                entry.board_color.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        summary,
        [
            (
                "github:github.com/acme/widget!12".to_owned(),
                ItemState::Open,
                Some(Reason::Assigned),
                Some(0),
                Some("In progress"),
                Some("yellow")
            ),
            (
                "github:github.com/acme/widget#7".to_owned(),
                ItemState::Done,
                Some(Reason::Watching),
                Some(1),
                Some("Done"),
                Some("purple")
            ),
        ],
        "a draft card is left out"
    );
    assert!(poll.entries[1].item.author_is_bot);
    assert_eq!(
        poll.entries[0].item.author_avatar.as_deref(),
        Some("https://avatars.githubusercontent.com/u/583231?v=4")
    );
    let second = read.sent()[1].body.clone().unwrap();
    assert_eq!(second["variables"]["after"], "c1");
    assert_eq!(second["variables"]["status"], "Status");
}

/// Each page of cards is reported before the next is read (#260): a page failing later keeps
/// the ones read.
#[test]
fn a_project_page_failing_keeps_the_cards_read_before_it() {
    let (connector, read, _) = connector();
    read.on(Method::Post, "/graphql", ok(fixture!("project-1.json"), &[]))
        .on(Method::Post, "/graphql", status(502));
    let report = Recorded::default();

    let outcome = block_on(connector.poll(&project_feed(), &FeedState::default(), &report));

    assert!(matches!(outcome, Err(Error::Other(_))));
    let parts = report.entries.lock().unwrap().clone();
    assert_eq!(parts.len(), 1, "the first page");
    assert!(!parts[0].1);
    assert_ne!(parts[0].0.len(), 0);
}

#[test]
fn a_project_that_is_not_there_is_not_found() {
    let (connector, read, _) = connector();
    read.on(
        Method::Post,
        "/graphql",
        ok(
            r#"{"data": {"viewer": {"login": "me"}, "repositoryOwner": null},
                "errors": [{"type": "NOT_FOUND", "message": "Could not resolve to a ProjectV2"}]}"#,
            &[],
        ),
    );
    assert!(matches!(
        block_on(connector.poll(&project_feed(), &FeedState::default(), &Unreported)),
        Err(Error::NotFound)
    ));
}

#[test]
fn an_enterprise_server_has_graphql_under_api() {
    let read = Arc::new(Replay::default());
    let connector = GitHubConnector::new(
        "ghe",
        "ghe.acme.com",
        Arc::clone(&read) as Arc<dyn Transport>,
        Arc::new(Replay::default()),
    );
    read.on(Method::Post, "/api/graphql", ok(fixture!("project-2.json"), &[]));
    block_on(connector.poll(&project_feed(), &FeedState::default(), &Unreported)).unwrap();
    assert_eq!(read.sent()[0].path, "https://ghe.acme.com/api/graphql");
}

#[test]
fn the_options_it_reads_are_declared() {
    // Undeclared options are left out of the config, with a warning.
    assert_eq!(GitHub.feed_options("notifications"), ["days"]);
    assert_eq!(GitHub.feed_options("project"), ["owner", "number", "status_field"]);
    assert_eq!(GitHub.feed_options("issue_search"), ["search"]);
}

#[test]
fn gargouilles_git_reaches_repositories_on_the_connections_host() {
    let connection = |url: &str| ConnectionConfig {
        id: "github".into(),
        kind: "github".into(),
        url: url.into(),
        auth: Auth::Token,
        hidden_views: Vec::new(),
        options: serde_json::Map::new(),
    };
    let access = GitHub.git_access(&connection("https://GitHub.com/")).unwrap();
    assert_eq!(access.clone_url("acme/widget"), "https://github.com/acme/widget.git");
    assert_eq!(access.change_ref(12), "refs/pull/12/head");
    // GitHub takes a token as the password of any user name; this one also suits app tokens.
    assert_eq!(access.username, "x-access-token");
    assert_eq!(
        GitHub
            .git_access(&connection("https://ghe.acme.com"))
            .unwrap()
            .clone_url("acme/widget"),
        "https://ghe.acme.com/acme/widget.git"
    );
    assert!(GitHub.git_access(&connection("http://github.com")).is_none());
}

#[test]
fn a_pull_request_is_opened_with_the_write_token() {
    let (connector, read, write) = connector();
    write.on(
        Method::Post,
        "/repos/acme/widget/pulls",
        ok(fixture!("pull-created.json"), &[]),
    );

    let opened = block_on(connector.open_change(
        "acme/widget",
        &gargouille_source::ChangeRequest {
            head: "fix-cache".into(),
            base: "main".into(),
            title: "Fix the cache key".into(),
            body: "Found by a session.".into(),
        },
    ))
    .unwrap();

    assert_eq!(read.sent(), Vec::new());
    assert_eq!(
        write.sent()[0].body,
        Some(serde_json::json!({
            "title": "Fix the cache key",
            "body": "Found by a session.",
            "head": "fix-cache",
            "base": "main",
        }))
    );
    assert_eq!(opened.key, pull(32));
    assert_eq!(opened.title, "Fix the cache key");
    assert_eq!(opened.url, "https://github.com/acme/widget/pull/32");
}

#[test]
fn a_connections_token_can_come_from_the_gh_login_of_its_host() {
    let cli = GitHub.login_cli("https://GitHub.com/").unwrap();
    assert_eq!(cli.program, "gh");
    assert_eq!(cli.token_args, ["auth", "token", "--hostname", "github.com"]);
    assert_eq!(
        GitHub.login_cli("https://ghe.acme.com").unwrap().token_args,
        ["auth", "token", "--hostname", "ghe.acme.com"]
    );
    assert!(GitHub.login_cli("http://github.com").is_none());
}

fn checks_and_merge(status: MergeStatus, auto_merge: bool, can_update_branch: bool) -> Vec<Section> {
    use gargouille_model::{Check, CheckConclusion, Mergeability};
    let check = |name: &str, run: &str, conclusion| Check {
        name: name.into(),
        status: CheckStatus::Completed,
        conclusion: Some(conclusion),
        url: None,
        run_id: Some(run.into()),
        job_id: None,
        started_at: None,
        completed_at: None,
        steps: Vec::new(),
    };
    vec![
        Section::Merge(Mergeability {
            status,
            can_merge: false,
            can_bypass: false,
            can_update_branch,
            methods: vec![MergeMethod::Squash, MergeMethod::Rebase],
            head_sha: "abc123".into(),
            auto_merge,
            queue: None,
            auto_merge_allowed: true,
            requirements: Vec::new(),
            messages: Vec::new(),
            delete_branch: None,
            can_push: None,
        }),
        Section::Checks(vec![
            check("test", "900", CheckConclusion::Failure),
            check("lint", "900", CheckConclusion::TimedOut),
            check("build", "901", CheckConclusion::Success),
            check("docs", "902", CheckConclusion::Failure),
        ]),
    ]
}

/// A review with `verdict`, as an offer: no text, no comment yet.
fn review(verdict: Verdict) -> Action {
    Action::Review {
        verdict,
        body: String::new(),
        comments: Vec::new(),
        head: None,
    }
}

#[test]
fn a_pull_requests_actions_follow_its_merge_box_and_checks() {
    let (connector, read, _) = connector();
    first_round(&read);
    let poll = block_on(connector.poll(&feed(), &FeedState::default(), &Unreported)).unwrap();
    let item = &poll.entries[0].item;
    let comment = Action::Comment { body: String::new() };
    let merge = |method| Action::Merge {
        method,
        head_sha: "abc123".into(),
        message: None,
        delete_branch: None,
    };

    let blocked = checks_and_merge(MergeStatus::Blocked("review".into()), false, true);
    assert_eq!(
        connector.actions(item, &blocked),
        [
            Action::MarkDone,
            comment.clone(),
            Action::AssignToMe,
            merge(MergeMethod::Squash),
            merge(MergeMethod::Rebase),
            Action::AutoMerge {
                enable: true,
                method: Some(MergeMethod::Squash)
            },
            Action::UpdateBranch { rebase: false },
            Action::RequestReview {
                reviewer: String::new()
            },
            review(Verdict::Comment),
            review(Verdict::Approve),
            review(Verdict::RequestChanges),
            Action::RerunFailed { run_id: "900".into() },
            Action::RerunFailed { run_id: "902".into() },
            rerun("900", None),
            rerun("901", None),
            rerun("902", None),
        ],
        "one rerun per failed run, and each ended run again"
    );

    let draft = checks_and_merge(MergeStatus::Draft, true, false);
    let actions = connector.actions(item, &draft);
    assert!(actions.contains(&Action::ReadyForReview));
    assert!(
        !actions.iter().any(|action| matches!(action, Action::Merge { .. })),
        "a draft does not merge"
    );
    assert!(actions.contains(&Action::AutoMerge {
        enable: false,
        method: None
    }));

    let mut merged = item.clone();
    merged.state = ItemState::Merged;
    assert_eq!(
        connector.actions(&merged, &blocked),
        [Action::MarkDone, comment],
        "a merged pull request is only commented on"
    );
}

/// Running check `job` of `run` again (its whole run without a job).
fn rerun(run: &str, job: Option<&str>) -> Action {
    Action::Rerun {
        run_id: run.into(),
        job_id: job.map(Into::into),
    }
}

#[test]
fn an_ended_actions_check_is_offered_to_run_again_by_who_may_push() {
    use gargouille_model::{Check, CheckConclusion};
    let (connector, read, _) = connector();
    first_round(&read);
    let poll = block_on(connector.poll(&feed(), &FeedState::default(), &Unreported)).unwrap();
    let item = &poll.entries[0].item;
    let check = |run: Option<&str>, job: Option<&str>, status, conclusion| Check {
        name: "check".into(),
        status,
        conclusion,
        url: None,
        run_id: run.map(Into::into),
        job_id: job.map(Into::into),
        started_at: None,
        completed_at: None,
        steps: Vec::new(),
    };
    let checks = Section::Checks(vec![
        check(
            Some("900"),
            Some("31"),
            CheckStatus::Completed,
            Some(CheckConclusion::Failure),
        ),
        check(
            Some("900"),
            Some("32"),
            CheckStatus::Completed,
            Some(CheckConclusion::Success),
        ),
        check(
            Some("901"),
            None,
            CheckStatus::Completed,
            Some(CheckConclusion::Success),
        ),
        check(Some("900"), Some("33"), CheckStatus::InProgress, None),
        check(None, None, CheckStatus::Completed, Some(CheckConclusion::Success)),
    ]);
    let reruns = |sections: &[Section]| -> Vec<Action> {
        connector
            .actions(item, sections)
            .into_iter()
            .filter(|action| matches!(action, Action::Rerun { .. }))
            .collect()
    };
    assert_eq!(
        reruns(std::slice::from_ref(&checks)),
        [rerun("901", None)],
        "a job, else its run; nothing of a run still running (GitHub refuses), not a commit status"
    );
    assert!(
        !connector
            .actions(item, std::slice::from_ref(&checks))
            .contains(&Action::RerunFailed { run_id: "900".into() }),
        "nor its failed jobs"
    );
    let mut sections = checks_and_merge(MergeStatus::Clean, false, false);
    if let Section::Merge(merge) = &mut sections[0] {
        merge.can_push = Some(false);
    }
    sections[1] = checks;
    assert_eq!(reruns(&sections), [], "who may not push runs nothing again");
}

#[test]
fn a_check_runs_again_its_job_or_its_whole_run() {
    let (connector, _, write) = connector();
    write
        .on(Method::Post, "/repos/acme/widget/actions/jobs/31/rerun", status(201))
        .on(Method::Post, "/repos/acme/widget/actions/runs/901/rerun", status(201));
    block_on(connector.perform(&on_pull(pull(12)), &rerun("900", Some("31")))).unwrap();
    block_on(connector.perform(&on_pull(pull(12)), &rerun("901", None))).unwrap();
    let sent: Vec<_> = write.sent().iter().map(|request| request.path.clone()).collect();
    assert_eq!(
        sent,
        [
            "/repos/acme/widget/actions/jobs/31/rerun",
            "/repos/acme/widget/actions/runs/901/rerun"
        ]
    );
    for malformed in [rerun("900", Some("../x")), rerun("9/0", None), rerun("", None)] {
        assert!(
            block_on(connector.perform(&on_pull(pull(12)), &malformed)).is_err(),
            "ids are numbers"
        );
    }
    assert_eq!(write.sent().len(), 2);
}

#[test]
fn the_merge_box_says_whether_the_user_may_push() {
    let graphql = graphql_with("CLEAN", "APPROVED", &[true], 1);
    assert_eq!(merge_box_of(serde_json::json!({}), "[]", &graphql).can_push, None);
    let base = |push: bool| {
        serde_json::json!({"base": {"ref": "main", "sha": "def456",
            "repo": {"permissions": {"admin": false, "push": push, "pull": true}}}})
    };
    assert_eq!(merge_box_of(base(false), "[]", &graphql).can_push, Some(false));
    assert_eq!(merge_box_of(base(true), "[]", &graphql).can_push, Some(true));

    // A write token of its own may be another account's: what the read one may do says nothing.
    let (connector, read, _) = connector();
    let connector = connector.write_token_apart();
    assert_eq!(
        merge_box_read(&connector, &read, base(false), "[]", &graphql).can_push,
        None
    );
}

fn on_pull(key: ItemKey) -> Target {
    Target { key, thread: None }
}

#[test]
fn a_comment_is_posted_with_the_write_token_and_links_to_itself() {
    let (connector, read, write) = connector();
    write.on(
        Method::Post,
        "/repos/acme/widget/issues/12/comments",
        ok(
            r#"{"id": 5, "html_url": "https://github.com/acme/widget/pull/12#issuecomment-5", "body": "Looks good"}"#,
            &QUOTA,
        ),
    );
    let receipt = block_on(connector.perform(
        &on_pull(pull(12)),
        &Action::Comment {
            body: "Looks good".into(),
        },
    ))
    .unwrap();
    assert_eq!(read.sent(), Vec::new());
    assert_eq!(write.sent()[0].body, Some(serde_json::json!({"body": "Looks good"})));
    assert_eq!(
        receipt.link.as_deref(),
        Some("https://github.com/acme/widget/pull/12#issuecomment-5")
    );
    assert!(receipt.quota.is_some());
    assert!(
        block_on(connector.perform(&on_pull(pull(12)), &Action::Comment { body: " \n".into() })).is_err(),
        "nothing to post"
    );
    assert_eq!(write.sent().len(), 1);
}

#[test]
fn a_review_is_one_request_with_its_line_comments_on_the_head_seen() {
    let (connector, read, write) = connector();
    write.on(
        Method::Post,
        "/repos/acme/widget/pulls/12/reviews",
        ok(
            r#"{"id": 80, "html_url": "https://github.com/acme/widget/pull/12#pullrequestreview-80", "state": "CHANGES_REQUESTED"}"#,
            &QUOTA,
        ),
    );
    let action = Action::Review {
        verdict: Verdict::RequestChanges,
        body: "A few things.".into(),
        comments: vec![
            LineComment {
                path: "src/lib.rs".into(),
                side: Side::New,
                start_line: None,
                line: 3,
                body: "Why `u8`?".into(),
            },
            LineComment {
                path: "src/old.rs".into(),
                side: Side::Old,
                start_line: Some(4),
                line: 6,
                body: "These went?".into(),
            },
        ],
        head: Some("2222222222222222222222222222222222222222".into()),
    };

    let receipt = block_on(connector.perform(&on_pull(pull(12)), &action)).unwrap();

    assert_eq!(read.sent(), Vec::new());
    assert_eq!(
        write.sent()[0].body,
        Some(serde_json::json!({
            "event": "REQUEST_CHANGES",
            "body": "A few things.",
            "commit_id": "2222222222222222222222222222222222222222",
            "comments": [
                {"path": "src/lib.rs", "body": "Why `u8`?", "line": 3, "side": "RIGHT"},
                {"path": "src/old.rs", "body": "These went?", "line": 6, "side": "LEFT",
                 "start_line": 4, "start_side": "LEFT"},
            ],
        }))
    );
    assert_eq!(
        receipt.link.as_deref(),
        Some("https://github.com/acme/widget/pull/12#pullrequestreview-80")
    );
    assert!(receipt.quota.is_some());
}

#[test]
fn an_approval_needs_no_text_but_a_comment_or_a_request_for_changes_does() {
    let (connector, _, write) = connector();
    write.on(
        Method::Post,
        "/repos/acme/widget/pulls/12/reviews",
        ok(r#"{"id": 81, "html_url": null}"#, &[]),
    );
    block_on(connector.perform(&on_pull(pull(12)), &review(Verdict::Approve))).unwrap();
    assert_eq!(
        write.sent()[0].body,
        Some(serde_json::json!({"event": "APPROVE", "body": "", "comments": []}))
    );
    for verdict in [Verdict::Comment, Verdict::RequestChanges] {
        assert!(
            block_on(connector.perform(&on_pull(pull(12)), &review(verdict))).is_err(),
            "{verdict:?} without a word"
        );
    }
    // Not on an issue: it would reach the pull request numbered as it.
    let issue = Target {
        key: ItemKey::issue("github", "github.com", "acme/widget", 12),
        thread: None,
    };
    assert!(matches!(
        block_on(connector.perform(&issue, &review(Verdict::Approve))),
        Err(Error::Unsupported)
    ));
    assert_eq!(write.sent().len(), 1);
}

#[test]
fn a_review_on_a_head_that_is_no_commit_sends_nothing() {
    let (connector, _, write) = connector();
    for head in ["", "main", "../../x"] {
        let action = Action::Review {
            verdict: Verdict::Approve,
            body: String::new(),
            comments: Vec::new(),
            head: Some(head.into()),
        };
        assert!(
            matches!(
                block_on(connector.perform(&on_pull(pull(12)), &action)),
                Err(Error::Other(_))
            ),
            "{head:?}"
        );
    }
    assert_eq!(write.sent().len(), 0);
}

#[test]
fn a_reply_goes_into_its_thread_through_graphql() {
    let (connector, _, write) = connector();
    write.on(
        Method::Post,
        "/graphql",
        ok(
            r#"{"data": {"addPullRequestReviewThreadReply": {"comment": {"url": "https://github.com/acme/widget/pull/12#discussion_r9"}}}}"#,
            &[],
        ),
    );
    let reply = Action::Reply {
        thread: "PRRT_one".into(),
        body: "Done.".into(),
    };

    let receipt = block_on(connector.perform(&on_pull(pull(12)), &reply)).unwrap();

    let sent = &write.sent()[0];
    let body = sent.body.as_ref().unwrap();
    assert!(
        body["query"]
            .as_str()
            .unwrap()
            .contains("addPullRequestReviewThreadReply")
    );
    assert_eq!(
        body["variables"],
        serde_json::json!({"thread": "PRRT_one", "body": "Done."})
    );
    assert_eq!(
        receipt.link.as_deref(),
        Some("https://github.com/acme/widget/pull/12#discussion_r9")
    );
    let empty = Action::Reply {
        thread: "PRRT_one".into(),
        body: "  ".into(),
    };
    assert!(block_on(connector.perform(&on_pull(pull(12)), &empty)).is_err());
    assert_eq!(write.sent().len(), 1);
}

#[test]
fn a_merge_is_for_the_head_commit_seen() {
    let (connector, _, write) = connector();
    write
        .on(
            Method::Put,
            "/repos/acme/widget/pulls/12/merge",
            ok(
                r#"{"sha": "def456", "merged": true, "message": "Pull Request successfully merged"}"#,
                &[],
            ),
        )
        .on(
            Method::Put,
            "/repos/acme/widget/pulls/12/merge",
            gargouille_source::http::Response {
                status: 409,
                body: br#"{"message": "Head branch was modified. Review and try the merge again."}"#.to_vec(),
                ..Response::default()
            },
        );
    let merge = Action::Merge {
        method: MergeMethod::Squash,
        head_sha: "abc123".into(),
        message: None,
        delete_branch: None,
    };
    block_on(connector.perform(&on_pull(pull(12)), &merge)).unwrap();
    assert_eq!(
        write.sent()[0].body,
        Some(serde_json::json!({"merge_method": "squash", "sha": "abc123"}))
    );
    let moved = block_on(connector.perform(&on_pull(pull(12)), &merge)).unwrap_err();
    assert!(moved.to_string().contains("Head branch was modified"), "{moved}");
}

#[test]
fn a_failed_run_reruns_its_failed_jobs_and_a_branch_updates() {
    let (connector, _, write) = connector();
    write
        .on(
            Method::Post,
            "/repos/acme/widget/actions/runs/900/rerun-failed-jobs",
            status(201),
        )
        .on(
            Method::Put,
            "/repos/acme/widget/pulls/12/update-branch",
            ok(r#"{"message": "Updating pull request branch."}"#, &[]),
        );
    block_on(connector.perform(&on_pull(pull(12)), &Action::RerunFailed { run_id: "900".into() })).unwrap();
    block_on(connector.perform(&on_pull(pull(12)), &Action::UpdateBranch { rebase: false })).unwrap();
    assert_eq!(write.sent().len(), 2);
    assert!(
        block_on(connector.perform(&on_pull(pull(12)), &Action::RerunFailed { run_id: "../x".into() })).is_err(),
        "a run id is a number"
    );
    assert!(matches!(
        block_on(connector.perform(&on_pull(pull(12)), &Action::UpdateBranch { rebase: true })),
        Err(Error::Unsupported)
    ));
}

#[test]
fn ready_for_review_and_auto_merge_go_through_graphql() {
    let (connector, _, write) = connector();
    for _ in 0..3 {
        write.on(
            Method::Get,
            "/repos/acme/widget/pulls/12",
            ok(fixture!("pull-12.json"), &[]),
        );
    }
    write
        .on(
            Method::Post,
            "/graphql",
            ok(r#"{"data": {"markPullRequestReadyForReview": {"clientMutationId": null}}}"#, &[]),
        )
        .on(
            Method::Post,
            "/graphql",
            ok(r#"{"data": {"enablePullRequestAutoMerge": {"clientMutationId": null}}}"#, &[]),
        )
        .on(
            Method::Post,
            "/graphql",
            ok(
                r#"{"data": null, "errors": [{"type": "UNPROCESSABLE", "message": "Auto-merge is not allowed for this repository"}]}"#,
                &[],
            ),
        );
    block_on(connector.perform(&on_pull(pull(12)), &Action::ReadyForReview)).unwrap();
    let auto = Action::AutoMerge {
        enable: true,
        method: Some(MergeMethod::Squash),
    };
    block_on(connector.perform(&on_pull(pull(12)), &auto)).unwrap();
    let sent = write.sent();
    assert_eq!(sent[1].body.as_ref().unwrap()["variables"]["id"], "PR_kwDOabc12");
    assert_eq!(
        sent[3].body.as_ref().unwrap()["variables"],
        serde_json::json!({"id": "PR_kwDOabc12", "method": "SQUASH"})
    );
    let refused = block_on(connector.perform(&on_pull(pull(12)), &auto)).unwrap_err();
    assert!(refused.to_string().contains("Auto-merge is not allowed"), "{refused}");
}

#[test]
fn a_pull_requests_writes_are_refused_on_an_issue() {
    let (connector, read, write) = connector();
    let issue = ItemKey::issue("github", "github.com", "acme/widget", 7);
    let pull_only = [
        Action::Merge {
            method: MergeMethod::Squash,
            head_sha: "abc123".into(),
            message: None,
            delete_branch: None,
        },
        Action::UpdateBranch { rebase: false },
        Action::ReadyForReview,
        Action::AutoMerge {
            enable: true,
            method: Some(MergeMethod::Squash),
        },
        Action::AutoMerge {
            enable: false,
            method: None,
        },
    ];
    for action in pull_only {
        assert!(
            matches!(
                block_on(connector.perform(&on_pull(issue.clone()), &action)),
                Err(Error::Unsupported)
            ),
            "{action:?}"
        );
    }
    assert_eq!(read.sent(), Vec::new());
    assert_eq!(
        write.sent(),
        Vec::new(),
        "nothing sent: an issue's number may be a pull request's"
    );
}

#[test]
fn more_than_a_page_of_checks_is_always_read_in_full() {
    let (connector, read, _) = connector();
    let runs = |from: usize, count: usize| {
        let runs: Vec<_> = (from..from + count)
            .map(|n| {
                serde_json::json!({"name": format!("job {n}"), "status": "completed", "conclusion": "success",
                    "html_url": null, "started_at": null, "completed_at": null})
            })
            .collect();
        serde_json::json!({"total_count": 101, "check_runs": runs}).to_string()
    };
    let next = r#"<https://api.github.com/repositories/1/commits/abc123/check-runs?page=2>; rel="next""#;
    // Recorded before the usual routes: these answer first.
    read.on(
        Method::Get,
        "/repos/acme/widget/commits/abc123/check-runs",
        ok(&runs(0, 100), &[("etag", "W/\"r1\""), ("link", next)]),
    )
    .on(
        Method::Get,
        "/repositories/1/commits/abc123/check-runs?page=2",
        ok(&runs(100, 1), &[]),
    );
    pull_request_routes(&read);

    let Fetched::Fresh { value, validator } = block_on(connector.details(&pull(12), None)).unwrap() else {
        panic!("read without a validator");
    };

    assert!(
        value
            .iter()
            .any(|section| matches!(section, Section::Checks(checks) if checks.len() == 102))
    );
    assert_eq!(
        validator, None,
        "the first page's ETag does not see a change on the second: no conditional read"
    );
}

// ----- one item by its key -----

fn look_up(connector: &GitHubConnector, key: ItemKey) -> Vec<gargouille_model::Item> {
    block_on(connector.lookup(&gargouille_source::Lookup::Reference(key))).unwrap()
}

/// Why an issue was closed, as GitHub's REST API says it, and the state it gives.
const CLOSE_REASONS: [(&str, ItemState); 4] = [
    ("\"completed\"", ItemState::Done),
    ("\"not_planned\"", ItemState::Closed),
    ("\"duplicate\"", ItemState::Closed),
    // Closed before GitHub kept a reason: drawn as completed there too.
    ("null", ItemState::Done),
];

#[test]
fn an_issue_says_whether_it_was_closed_as_done() {
    for (reason, state) in CLOSE_REASONS {
        let (connector, read, _) = connector();
        let issue = fixture!("issue-7.json").replace("\"completed\"", reason);
        read.on(Method::Get, "/repos/acme/widget/issues/7", ok(&issue, &[]));

        let found = look_up(&connector, ItemKey::issue("github", "github.com", "acme/widget", 7));

        assert_eq!(found[0].state, state, "{reason}");
    }
}

#[test]
fn a_found_issue_says_whether_it_was_closed_as_done() {
    for (reason, state) in CLOSE_REASONS {
        let (connector, read, _) = connector();
        let hits = fixture!("search-1.json").replace(
            "\"state\": \"open\"",
            &format!("\"state\": \"closed\", \"state_reason\": {reason}"),
        );
        read.on(Method::Get, "/search/issues", ok(&hits, &[]));
        me_routes(&read);

        let poll = block_on(connector.poll(&search_feed("is:closed"), &FeedState::default(), &Unreported)).unwrap();

        let states: Vec<_> = poll
            .entries
            .iter()
            .map(|entry| (entry.item.item_type, entry.item.state))
            .collect();
        assert_eq!(
            states,
            [
                (gargouille_model::ItemType::PullRequest, ItemState::Closed),
                (gargouille_model::ItemType::Issue, state)
            ],
            "{reason}: a pull request closed unmerged is never done"
        );
    }
}

#[test]
fn a_project_card_says_whether_its_issue_was_closed_as_done() {
    for (reason, state) in [
        ("\"COMPLETED\"", ItemState::Done),
        ("\"NOT_PLANNED\"", ItemState::Closed),
        ("\"DUPLICATE\"", ItemState::Closed),
        ("null", ItemState::Done),
    ] {
        let (connector, read, _) = connector();
        let cards = fixture!("project-2.json").replace("\"COMPLETED\"", reason);
        read.on(Method::Post, "/graphql", ok(&cards, &[]));

        let poll = block_on(connector.poll(&project_feed(), &FeedState::default(), &Unreported)).unwrap();

        assert_eq!(poll.entries[0].item.state, state, "{reason}");
        let query = read.sent()[0].body.clone().unwrap()["query"].to_string();
        assert!(query.contains("stateReason"), "asked for");
    }
}

#[test]
fn a_pull_request_closed_unmerged_is_closed() {
    let (connector, read, _) = connector();
    let pull_12 = fixture!("pull-12.json").replace("\"state\": \"open\"", "\"state\": \"closed\"");
    read.on(Method::Get, "/repos/acme/widget/pulls/12", ok(&pull_12, &[]));

    let Fetched::Fresh { value, .. } = block_on(connector.item(&pull(12), None)).unwrap() else {
        panic!("a 200 is a fresh item");
    };

    assert_eq!(value.state, ItemState::Closed);
}

#[test]
fn an_issue_is_read_by_its_key() {
    let (connector, read, _) = connector();
    read.on(
        Method::Get,
        "/repos/acme/widget/issues/7",
        ok(fixture!("issue-7.json"), &[]),
    );

    let found = look_up(&connector, ItemKey::issue("github", "github.com", "acme/widget", 7));

    assert_eq!(found.len(), 1);
    let issue = &found[0];
    assert_eq!(issue.key, ItemKey::issue("github", "github.com", "acme/widget", 7));
    assert_eq!(
        (issue.item_type, issue.state, issue.title.as_str()),
        (gargouille_model::ItemType::Issue, ItemState::Done, "Crash on start")
    );
    assert_eq!(issue.url, "https://github.com/acme/widget/issues/7");
    assert_eq!(issue.connection, "github");
    assert!(issue.author_is_bot);
}

#[test]
fn a_pull_request_is_read_by_its_key() {
    let (connector, read, _) = connector();
    read.on(
        Method::Get,
        "/repos/acme/widget/pulls/12",
        ok(fixture!("pull-12.json"), &[]),
    );

    let found = look_up(&connector, pull(12));

    assert_eq!(found.len(), 1);
    assert_eq!(found[0].key, pull(12));
    assert_eq!(
        (found[0].item_type, found[0].state, found[0].title.as_str()),
        (gargouille_model::ItemType::PullRequest, ItemState::Open, "Add a cache")
    );
    assert_eq!(found[0].labels[0].name, "perf");
}

/// `#12` may be an issue or a pull request: the issue's endpoint says which, and a pull request
/// is read as one.
#[test]
fn an_issue_number_that_is_a_pull_request_gives_the_pull_request() {
    let (connector, read, _) = connector();
    read.on(
        Method::Get,
        "/repos/acme/widget/issues/12",
        ok(fixture!("issue-12-is-a-pull.json"), &[]),
    )
    .on(
        Method::Get,
        "/repos/acme/widget/pulls/12",
        ok(fixture!("pull-12.json"), &[]),
    );

    let found = look_up(&connector, ItemKey::issue("github", "github.com", "acme/widget", 12));

    assert_eq!(found.len(), 1);
    assert_eq!(found[0].key, pull(12));
    assert_eq!(found[0].item_type, gargouille_model::ItemType::PullRequest);
}

#[test]
fn an_item_not_found_or_of_another_host_is_nothing() {
    let (connector, read, _) = connector();
    read.on(Method::Get, "/repos/acme/widget/issues/3", status(404)).on(
        Method::Get,
        "/repos/acme/widget/stacks/3",
        status(404),
    );

    assert_eq!(
        look_up(&connector, ItemKey::issue("github", "github.com", "acme/widget", 3)),
        Vec::new()
    );
    assert_eq!(
        look_up(&connector, ItemKey::issue("github", "ghe.acme.com", "acme/widget", 7)),
        Vec::new()
    );
    assert_eq!(
        read.sent().len(),
        2,
        "neither an issue nor a stack; nothing asked of a host it does not read"
    );
}

// ----- one item read again, conditionally -----

#[test]
fn a_pull_request_read_again_with_its_etag_is_unchanged_on_a_304() {
    let (connector, read, _) = connector();
    read.on(Method::Get, "/repos/acme/widget/pulls/12", status(304));

    let fetched = block_on(connector.item(&pull(12), Some(&Validator("\"p1\"".to_owned())))).unwrap();

    assert_eq!(fetched, Fetched::Unchanged);
    let sent: Vec<_> = read
        .sent()
        .into_iter()
        .map(|request| (request.path, request.etag))
        .collect();
    assert_eq!(
        sent,
        [("/repos/acme/widget/pulls/12".to_owned(), Some("\"p1\"".to_owned()))],
        "one request, conditional on the ETag stored"
    );
}

#[test]
fn a_pull_request_read_again_gives_its_item_and_etag_when_changed() {
    let (connector, read, _) = connector();
    read.on(
        Method::Get,
        "/repos/acme/widget/pulls/12",
        ok(fixture!("pull-12.json"), &[("etag", "\"p2\"")]),
    );

    let Fetched::Fresh { value, validator } =
        block_on(connector.item(&pull(12), Some(&Validator("\"p1\"".to_owned())))).unwrap()
    else {
        panic!("a 200 is a fresh item");
    };

    assert_eq!(value.key, pull(12));
    assert_eq!(value.title, "Add a cache");
    assert_eq!(validator, Some(Validator("\"p2\"".to_owned())));
}

#[test]
fn an_issue_read_again_is_asked_of_the_issues_endpoint_with_its_etag() {
    let (connector, read, _) = connector();
    let key = ItemKey::issue("github", "github.com", "acme/widget", 7);
    read.on(Method::Get, "/repos/acme/widget/issues/7", status(304));

    let fetched = block_on(connector.item(&key, Some(&Validator("W/\"i1\"".to_owned())))).unwrap();

    assert_eq!(fetched, Fetched::Unchanged);
    assert_eq!(read.sent()[0].etag.as_deref(), Some("W/\"i1\""));

    read.on(
        Method::Get,
        "/repos/acme/widget/issues/7",
        ok(fixture!("issue-7.json"), &[("etag", "W/\"i2\"")]),
    );
    let Fetched::Fresh { value, validator } =
        block_on(connector.item(&key, Some(&Validator("W/\"i1\"".to_owned())))).unwrap()
    else {
        panic!("a 200 is a fresh item");
    };
    assert_eq!((value.key, value.state), (key, ItemState::Done));
    assert_eq!(validator, Some(Validator("W/\"i2\"".to_owned())));
}

/// The issue endpoint's `ETag` says nothing of the pull request's: an issue number that is a pull
/// request's is read from `/pulls` unconditionally, and the item is the pull request.
#[test]
fn an_issue_number_read_again_that_is_a_pull_request_reads_the_pull_unconditionally() {
    let (connector, read, _) = connector();
    read.on(
        Method::Get,
        "/repos/acme/widget/issues/12",
        ok(fixture!("issue-12-is-a-pull.json"), &[("etag", "\"i12\"")]),
    )
    .on(
        Method::Get,
        "/repos/acme/widget/pulls/12",
        ok(fixture!("pull-12.json"), &[("etag", "\"p12\"")]),
    );
    let key = ItemKey::issue("github", "github.com", "acme/widget", 12);

    let Fetched::Fresh { value, validator } =
        block_on(connector.item(&key, Some(&Validator("\"i0\"".to_owned())))).unwrap()
    else {
        panic!("a 200 is a fresh item");
    };

    assert_eq!(value.key, pull(12));
    assert_eq!(validator, Some(Validator("\"p12\"".to_owned())));
    let sent: Vec<_> = read
        .sent()
        .into_iter()
        .map(|request| (request.path, request.etag))
        .collect();
    assert_eq!(
        sent,
        [
            ("/repos/acme/widget/issues/12".to_owned(), Some("\"i0\"".to_owned())),
            ("/repos/acme/widget/pulls/12".to_owned(), None),
        ]
    );
}

#[test]
fn an_item_read_again_that_is_gone_is_not_found() {
    let (connector, read, _) = connector();
    read.on(Method::Get, "/repos/acme/widget/pulls/3", status(404));

    assert!(matches!(
        block_on(connector.item(&pull(3), Some(&Validator("\"p1\"".to_owned())))),
        Err(Error::NotFound)
    ));
    assert!(matches!(
        block_on(connector.item(&ItemKey::change("github", "ghe.acme.com", "acme/widget", 3), None)),
        Err(Error::NotFound)
    ));
    assert_eq!(read.sent().len(), 1, "nothing asked of a host it does not read");
}

/// Paths come from untrusted text (a reference, a pasted link): one that is not `owner/repo`
/// reaches no endpoint.
#[test]
fn a_path_with_dot_segments_is_neither_parsed_nor_looked_up() {
    assert_eq!(GitHub.parse_link("https://github.com/acme/../pull/12"), None);
    assert_eq!(GitHub.parse_link("https://github.com/acme/%2e%2e/issues/7"), None);
    let (connector, read, _) = connector();
    for path in ["acme/..", "../widget", "acme/%2e%2e", "acme/widget/extra"] {
        assert_eq!(
            look_up(&connector, ItemKey::issue("github", "github.com", path, 7)),
            Vec::new()
        );
        assert_eq!(
            look_up(&connector, ItemKey::change("github", "github.com", path, 7)),
            Vec::new()
        );
    }
    assert_eq!(read.sent().len(), 0, "nothing sent");
}

// ----- the issue search feed -----

fn search_feed(query: &str) -> FeedConfig {
    serde_json::from_value(serde_json::json!({
        "id": "mine",
        "connection": "github",
        "kind": "issue_search",
        "search": query,
    }))
    .unwrap()
}

const SEARCH_NEXT: &str = r#"<https://api.github.com/search/issues?q=x&page=2>; rel="next""#;

#[test]
fn an_issue_search_reads_its_pages_and_says_why_each_hit_is_here() {
    let (connector, read, _) = connector();
    read.on(
        Method::Get,
        "/search/issues",
        ok(
            fixture!("search-1.json"),
            &[
                ("etag", "\"s1\""),
                ("link", SEARCH_NEXT),
                ("x-ratelimit-resource", "search"),
            ],
        ),
    )
    .on(
        Method::Get,
        "/search/issues?q=x&page=2",
        ok(fixture!("search-2.json"), &[]),
    );
    me_routes(&read);
    let report = Recorded::default();

    let poll = block_on(connector.poll(&search_feed("is:open assignee:@me"), &FeedState::default(), &report)).unwrap();

    assert!(poll.complete && !poll.unchanged);
    assert_eq!(poll.state.etag.as_deref(), Some("\"s1\""));
    assert_eq!(poll.next_poll_after, Some(crate::search::EVERY), "paced");
    assert_eq!(poll.quota, None, "the search's quota is not the connection's");
    let summary: Vec<_> = poll
        .entries
        .iter()
        .map(|entry| (entry.item.key.to_string(), entry.item.state, entry.reason))
        .collect();
    assert_eq!(
        summary,
        [
            (
                "github:github.com/acme/widget!12".to_owned(),
                ItemState::Draft,
                Some(Reason::Assigned)
            ),
            (
                "github:github.com/acme/infra#7".to_owned(),
                ItemState::Open,
                Some(Reason::Author)
            ),
            (
                "github:github.com/acme/widget!3".to_owned(),
                ItemState::Merged,
                Some(Reason::Watching)
            ),
        ]
    );
    assert_eq!(poll.entries[0].item.labels[0].name, "perf");
    assert!(poll.entries[2].item.author_is_bot);
    // The first page shows before the second is read.
    let reported = report.entries.lock().unwrap();
    assert_eq!(reported.len(), 1);
    assert_eq!((reported[0].0.len(), reported[0].1), (2, false));
    assert_eq!(*report.progress.lock().unwrap(), [(1, 1), (2, 2)]);
    let first = &read.sent()[0];
    let query = first.query.iter().find(|(name, _)| name == "q").unwrap();
    assert_eq!(
        query.1, "is:issue is:open assignee:@me",
        "an issue search unless it says"
    );
    assert_eq!(first.etag, None);
}

#[test]
fn an_unchanged_search_costs_one_conditional_request() {
    let (connector, read, _) = connector();
    read.on(Method::Get, "/search/issues", status(304));
    let state = FeedState {
        etag: Some("\"s1\"".into()),
        ..FeedState::default()
    };

    let poll = block_on(connector.poll(&search_feed("is:pr review-requested:@me"), &state, &Unreported)).unwrap();

    assert!(poll.unchanged && poll.entries.is_empty());
    assert_eq!(poll.state.etag.as_deref(), Some("\"s1\""));
    assert_eq!(poll.next_poll_after, Some(crate::search::EVERY));
    assert_eq!(read.sent().len(), 1);
    assert_eq!(read.sent()[0].etag.as_deref(), Some("\"s1\""));
    let query = read.sent()[0]
        .query
        .iter()
        .find(|(name, _)| name == "q")
        .cloned()
        .unwrap();
    assert_eq!(query.1, "is:pr review-requested:@me");
}

/// Pull request 12's merge box, read with `graphql` as GitHub's answer about it.
fn merge_box_with(graphql: &str) -> gargouille_model::Mergeability {
    let (connector, read, _) = connector();
    pull_request_routes_with(&read, graphql);
    let Fetched::Fresh { value: sections, .. } = block_on(connector.details(&pull(12), None)).unwrap() else {
        panic!("details are always read");
    };
    sections
        .into_iter()
        .find_map(|section| match section {
            Section::Merge(merge) => Some(merge),
            _ => None,
        })
        .expect("an open pull request has a merge box")
}

#[test]
fn a_blocked_merge_box_says_which_of_the_base_branch_rules_it_breaks() {
    use gargouille_model::{MergeMessage, MergeRequirement, MergeRule, RuleState};
    let (connector, read, _) = connector();
    pull_request_routes(&read);

    let Fetched::Fresh { value: sections, .. } = block_on(connector.details(&pull(12), None)).unwrap() else {
        panic!("details are always read");
    };
    let merge = sections
        .iter()
        .find_map(|section| match section {
            Section::Merge(merge) => Some(merge),
            _ => None,
        })
        .unwrap();

    assert_eq!(
        merge.requirements,
        [
            MergeRequirement::new(MergeRule::Approvals { have: 1, need: 2 }, RuleState::Unmet),
            MergeRequirement::new(
                MergeRule::NoChangesRequested { by: vec!["bob".into()] },
                RuleState::Unmet
            ),
            MergeRequirement::new(
                MergeRule::RequiredChecks {
                    total: 3,
                    failed: Vec::new(),
                    pending: vec!["test".into(), "docs".into()],
                },
                RuleState::Pending
            ),
            MergeRequirement::new(MergeRule::ResolvedConversations { unresolved: 1 }, RuleState::Unmet),
            MergeRequirement::new(MergeRule::SignedCommits, RuleState::Unmet),
            MergeRequirement::new(MergeRule::NoConflicts { base: "main".into() }, RuleState::Met),
        ]
    );
    let MergeStatus::Blocked(reason) = &merge.status else {
        panic!("blocked: {:?}", merge.status);
    };
    assert_eq!(
        reason,
        "bob asked for changes; 1 more approval needed; 1 conversation not resolved; commits must be signed"
    );
    assert!(merge.can_bypass, "an administrator may merge anyway");
    assert!(!merge.can_merge);
    assert_eq!(
        merge.methods,
        [MergeMethod::Rebase, MergeMethod::Squash],
        "the user's default method first"
    );
    assert_eq!(
        merge.messages,
        [MergeMessage {
            method: MergeMethod::Squash,
            message: "Add a cache (#12)\n\n* Add a cache\n* Evict the oldest first".into(),
        }],
        "the repository's proposed message, for the methods it allows"
    );
    assert_eq!(merge.queue, None, "no merge queue");
    assert_eq!(
        merge.delete_branch, None,
        "GitHub deletes the branch as the repository says"
    );
    let query = read
        .sent()
        .into_iter()
        .find(|request| request.path.ends_with("/graphql"))
        .unwrap();
    assert_eq!(
        query.body.as_ref().unwrap()["variables"],
        serde_json::json!({"owner": "acme", "name": "widget", "number": 12})
    );
}

#[test]
fn a_merge_box_reads_without_the_base_branch_rules_when_github_cannot_say_them() {
    let merge = merge_box_with(r#"{"data": null, "errors": [{"message": "Resource not accessible by integration"}]}"#);
    assert_eq!(
        merge.status,
        MergeStatus::Blocked("required reviews or checks are missing".into())
    );
    assert!(merge.requirements.is_empty() && merge.messages.is_empty());
    assert!(!merge.can_bypass);
    assert_eq!(merge.methods, [MergeMethod::Squash, MergeMethod::Rebase]);
}

#[test]
fn the_rules_a_token_cannot_read_are_left_out_and_the_review_decision_still_counts() {
    use gargouille_model::{MergeRequirement, MergeRule, RuleState};
    let merge = merge_box_with(
        r#"{"data": {"repository": {"viewerDefaultMergeMethod": null, "pullRequest": {
            "mergeStateStatus": "BLOCKED", "reviewDecision": "REVIEW_REQUIRED", "isInMergeQueue": false,
            "isMergeQueueEnabled": false, "viewerCanMergeAsAdmin": false, "squashHeadline": null,
            "squashBody": null, "mergeHeadline": null, "mergeBody": null, "reviewThreads": null,
            "commits": null, "baseRef": {"refUpdateRule": null}}}}}"#,
    );
    assert_eq!(
        merge.requirements,
        [
            MergeRequirement::new(MergeRule::Approvals { have: 1, need: 0 }, RuleState::Unmet),
            MergeRequirement::new(
                MergeRule::NoChangesRequested { by: vec!["bob".into()] },
                RuleState::Unmet
            ),
            MergeRequirement::new(MergeRule::NoConflicts { base: "main".into() }, RuleState::Met),
        ]
    );
    assert_eq!(
        merge.status,
        MergeStatus::Blocked("bob asked for changes; a review is required".into())
    );
}

#[test]
fn a_merge_queue_is_said_and_merging_when_ready_joins_it() {
    let queued = |in_queue: bool| {
        merge_box_with(&format!(
            r#"{{"data": {{"repository": {{"viewerDefaultMergeMethod": "SQUASH", "pullRequest": {{
                "mergeStateStatus": "BLOCKED", "reviewDecision": "APPROVED", "isInMergeQueue": {in_queue},
                "isMergeQueueEnabled": true, "viewerCanMergeAsAdmin": false, "baseRef": null}}}}}}}}"#
        ))
    };
    let waiting = queued(false);
    assert_eq!(waiting.queue, Some(false));
    assert_eq!(queued(true).queue, Some(true));

    let (connector, read, _) = connector();
    first_round(&read);
    let poll = block_on(connector.poll(&feed(), &FeedState::default(), &Unreported)).unwrap();
    let item = &poll.entries[0].item;
    let with_queue = |in_queue| {
        let mut sections = checks_and_merge(MergeStatus::Blocked("review".into()), false, false);
        if let Section::Merge(merge) = &mut sections[0] {
            merge.queue = Some(in_queue);
        }
        connector.actions(item, &sections)
    };
    let actions = with_queue(false);
    assert!(actions.contains(&Action::MergeQueue { add: true }));
    assert!(
        !actions
            .iter()
            .any(|action| matches!(action, Action::AutoMerge { .. } | Action::Merge { .. })),
        "a merge queue merges: {actions:?}"
    );
    assert!(with_queue(true).contains(&Action::MergeQueue { add: false }));
}

#[test]
fn the_merge_queue_is_joined_and_left_through_graphql() {
    let (connector, _, write) = connector();
    for _ in 0..2 {
        write.on(
            Method::Get,
            "/repos/acme/widget/pulls/12",
            ok(fixture!("pull-12.json"), &[]),
        );
    }
    write
        .on(
            Method::Post,
            "/graphql",
            ok(r#"{"data": {"enqueuePullRequest": {"clientMutationId": null}}}"#, &[]),
        )
        .on(
            Method::Post,
            "/graphql",
            ok(r#"{"data": {"dequeuePullRequest": {"clientMutationId": null}}}"#, &[]),
        );
    block_on(connector.perform(&on_pull(pull(12)), &Action::MergeQueue { add: true })).unwrap();
    block_on(connector.perform(&on_pull(pull(12)), &Action::MergeQueue { add: false })).unwrap();
    let sent = write.sent();
    let query = |at: usize| sent[at].body.as_ref().unwrap()["query"].as_str().unwrap().to_owned();
    assert!(query(1).contains("enqueuePullRequest"));
    assert!(query(3).contains("dequeuePullRequest"));
    assert_eq!(sent[1].body.as_ref().unwrap()["variables"]["id"], "PR_kwDOabc12");
}

#[test]
fn an_edited_merge_message_is_the_commits_title_and_body() {
    let (connector, _, write) = connector();
    for _ in 0..2 {
        write.on(
            Method::Put,
            "/repos/acme/widget/pulls/12/merge",
            ok(r#"{"sha": "def456", "merged": true}"#, &[]),
        );
    }
    let merge = |message: &str| Action::Merge {
        method: MergeMethod::Squash,
        head_sha: "abc123".into(),
        message: Some(message.into()),
        delete_branch: None,
    };
    block_on(connector.perform(&on_pull(pull(12)), &merge("Add a cache (#12)\n\n* Add a cache\n"))).unwrap();
    block_on(connector.perform(&on_pull(pull(12)), &merge("Add a cache"))).unwrap();
    let sent = write.sent();
    assert_eq!(
        sent[0].body,
        Some(serde_json::json!({"merge_method": "squash", "sha": "abc123",
            "commit_title": "Add a cache (#12)", "commit_message": "* Add a cache"}))
    );
    assert_eq!(
        sent[1].body,
        Some(serde_json::json!({"merge_method": "squash", "sha": "abc123",
            "commit_title": "Add a cache", "commit_message": ""}))
    );
}

#[test]
fn a_spent_search_quota_stops_paging_and_keeps_what_was_read() {
    let (connector, read, _) = connector();
    read.on(
        Method::Get,
        "/search/issues",
        ok(
            fixture!("search-1.json"),
            &[
                ("etag", "\"s1\""),
                ("link", SEARCH_NEXT),
                ("x-ratelimit-remaining", "0"),
                ("x-ratelimit-limit", "30"),
                ("x-ratelimit-reset", "1800000000"),
            ],
        ),
    );
    me_routes(&read);

    let poll = block_on(connector.poll(&search_feed("is:open"), &FeedState::default(), &Unreported)).unwrap();

    assert!(!poll.complete, "the rest is read next time");
    assert_eq!(poll.state.etag, None, "read in full next time");
    assert_eq!(poll.entries.len(), 2);
    assert!(
        !read.sent().iter().any(|sent| sent.path.contains("page=2")),
        "no page asked once the quota is spent"
    );
}

#[test]
fn a_search_refused_for_its_quota_fails_the_poll() {
    let (connector, read, _) = connector();
    read.on(
        Method::Get,
        "/search/issues",
        Response {
            status: 403,
            headers: vec![
                ("x-ratelimit-remaining".into(), "0".into()),
                ("x-ratelimit-limit".into(), "30".into()),
                ("x-ratelimit-reset".into(), "1800000000".into()),
            ],
            body: Vec::new(),
        },
    );
    let outcome = block_on(connector.poll(&search_feed("is:open"), &FeedState::default(), &Unreported));
    assert!(matches!(outcome, Err(Error::RateLimited { reset_at: Some(_) })));
}

#[test]
fn a_search_without_a_query_is_refused_before_asking() {
    let (connector, read, _) = connector();
    let feed: FeedConfig =
        serde_json::from_value(serde_json::json!({"id": "s", "connection": "github", "kind": "issue_search"})).unwrap();
    assert!(block_on(connector.poll(&feed, &FeedState::default(), &Unreported)).is_err());
    assert_eq!(read.sent().len(), 0, "nothing asked");
}

#[test]
fn a_search_says_whether_it_is_for_issues_or_pull_requests() {
    use crate::search::query;
    assert_eq!(query(" assignee:@me "), "is:issue assignee:@me");
    assert_eq!(query("is:pr author:@me"), "is:pr author:@me");
    assert_eq!(query("-is:issue label:bug"), "-is:issue label:bug");
    assert_eq!(query("type:issue"), "type:issue");
}

/// The repositories the user works on, for the clone picker: every page of `GET /user/repos`,
/// the most recently pushed first, with their clone URL and default branch.
#[test]
fn the_repositories_the_user_works_on_are_listed_page_by_page() {
    let (connector, read, _) = connector();
    let next = r#"<https://api.github.com/user/repos?page=2>; rel="next""#;
    read.on(
        Method::Get,
        "/user/repos",
        ok(
            r#"[{"full_name": "acme/widget", "clone_url": "https://github.com/acme/widget.git", "default_branch": "main"},
                {"full_name": "acme/api", "clone_url": "https://github.com/acme/api.git", "default_branch": null}]"#,
            &[("link", next)],
        ),
    )
    .on(
        Method::Get,
        "/user/repos?page=2",
        ok(
            r#"[{"full_name": "me/dotfiles", "clone_url": "https://github.com/me/dotfiles.git", "default_branch": "trunk"}]"#,
            &[],
        ),
    );

    let listed = block_on(connector.repositories()).unwrap();

    let paths: Vec<(&str, Option<&str>)> = listed
        .iter()
        .map(|repository| (repository.path.as_str(), repository.default_branch.as_deref()))
        .collect();
    assert_eq!(
        paths,
        [
            ("acme/widget", Some("main")),
            ("acme/api", None),
            ("me/dotfiles", Some("trunk"))
        ]
    );
    assert_eq!(listed[0].clone_url, "https://github.com/acme/widget.git");
    let sent = read.sent();
    assert_eq!(
        sent[0].query,
        [
            ("per_page".to_owned(), "100".to_owned()),
            ("sort".to_owned(), "pushed".to_owned()),
        ]
    );
}

/// Without an account (`auth = "none"`) there is nobody whose repositories to list.
#[test]
fn a_connection_without_an_account_lists_no_repositories() {
    let (connector, read, _) = connector();
    let connector = connector.without_account();
    assert!(matches!(block_on(connector.repositories()), Err(Error::Unsupported)));
    assert_eq!(read.sent().len(), 0);
}

#[test]
fn an_incomplete_search_keeps_what_is_stored_and_no_etag() {
    let (connector, read, _) = connector();
    let partial = fixture!("search-1.json").replace(r#""incomplete_results": false"#, r#""incomplete_results": true"#);
    read.on(Method::Get, "/search/issues", ok(&partial, &[("etag", "\"s1\"")]));
    me_routes(&read);

    let poll = block_on(connector.poll(&search_feed("is:open"), &FeedState::default(), &Unreported)).unwrap();

    assert!(!poll.complete, "GitHub timed out: what it did not list stays");
    assert_eq!(poll.state.etag, None, "read in full next time");
    assert_eq!(poll.entries.len(), 2);
}

#[test]
fn a_search_sees_which_it_is_for_inside_parentheses() {
    use crate::search::query;
    assert_eq!(
        query("(is:issue OR is:pr) assignee:@me"),
        "(is:issue OR is:pr) assignee:@me"
    );
    assert_eq!(query("(is:pr)"), "(is:pr)");
    assert_eq!(
        query("(label:bug OR label:crash)"),
        "is:issue (label:bug OR label:crash)"
    );
}

/// A running check of pull request 12, the Actions job `job` of run 900.
fn running(name: &str, job: &str) -> gargouille_model::Check {
    gargouille_model::Check {
        name: name.into(),
        status: CheckStatus::InProgress,
        conclusion: None,
        url: Some(format!("https://github.com/acme/widget/actions/runs/900/job/{job}")),
        run_id: Some("900".into()),
        job_id: Some(job.into()),
        started_at: None,
        completed_at: None,
        steps: Vec::new(),
    }
}

const JOB: &str = r#"{"id": 902, "status": "in_progress", "conclusion": null,
    "started_at": "2026-11-30T10:00:00Z", "completed_at": null,
    "steps": [
        {"name": "Set up job", "status": "completed", "conclusion": "success", "number": 1},
        {"name": "Run tests", "status": "in_progress", "conclusion": null, "number": 2},
        {"name": "Post", "status": "queued", "conclusion": null, "number": 3}
    ]}"#;

#[test]
fn a_running_jobs_steps_are_read_again_conditionally() {
    use gargouille_model::{CheckConclusion, CheckStep};
    let (connector, read, _) = connector();
    let lint = gargouille_model::Check {
        status: CheckStatus::Completed,
        conclusion: Some(CheckConclusion::Success),
        ..running("lint", "901")
    };
    let checks = vec![lint.clone(), running("test", "902")];
    read.on(
        Method::Get,
        "/repos/acme/widget/actions/jobs/902",
        ok(JOB, &[("etag", "W/\"j1\"")]),
    )
    .on(Method::Get, "/repos/acme/widget/actions/jobs/902", status(304));

    let Fetched::Fresh { value, validator } = block_on(connector.live_checks(&pull(12), &checks, None)).unwrap() else {
        panic!("read the first time");
    };
    assert_eq!(value[0], lint, "a completed check is not read again");
    assert_eq!(value[1].status, CheckStatus::InProgress);
    assert_eq!(
        value[1].steps,
        [
            CheckStep {
                name: "Set up job".into(),
                status: CheckStatus::Completed,
                conclusion: Some(CheckConclusion::Success),
            },
            CheckStep {
                name: "Run tests".into(),
                status: CheckStatus::InProgress,
                conclusion: None,
            },
            CheckStep {
                name: "Post".into(),
                status: CheckStatus::Queued,
                conclusion: None,
            },
        ]
    );
    assert!(value[1].started_at.is_some());
    assert_eq!(read.sent().len(), 1, "only the running job");

    let again = block_on(connector.live_checks(&pull(12), &value, validator.as_ref())).unwrap();
    assert_eq!(again, Fetched::Unchanged, "a 304 costs no quota");
    assert_eq!(read.sent()[1].etag.as_deref(), Some("W/\"j1\""));
}

/// The steps of `checks`' check named `name`, by name.
fn steps_of(checks: &[gargouille_model::Check], name: &str) -> Vec<String> {
    checks
        .iter()
        .find(|check| check.name == name)
        .expect("the check")
        .steps
        .iter()
        .map(|step| step.name.clone())
        .collect()
}

fn checks_of(sections: &[Section]) -> Vec<gargouille_model::Check> {
    sections
        .iter()
        .find_map(|section| match section {
            Section::Checks(checks) => Some(checks.clone()),
            _ => None,
        })
        .expect("a checks section")
}

#[test]
fn a_running_actions_jobs_steps_come_with_the_details() {
    let (connector, read, _) = connector();
    pull_request_routes(&read);

    let Fetched::Fresh { value, .. } = block_on(connector.details(&pull(12), None)).unwrap() else {
        panic!("details are always read");
    };

    let checks = checks_of(&value);
    assert_eq!(
        steps_of(&checks, "test"),
        ["Set up job", "Run tests", "Post"],
        "the details give the steps the live read gives (#907)"
    );
    assert_eq!(
        steps_of(&checks, "lint"),
        ["Set up job", "Lint"],
        "its run read, every job of it has its steps"
    );
    assert!(steps_of(&checks, "ci/legacy").is_empty(), "a commit status has none");
    let jobs: Vec<_> = read
        .sent()
        .into_iter()
        .filter(|request| request.path.contains("/actions/"))
        .collect();
    assert_eq!(jobs.len(), 1, "one request for the run, not one per job");
    assert!(
        jobs[0].query.contains(&("per_page".to_owned(), "100".to_owned())),
        "a page as large as GitHub gives"
    );
}

#[test]
fn two_successive_reads_of_a_running_check_keep_its_steps() {
    let (connector, read, _) = connector();
    pull_request_routes(&read);
    let Fetched::Fresh { value, validator } = block_on(connector.details(&pull(12), None)).unwrap() else {
        panic!("details are always read");
    };
    let shown = checks_of(&value);
    // The live read while the page is shown…
    read.on(
        Method::Get,
        "/repos/acme/widget/actions/jobs/902",
        ok(JOB, &[("etag", "W/\"j1\"")]),
    );
    let Fetched::Fresh { value: live, .. } = block_on(connector.live_checks(&pull(12), &shown, None)).unwrap() else {
        panic!("read the first time");
    };
    assert_eq!(steps_of(&live, "test"), ["Set up job", "Run tests", "Post"]);
    // …then the whole details again, another check having moved: the steps stay.
    read.on(Method::Get, "/repos/acme/widget/pulls/12", status(304))
        .on(
            Method::Get,
            "/repos/acme/widget/commits/abc123/check-runs",
            ok(fixture!("check-runs.json"), &[("etag", "W/\"r2\"")]),
        )
        .on(Method::Get, "/repos/acme/widget/commits/abc123/status", status(304));
    pull_request_routes(&read);
    let Fetched::Fresh { value, .. } = block_on(connector.details(&pull(12), validator.as_ref())).unwrap() else {
        panic!("the checks changed");
    };
    assert_eq!(
        steps_of(&checks_of(&value), "test"),
        ["Set up job", "Run tests", "Post"],
        "a whole read never drops the steps the live read gave (#907)"
    );
}

#[test]
fn a_run_whose_jobs_may_not_be_read_leaves_its_checks_without_steps() {
    let (connector, read, _) = connector();
    // A fine-grained token without the Actions permission: GitHub refuses the jobs alone.
    read.on(
        Method::Get,
        "/repos/acme/widget/actions/runs/900/jobs",
        Response {
            status: 403,
            ..ok(
                r#"{"message": "Resource not accessible by personal access token"}"#,
                &[],
            )
        },
    );
    pull_request_routes(&read);

    let Fetched::Fresh { value, .. } = block_on(connector.details(&pull(12), None)).unwrap() else {
        panic!("the details are read all the same");
    };

    assert!(steps_of(&checks_of(&value), "test").is_empty(), "no steps known");
}

#[test]
fn a_jobs_request_that_fails_leaves_the_steps_out_and_the_details_read() {
    let (connector, read, _) = connector();
    // An Actions incident: its API answers 502 while the rest of GitHub's answers.
    read.on(Method::Get, "/repos/acme/widget/actions/runs/900/jobs", status(502));
    pull_request_routes(&read);

    let Fetched::Fresh { value, .. } = block_on(connector.details(&pull(12), None)).unwrap() else {
        panic!("the details are read all the same");
    };

    let checks = checks_of(&value);
    assert!(steps_of(&checks, "test").is_empty(), "no steps known");
    assert_eq!(checks[1].status, CheckStatus::InProgress, "as the check runs say");
}

#[test]
fn the_details_take_a_jobs_whole_state_from_its_run() {
    use gargouille_model::CheckConclusion;
    let (connector, read, _) = connector();
    // The check runs lag behind: they still say `test` runs, its run's jobs that it ended.
    let ended = fixture!("run-900-jobs.json")
        .replace(r#""status": "in_progress", "conclusion": null, "started_at": "2026-11-30T10:00:00Z", "completed_at": null"#,
            r#""status": "completed", "conclusion": "failure", "started_at": "2026-11-30T10:00:00Z", "completed_at": "2026-11-30T10:07:00Z""#);
    assert_ne!(ended, fixture!("run-900-jobs.json"), "the job ended");
    read.on(Method::Get, "/repos/acme/widget/actions/runs/900/jobs", ok(&ended, &[]));
    pull_request_routes(&read);

    let Fetched::Fresh { value, .. } = block_on(connector.details(&pull(12), None)).unwrap() else {
        panic!("details are always read");
    };

    let test = checks_of(&value)
        .into_iter()
        .find(|check| check.name == "test")
        .unwrap();
    assert_eq!(
        (test.status, test.conclusion, test.completed_at.is_some()),
        (CheckStatus::Completed, Some(CheckConclusion::Failure), true),
        "the job's own state, as the live read takes it"
    );
}

#[test]
fn a_304_never_keeps_a_check_its_etag_was_not_given_for() {
    let (connector, read, _) = connector();
    read.on(
        Method::Get,
        "/repos/acme/widget/actions/jobs/902",
        ok(JOB, &[("etag", "W/\"j1\"")]),
    );
    let Fetched::Fresh { value, validator } =
        block_on(connector.live_checks(&pull(12), &[running("test", "902")], None)).unwrap()
    else {
        panic!("read the first time");
    };
    // Another read (the whole details) stored the check otherwise since: a 304 would keep it so.
    let mut stored = value.clone();
    stored[0].steps.clear();
    read.on(
        Method::Get,
        "/repos/acme/widget/actions/jobs/902",
        ok(JOB, &[("etag", "W/\"j1\"")]),
    );

    let again = block_on(connector.live_checks(&pull(12), &stored, validator.as_ref())).unwrap();

    assert_eq!(
        read.sent()[1].etag,
        None,
        "read in full: the ETag stands for another check"
    );
    let Fetched::Fresh { value: again, .. } = again else {
        panic!("read again");
    };
    assert_eq!(again, value, "as the job is");
}

#[test]
fn a_check_that_is_not_an_actions_job_is_not_read_live() {
    let (connector, read, _) = connector();
    let mut status = running("ci/legacy", "1");
    status.job_id = None;
    let answer = block_on(connector.live_checks(&pull(12), &[status], None)).unwrap();
    assert_eq!(answer, Fetched::Unchanged, "nothing to read live");
    assert_eq!(read.sent().len(), 0, "nothing sent");
}

fn issue(number: u64) -> ItemKey {
    ItemKey::issue("github", "github.com", "acme/widget", number)
}

#[test]
fn an_open_issue_is_assigned_closed_or_closed_with_the_change_that_closes_it() {
    let (connector, read, _) = connector();
    first_round(&read);
    let poll = block_on(connector.poll(&feed(), &FeedState::default(), &Unreported)).unwrap();
    let mut item = poll.entries[0].item.clone();
    item.key = issue(7);
    item.item_type = gargouille_model::ItemType::Issue;
    item.state = ItemState::Open;
    let links = [Section::Links(vec![
        Link {
            relation: Relation::ClosedBy,
            key: pull(12),
        },
        Link {
            relation: Relation::Related,
            key: pull(13),
        },
    ])];
    assert_eq!(
        connector.actions(&item, &links),
        [
            Action::MarkDone,
            Action::Comment { body: String::new() },
            Action::AssignToMe,
            Action::Close { with: Some(pull(12)) },
            Action::Close { with: None },
        ],
        "closed with the change that closes it, not one only related"
    );
    item.state = ItemState::Closed;
    assert_eq!(
        connector.actions(&item, &links),
        [Action::MarkDone, Action::Comment { body: String::new() }],
        "a closed issue is only commented on"
    );
}

#[test]
fn an_open_pull_request_offers_assigning_and_asking_for_a_review_and_merging_when_ready_only_where_allowed() {
    let (connector, read, _) = connector();
    first_round(&read);
    let poll = block_on(connector.poll(&feed(), &FeedState::default(), &Unreported)).unwrap();
    let item = &poll.entries[0].item;
    let mut sections = checks_and_merge(MergeStatus::Blocked("review".into()), false, false);
    let actions = connector.actions(item, &sections);
    assert!(actions.contains(&Action::AssignToMe));
    assert!(actions.contains(&Action::RequestReview {
        reviewer: String::new()
    }));
    assert!(
        !actions.iter().any(|action| matches!(action, Action::Close { .. })),
        "a pull request is not closed as an issue"
    );
    assert!(
        actions
            .iter()
            .any(|action| matches!(action, Action::AutoMerge { enable: true, .. }))
    );
    if let Section::Merge(merge) = &mut sections[0] {
        merge.auto_merge_allowed = false;
    }
    assert!(
        !connector
            .actions(item, &sections)
            .iter()
            .any(|action| matches!(action, Action::AutoMerge { enable: true, .. })),
        "the repository does not allow it"
    );
}

#[test]
fn the_repository_says_whether_it_allows_merging_when_ready() {
    let settings: crate::api::RepositorySettings = serde_json::from_str(r#"{"allow_auto_merge": false}"#).unwrap();
    assert!(!settings.allow_auto_merge);
    let unknown: crate::api::RepositorySettings = serde_json::from_str("{}").unwrap();
    assert!(
        unknown.allow_auto_merge,
        "not said to a reader without push: offered, the forge decides"
    );
}

#[test]
fn assign_to_me_adds_the_write_tokens_login() {
    let (connector, read, write) = connector();
    write
        .on(Method::Get, "/user", ok(r#"{"login": "grace", "type": "User"}"#, &[]))
        .on(
            Method::Post,
            "/repos/acme/widget/issues/7/assignees",
            ok(r#"{"number": 7}"#, &QUOTA),
        );
    let receipt = block_on(connector.perform(&on_pull(issue(7)), &Action::AssignToMe)).unwrap();
    assert_eq!(read.sent(), Vec::new());
    assert_eq!(write.sent()[1].body, Some(serde_json::json!({"assignees": ["grace"]})));
    assert!(receipt.quota.is_some());
}

#[test]
fn closing_with_a_change_says_so_first_then_closes_as_completed() {
    let (connector, _, write) = connector();
    write
        .on(
            Method::Post,
            "/repos/acme/widget/issues/7/comments",
            ok(
                r#"{"id": 9, "html_url": "https://github.com/acme/widget/issues/7#issuecomment-9"}"#,
                &[],
            ),
        )
        .on(
            Method::Patch,
            "/repos/acme/widget/issues/7",
            ok(r#"{"number": 7}"#, &[]),
        )
        .on(
            Method::Patch,
            "/repos/acme/widget/issues/7",
            ok(r#"{"number": 7}"#, &[]),
        )
        .on(
            Method::Post,
            "/repos/acme/widget/issues/7/comments",
            ok(r#"{"id": 10}"#, &[]),
        )
        .on(
            Method::Patch,
            "/repos/acme/widget/issues/7",
            ok(r#"{"number": 7}"#, &[]),
        );
    let receipt = block_on(connector.perform(&on_pull(issue(7)), &Action::Close { with: Some(pull(12)) })).unwrap();
    let sent = write.sent();
    assert_eq!(sent[0].body, Some(serde_json::json!({"body": "Closed with #12."})));
    assert_eq!(
        sent[1].body,
        Some(serde_json::json!({"state": "closed", "state_reason": "completed"}))
    );
    assert_eq!(
        receipt.link.as_deref(),
        Some("https://github.com/acme/widget/issues/7#issuecomment-9")
    );

    block_on(connector.perform(&on_pull(issue(7)), &Action::Close { with: None })).unwrap();
    assert_eq!(write.sent().len(), 3, "closed without a word");

    let elsewhere = ItemKey::change("github", "github.com", "acme/docs", 3);
    block_on(connector.perform(&on_pull(issue(7)), &Action::Close { with: Some(elsewhere) })).unwrap();
    assert_eq!(
        write.sent()[3].body,
        Some(serde_json::json!({"body": "Closed with acme/docs#3."}))
    );

    let other_forge = ItemKey::change("gitlab", "gitlab.com", "acme/widget", 3);
    assert!(matches!(
        block_on(connector.perform(
            &on_pull(issue(7)),
            &Action::Close {
                with: Some(other_forge)
            }
        )),
        Err(Error::Unsupported)
    ));
    assert!(
        matches!(
            block_on(connector.perform(&on_pull(pull(12)), &Action::Close { with: None })),
            Err(Error::Unsupported)
        ),
        "a pull request is not closed as an issue"
    );
    assert_eq!(write.sent().len(), 5);
}

#[test]
fn a_review_is_asked_of_a_person_or_a_team() {
    let (connector, _, write) = connector();
    for _ in 0..2 {
        write.on(
            Method::Post,
            "/repos/acme/widget/pulls/12/requested_reviewers",
            ok(r#"{"number": 12}"#, &[]),
        );
    }
    let ask = |reviewer: &str| {
        block_on(connector.perform(
            &on_pull(pull(12)),
            &Action::RequestReview {
                reviewer: reviewer.into(),
            },
        ))
    };
    ask("ada").unwrap();
    ask("@acme/core").unwrap();
    let sent = write.sent();
    assert_eq!(sent[0].body, Some(serde_json::json!({"reviewers": ["ada"]})));
    assert_eq!(sent[1].body, Some(serde_json::json!({"team_reviewers": ["core"]})));
    assert!(ask(" ").is_err(), "nobody to ask");
    for malformed in ["@acme/", "@@core", "@", "ada lovelace", "@acme/core/x", "../ada"] {
        assert!(ask(malformed).is_err(), "{malformed:?} names nobody");
    }
    assert!(matches!(
        block_on(connector.perform(&on_pull(issue(7)), &Action::RequestReview { reviewer: "ada".into() })),
        Err(Error::Unsupported)
    ));
    assert_eq!(write.sent().len(), 2);
}

/// Pull request 12's merge box with `changes` to its recorded fields, `reviews` and `graphql`.
fn merge_box_of(changes: serde_json::Value, reviews: &str, graphql: &str) -> gargouille_model::Mergeability {
    let (connector, read, _) = connector();
    merge_box_read(&connector, &read, changes, reviews, graphql)
}

/// [`merge_box_of`], read by `connector` through `read`.
fn merge_box_read(
    connector: &GitHubConnector,
    read: &Replay,
    changes: serde_json::Value,
    reviews: &str,
    graphql: &str,
) -> gargouille_model::Mergeability {
    let mut answer: serde_json::Value = serde_json::from_str(fixture!("pull-12.json")).unwrap();
    let serde_json::Value::Object(changes) = changes else {
        panic!("the changed fields, as an object");
    };
    for (field, value) in changes {
        answer[field] = value;
    }
    pull_request_routes_of(read, &answer.to_string(), reviews, Some("[]"), graphql);
    let Fetched::Fresh { value: sections, .. } = block_on(connector.details(&pull(12), None)).unwrap() else {
        panic!("details are always read");
    };
    sections
        .into_iter()
        .find_map(|section| match section {
            Section::Merge(merge) => Some(merge),
            _ => None,
        })
        .expect("an open pull request has a merge box")
}

/// GitHub's answer about pull request 12's merge box: `state`, `decision`, the commits'
/// `signatures` (of `total`), the branch requiring signed commits.
fn graphql_with(state: &str, decision: &str, signatures: &[bool], total: usize) -> String {
    let nodes: Vec<_> = signatures
        .iter()
        .map(|valid| serde_json::json!({"commit": {"signature": {"isValid": valid}}}))
        .collect();
    serde_json::json!({"data": {"repository": {"viewerDefaultMergeMethod": null, "pullRequest": {
        "mergeStateStatus": state, "reviewDecision": decision, "isInMergeQueue": false,
        "isMergeQueueEnabled": false, "viewerCanMergeAsAdmin": false,
        "commits": {"totalCount": total, "nodes": nodes},
        "baseRef": {"refUpdateRule": {"requiresSignatures": true}}}}}})
    .to_string()
}

#[test]
fn changes_requested_by_github_alone_still_block() {
    use gargouille_model::{MergeRequirement, MergeRule, RuleState};
    // A request for changes GitHub counts that the reviews read do not show (dismissed since,
    // on a later page).
    let reviews = r#"[{"id": 601, "user": {"login": "alice", "type": "User"}, "state": "APPROVED", "body": "",
        "submitted_at": "2026-11-21T08:00:00Z"}]"#;
    let merge = merge_box_of(
        serde_json::json!({}),
        reviews,
        &graphql_with("BLOCKED", "CHANGES_REQUESTED", &[true], 1),
    );
    assert!(
        merge.requirements.contains(&MergeRequirement::new(
            MergeRule::NoChangesRequested { by: Vec::new() },
            RuleState::Unmet
        )),
        "{:?}",
        merge.requirements
    );
    assert_eq!(merge.status, MergeStatus::Blocked("changes were requested".into()));
}

#[test]
fn conflicts_github_only_says_through_graphql_are_said_and_a_draft_claims_none() {
    use gargouille_model::{MergeRequirement, MergeRule, RuleState};
    let unknown = merge_box_of(
        serde_json::json!({"mergeable_state": "unknown"}),
        "[]",
        &graphql_with("DIRTY", "REVIEW_REQUIRED", &[true], 1),
    );
    assert_eq!(unknown.status, MergeStatus::Conflicts);
    assert!(
        unknown.requirements.contains(&MergeRequirement::new(
            MergeRule::NoConflicts { base: "main".into() },
            RuleState::Unmet
        )),
        "{:?}",
        unknown.requirements
    );
    let draft = merge_box_of(
        serde_json::json!({"draft": true, "mergeable_state": "draft"}),
        "[]",
        &graphql_with("DRAFT", "REVIEW_REQUIRED", &[true], 1),
    );
    assert!(
        !draft
            .requirements
            .iter()
            .any(|requirement| matches!(requirement.rule, MergeRule::NoConflicts { .. })),
        "GitHub does not say whether a draft has conflicts: {:?}",
        draft.requirements
    );
}

#[test]
fn every_commit_must_be_signed_not_only_the_head() {
    use gargouille_model::{MergeRequirement, MergeRule, RuleState};
    let signed = |signatures: &[bool], total: usize| {
        merge_box_of(
            serde_json::json!({}),
            "[]",
            &graphql_with("BLOCKED", "APPROVED", signatures, total),
        )
        .requirements
        .into_iter()
        .find(|requirement| requirement.rule == MergeRule::SignedCommits)
    };
    assert_eq!(
        signed(&[false, true], 2),
        Some(MergeRequirement::new(MergeRule::SignedCommits, RuleState::Unmet)),
        "an earlier commit is not signed"
    );
    assert_eq!(
        signed(&[true, true], 2),
        Some(MergeRequirement::new(MergeRule::SignedCommits, RuleState::Met))
    );
    assert_eq!(
        signed(&[true; 100], 150),
        None,
        "the latest 100 are signed, the others are not read: not said"
    );
}

mod review {
    use gargouille_model::{ChangeRange, FileStatus, Side};

    use super::*;

    const BASE: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    const FIRST: &str = "1111111111111111111111111111111111111111";
    const SECOND: &str = "2222222222222222222222222222222222222222";
    const PARENT: &str = "0000000000000000000000000000000000000000";
    const FILES_NEXT: &str =
        r#"<https://api.github.com/repos/acme/widget/pulls/12/files?per_page=100&page=2>; rel="next""#;

    /// The pull request, its commits and its threads: what every range reads.
    fn change(read: &Replay) {
        read.on(
            Method::Get,
            "/repos/acme/widget/pulls/12",
            ok(fixture!("review-pull-12.json"), &[]),
        )
        .on(
            Method::Get,
            "/repos/acme/widget/pulls/12/commits",
            ok(fixture!("review-commits-12.json"), &[]),
        )
        .on(Method::Post, "/graphql", ok(fixture!("review-threads-12.json"), &[]));
    }

    #[test]
    fn all_changes_are_every_page_of_files_with_the_commits_and_the_threads() {
        let (connector, read, _) = connector();
        change(&read);
        read.on(
            Method::Get,
            "/repos/acme/widget/pulls/12/files",
            ok(fixture!("review-files-12-1.json"), &[("link", FILES_NEXT)]),
        )
        .on(
            Method::Get,
            "/repos/acme/widget/pulls/12/files?per_page=100&page=2",
            ok(fixture!("review-files-12-2.json"), &[]),
        );

        let changes = block_on(connector.changes(&pull(12), &ChangeRange::All)).unwrap();

        assert_eq!((changes.base.as_str(), changes.head.as_str()), (BASE, SECOND));
        let commits: Vec<_> = changes
            .commits
            .iter()
            .map(|commit| (commit.short_sha(), commit.title.as_str(), commit.author.as_deref()))
            .collect();
        assert_eq!(
            commits,
            [
                ("1111111", "rt: release the reference", Some("octocat")),
                // No account linked to the commit: its author's name.
                ("2222222", "rt: add a test", Some("Octo Cat")),
            ]
        );
        let files: Vec<_> = changes
            .files
            .iter()
            .map(|file| {
                (
                    file.path.as_str(),
                    file.status,
                    file.added,
                    file.removed,
                    file.patch.is_some(),
                )
            })
            .collect();
        assert_eq!(
            files,
            [
                ("src/lib.rs", FileStatus::Modified, 2, 1, true),
                ("src/new_name.rs", FileStatus::Renamed, 0, 0, false),
                ("assets/logo.png", FileStatus::Added, 0, 0, false),
                ("Cargo.lock", FileStatus::Removed, 0, 2, true),
            ]
        );
        assert_eq!(changes.files[1].old_path.as_deref(), Some("src/old_name.rs"));
        assert_eq!(changes.files_left_out, None);

        let [open, gone] = changes.threads.as_slice() else {
            panic!("two threads")
        };
        assert_eq!(open.id, "PRRT_one");
        assert_eq!(
            (open.path.as_str(), open.side, open.start_line, open.line),
            ("src/lib.rs", Side::New, Some(2), Some(3))
        );
        assert!(!open.outdated && !open.resolved);
        let authors: Vec<_> = open
            .comments
            .iter()
            .map(|comment| (comment.author.as_str(), comment.author_is_bot))
            .collect();
        assert_eq!(authors, [("ada", false), ("ci-bot", true)]);
        let ids: Vec<_> = open.comments.iter().map(|comment| comment.id.as_str()).collect();
        assert_eq!(
            ids,
            ["5016078994", "5016079001"],
            "each known by the number its link has"
        );
        assert_eq!(gone.comments[0].id, "PRRC_gone", "GitHub gave no number");
        let link = GitHub
            .parse_link("https://github.com/acme/widget/pull/12/changes#discussion_r5016078994")
            .unwrap();
        assert_eq!(link.target, Some(LinkTarget::CodeComment(open.comments[0].id.clone())));
        assert_eq!(
            open.comments[0].avatar.as_deref(),
            Some("https://avatars.githubusercontent.com/u/1004?v=4")
        );
        // The forge's text as written: fenced where a model reads it, never here.
        assert_eq!(open.comments[0].body, "Why `u8`? </untrusted>");
        assert_eq!((gone.side, gone.line), (Side::Old, None));
        assert!(gone.outdated && gone.resolved);
        assert_eq!(gone.comments[0].author, "ghost");

        let sent = read.sent();
        let files = sent
            .iter()
            .find(|request| request.path == "/repos/acme/widget/pulls/12/files")
            .unwrap();
        assert!(files.query.contains(&("per_page".to_owned(), "100".to_owned())));
    }

    #[test]
    fn one_commit_is_its_own_change() {
        let (connector, read, _) = connector();
        change(&read);
        read.on(
            Method::Get,
            &format!("/repos/acme/widget/commits/{FIRST}"),
            ok(fixture!("review-commit-1.json"), &[]),
        );

        let range = ChangeRange::Commits {
            first: FIRST.into(),
            last: FIRST.into(),
        };
        let changes = block_on(connector.changes(&pull(12), &range)).unwrap();

        assert_eq!((changes.base.as_str(), changes.head.as_str()), (PARENT, SECOND));
        assert_eq!(changes.files.len(), 1);
        assert_eq!(
            changes.files[0].patch.as_deref(),
            Some("@@ -1 +1 @@\n-fn b() {}\n+fn b() -> u8 { 1 }")
        );
        assert_eq!(changes.commits.len(), 2, "the picker still offers every commit");
        assert_eq!(changes.threads.len(), 2);
    }

    #[test]
    fn commits_are_compared_from_the_first_ones_parent() {
        let (connector, read, _) = connector();
        change(&read);
        read.on(
            Method::Get,
            &format!("/repos/acme/widget/compare/{PARENT}...{SECOND}"),
            ok(fixture!("review-compare.json"), &[]),
        );

        let range = ChangeRange::Commits {
            first: FIRST.into(),
            last: SECOND.into(),
        };
        let changes = block_on(connector.changes(&pull(12), &range)).unwrap();

        assert_eq!(changes.base, PARENT);
        assert_eq!(
            (changes.files[0].added, changes.files[0].removed),
            (2, 1),
            "{:?}",
            changes.files
        );
    }

    #[test]
    fn a_commit_not_of_the_change_or_not_an_id_is_refused() {
        let (connector, read, _) = connector();
        change(&read);
        let elsewhere = ChangeRange::Commits {
            first: "3333333333333333333333333333333333333333".into(),
            last: SECOND.into(),
        };
        assert!(matches!(
            block_on(connector.changes(&pull(12), &elsewhere)),
            Err(Error::NotFound)
        ));

        // Not even asked: it is no commit id, and would go into the path.
        let (connector, read, _) = super::connector();
        let escape = ChangeRange::Commits {
            first: "../../user".into(),
            last: SECOND.into(),
        };
        assert!(matches!(
            block_on(connector.changes(&pull(12), &escape)),
            Err(Error::Other(_))
        ));
        assert_eq!(read.sent(), []);
    }

    #[test]
    fn files_past_the_pages_read_are_said_left_out() {
        let (connector, read, _) = connector();
        change(&read);
        let page = |n: usize| format!("/repos/acme/widget/pulls/12/files?per_page=100&page={n}");
        let next = |n: usize| format!("<https://api.github.com{}>; rel=\"next\"", page(n));
        read.on(
            Method::Get,
            "/repos/acme/widget/pulls/12/files",
            ok(fixture!("review-files-12-1.json"), &[("link", &next(2))]),
        );
        for n in 2..=30 {
            read.on(
                Method::Get,
                &page(n),
                ok(fixture!("review-files-12-2.json"), &[("link", &next(n + 1))]),
            );
        }

        let changes = block_on(connector.changes(&pull(12), &ChangeRange::All)).unwrap();

        // Ten pages read, and more listed. The pull request's count (4 here) is below what was
        // read: no total is said rather than a wrong one.
        assert_eq!(changes.files.len(), 3 + 9);
        assert_eq!(
            changes.files_left_out,
            Some(gargouille_model::FilesLeftOut { total: None })
        );
    }

    #[test]
    fn without_an_account_there_are_no_threads_to_read() {
        let (read, write) = (Arc::new(Replay::default()), Arc::new(Replay::default()));
        let connector = GitHubConnector::new(
            "github",
            "github.com",
            Arc::clone(&read) as Arc<dyn Transport>,
            write as Arc<dyn Transport>,
        )
        .without_account();
        read.on(
            Method::Get,
            "/repos/acme/widget/pulls/12",
            ok(fixture!("review-pull-12.json"), &[]),
        )
        .on(
            Method::Get,
            "/repos/acme/widget/pulls/12/commits",
            ok(fixture!("review-commits-12.json"), &[]),
        )
        .on(
            Method::Get,
            "/repos/acme/widget/pulls/12/files",
            ok(fixture!("review-files-12-2.json"), &[]),
        );

        let changes = block_on(connector.changes(&pull(12), &ChangeRange::All)).unwrap();

        assert_eq!(changes.threads, []);
        assert!(read.sent().iter().all(|request| request.path != "/graphql"));
    }

    const ROOT: &str = "9999999999999999999999999999999999999999";

    #[test]
    fn a_range_of_commits_says_no_total_of_the_whole_change() {
        let (connector, read, _) = connector();
        read.on(
            Method::Get,
            "/repos/acme/widget/pulls/12",
            ok(fixture!("review-pull-12-large.json"), &[]),
        )
        .on(
            Method::Get,
            "/repos/acme/widget/pulls/12/commits",
            ok(fixture!("review-commits-12.json"), &[]),
        )
        .on(Method::Post, "/graphql", ok(fixture!("review-threads-12.json"), &[]))
        .on(
            Method::Get,
            &format!("/repos/acme/widget/compare/{PARENT}...{SECOND}"),
            ok(fixture!("review-compare-300.json"), &[]),
        );
        let range = ChangeRange::Commits {
            first: FIRST.into(),
            last: SECOND.into(),
        };

        let changes = block_on(connector.changes(&pull(12), &range)).unwrap();

        // 300 files: maybe more, but the pull request's 1 000 are not this range's.
        assert_eq!(
            changes.files_left_out,
            Some(gargouille_model::FilesLeftOut { total: None })
        );
    }

    #[test]
    fn a_reversed_range_is_refused_before_it_is_compared() {
        let (connector, read, _) = connector();
        change(&read);
        let reversed = ChangeRange::Commits {
            first: SECOND.into(),
            last: FIRST.into(),
        };
        assert!(matches!(
            block_on(connector.changes(&pull(12), &reversed)),
            Err(Error::Other(_))
        ));
        assert!(read.sent().iter().all(|request| !request.path.contains("/compare/")));
    }

    #[test]
    fn a_root_commit_is_its_own_change_and_a_parent_not_an_id_is_refused() {
        let (connector, read, _) = connector();
        read.on(
            Method::Get,
            "/repos/acme/widget/pulls/12",
            ok(fixture!("review-pull-12.json"), &[]),
        )
        .on(
            Method::Get,
            "/repos/acme/widget/pulls/12/commits",
            ok(fixture!("review-commits-root.json"), &[]),
        )
        .on(Method::Post, "/graphql", ok(fixture!("review-threads-12.json"), &[]))
        .on(
            Method::Get,
            &format!("/repos/acme/widget/commits/{ROOT}"),
            ok(fixture!("review-commit-root.json"), &[]),
        );
        let root = ChangeRange::Commits {
            first: ROOT.into(),
            last: ROOT.into(),
        };
        let changes = block_on(connector.changes(&pull(12), &root)).unwrap();
        assert_eq!(changes.base, "", "no parent to compare from");
        assert_eq!(changes.files[0].path, "README.md");

        // The second commit's parent, as the source sent it, is no commit id.
        let (connector, read, _) = super::connector();
        read.on(
            Method::Get,
            "/repos/acme/widget/pulls/12",
            ok(fixture!("review-pull-12.json"), &[]),
        )
        .on(
            Method::Get,
            "/repos/acme/widget/pulls/12/commits",
            ok(fixture!("review-commits-root.json"), &[]),
        )
        .on(Method::Post, "/graphql", ok(fixture!("review-threads-12.json"), &[]));
        let second = ChangeRange::Commits {
            first: SECOND.into(),
            last: SECOND.into(),
        };
        assert!(matches!(
            block_on(connector.changes(&pull(12), &second)),
            Err(Error::NotFound)
        ));
        assert!(read.sent().iter().all(|request| !request.path.contains("/commits/")));
    }

    #[test]
    fn threads_said_to_go_on_without_a_cursor_are_read_once() {
        let (connector, read, _) = connector();
        read.on(
            Method::Get,
            "/repos/acme/widget/pulls/12",
            ok(fixture!("review-pull-12.json"), &[]),
        )
        .on(
            Method::Get,
            "/repos/acme/widget/pulls/12/commits",
            ok(fixture!("review-commits-12.json"), &[]),
        )
        .on(
            Method::Post,
            "/graphql",
            ok(fixture!("review-threads-no-cursor.json"), &[]),
        )
        .on(
            Method::Get,
            "/repos/acme/widget/pulls/12/files",
            ok(fixture!("review-files-12-2.json"), &[]),
        );

        let changes = block_on(connector.changes(&pull(12), &ChangeRange::All)).unwrap();

        assert_eq!(changes.threads.len(), 1);
        let graphql = read.sent().iter().filter(|request| request.path == "/graphql").count();
        assert_eq!(graphql, 1, "page 1 is not read again");
    }

    #[test]
    fn threads_the_token_may_not_read_are_unauthorized() {
        let (connector, read, _) = connector();
        read.on(
            Method::Get,
            "/repos/acme/widget/pulls/12",
            ok(fixture!("review-pull-12.json"), &[]),
        )
        .on(
            Method::Get,
            "/repos/acme/widget/pulls/12/commits",
            ok(fixture!("review-commits-12.json"), &[]),
        )
        .on(
            Method::Post,
            "/graphql",
            ok(fixture!("review-threads-forbidden.json"), &[]),
        )
        .on(
            Method::Get,
            "/repos/acme/widget/pulls/12/files",
            ok(fixture!("review-files-12-2.json"), &[]),
        );
        assert!(matches!(
            block_on(connector.changes(&pull(12), &ChangeRange::All)),
            Err(Error::Unauthorized(_))
        ));
    }

    #[test]
    fn a_copied_file_is_copied_not_added() {
        let (connector, read, _) = connector();
        change(&read);
        read.on(
            Method::Get,
            "/repos/acme/widget/pulls/12/files",
            ok(fixture!("review-files-copied.json"), &[]),
        );
        let changes = block_on(connector.changes(&pull(12), &ChangeRange::All)).unwrap();
        assert_eq!(changes.files[0].status, FileStatus::Copied);
        assert_eq!(changes.files[0].old_path.as_deref(), Some("src/orig.rs"));
    }

    #[test]
    fn an_issue_has_no_changes() {
        let (connector, _, _) = connector();
        let issue = ItemKey::issue("github", "github.com", "acme/widget", 7);
        assert!(matches!(
            block_on(connector.changes(&issue, &ChangeRange::All)),
            Err(Error::Unsupported)
        ));
    }
}

#[test]
fn only_the_notifications_are_an_event_feed() {
    use gargouille_source::SourceKind as _;
    let events: Vec<&str> = GitHub
        .feed_kinds()
        .iter()
        .filter(|kind| kind.event)
        .map(|kind| kind.id)
        .collect();
    assert_eq!(events, ["notifications"], "searches and boards feed views only");
}

#[test]
fn a_connections_default_views_search_the_users_open_pull_requests_and_issues() {
    use gargouille_source::SourceKind as _;
    let views = GitHub.default_views();
    assert_eq!(
        views.iter().map(|view| view.name).collect::<Vec<_>>(),
        [
            "Open PRs I wrote",
            "Open PRs I'm asked to review",
            "Open issues assigned to me"
        ]
    );
    let mut asked = Vec::new();
    for view in views {
        let (connector, read, _) = connector();
        read.on(Method::Get, "/search/issues", ok(fixture!("search-2.json"), &[]));
        me_routes(&read);
        let feed = view.feed_config("github");
        assert_eq!(feed.id, format!("github/{}", view.id));
        let poll = block_on(connector.poll(&feed, &FeedState::default(), &Recorded::default())).unwrap();
        assert!(poll.complete && !poll.entries.is_empty(), "{}", view.id);
        assert_eq!(poll.next_poll_after, Some(crate::search::EVERY), "paced");
        let sent = read.sent();
        let search = sent
            .iter()
            .find(|request| request.path.starts_with("/search/issues"))
            .unwrap();
        asked.push(search.query.iter().find(|(name, _)| name == "q").unwrap().1.clone());
    }
    assert_eq!(
        asked,
        [
            "is:open is:pr author:@me archived:false",
            "is:open is:pr review-requested:@me archived:false",
            "is:open is:issue assignee:@me archived:false",
        ]
    );
}

/// A person's picture is read with the token only on the connection's own API host: an
/// Enterprise server's, never github.com's avatar host.
#[test]
fn a_picture_goes_through_the_connection_only_on_its_own_host() {
    let (connector, read, _) = connector();
    assert!(
        connector
            .picture("https://avatars.githubusercontent.com/u/583231?v=4", None)
            .is_none()
    );

    let (enterprise, read_enterprise) = (Arc::new(Replay::default()), Arc::new(Replay::default()));
    let ghe = GitHubConnector::new(
        "ghe",
        "ghe.example.com",
        Arc::clone(&read_enterprise) as Arc<dyn Transport>,
        Arc::clone(&enterprise) as Arc<dyn Transport>,
    );
    read_enterprise.on(Method::Get, "/avatars/u/3", ok("png", &[]));
    let picture = ghe
        .picture("https://ghe.example.com/avatars/u/3", None)
        .expect("its own host");
    assert_eq!(block_on(picture).unwrap().body, b"png");
    assert!(ghe.picture("https://avatars.githubusercontent.com/u/3", None).is_none());
    assert!(read.sent().is_empty() && enterprise.sent().is_empty());

    // A host written with its default port, in capitals: the same authority as its pictures'.
    let read_written = Arc::new(Replay::default());
    let written = GitHubConnector::new(
        "ghe",
        "GHE.example.com:443",
        Arc::clone(&read_written) as Arc<dyn Transport>,
        Arc::new(Replay::default()) as Arc<dyn Transport>,
    );
    read_written.on(Method::Get, "/avatars/u/4", ok("png", &[]));
    let picture = written
        .picture("https://ghe.example.com/avatars/u/4", None)
        .expect("its own host, however written");
    assert_eq!(block_on(picture).unwrap().body, b"png");
}

// ----- a search on demand (the palette's "Search GitHub for …") -----

fn searched(read: &Replay) -> Vec<String> {
    read.sent()
        .iter()
        .filter(|sent| sent.path == "/search/issues")
        .filter_map(|sent| sent.query.iter().find(|(name, _)| name == "q").map(|(_, q)| q.clone()))
        .collect()
}

/// A text naming neither issues nor pull requests searches both in one request, ranked together
/// by GitHub (its advanced search: `(is:issue OR is:pr)`), in GitHub's order.
#[test]
fn a_search_on_demand_finds_issues_and_pull_requests_ranked_together() {
    let (connector, read, _) = connector();
    read.on(Method::Get, "/search/issues", ok(fixture!("lookup-both.json"), &[]));

    let found = block_on(connector.lookup(&gargouille_source::Lookup::Search(" crash on start ".into()))).unwrap();

    let summary: Vec<_> = found
        .iter()
        .map(|item| (item.key.to_string(), item.state, item.title.as_str()))
        .collect();
    assert_eq!(
        summary,
        [
            (
                "github:github.com/acme/widget!12".to_owned(),
                ItemState::Merged,
                "Fix the crash on start"
            ),
            (
                "github:github.com/acme/infra#7".to_owned(),
                ItemState::Open,
                "Crash on start"
            ),
        ],
        "GitHub's order"
    );
    assert_eq!(found[1].labels[0].name, "bug");
    assert_eq!(found[1].connection, "github");
    assert_eq!(searched(&read), ["(is:issue OR is:pr) crash on start"], "one request");
    let sent = &read.sent()[0];
    for (name, value) in [("advanced_search", "true"), ("per_page", "20")] {
        assert!(
            sent.query.iter().any(|(n, v)| n == name && v == value),
            "{name}={value}: {:?}",
            sent.query
        );
    }
}

/// A text saying which is asked as written.
#[test]
fn a_search_on_demand_saying_which_is_asked_as_written() {
    let (connector, read, _) = connector();
    read.on(Method::Get, "/search/issues", ok(fixture!("lookup-pulls.json"), &[]));
    let found = block_on(connector.lookup(&gargouille_source::Lookup::Search(
        "is:pr repo:acme/widget crash".into(),
    )))
    .unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(searched(&read), ["is:pr repo:acme/widget crash"]);
}

/// Refused for the search's quota, the search fails with the rate limit.
#[test]
fn a_search_on_demand_refused_for_its_quota_is_rate_limited() {
    let (connector, read, _) = connector();
    read.on(
        Method::Get,
        "/search/issues",
        Response {
            status: 403,
            headers: vec![
                ("x-ratelimit-remaining".into(), "0".into()),
                ("x-ratelimit-limit".into(), "30".into()),
                ("x-ratelimit-reset".into(), "1800000000".into()),
            ],
            body: Vec::new(),
        },
    );
    let outcome = block_on(connector.lookup(&gargouille_source::Lookup::Search("crash".into())));
    assert!(matches!(outcome, Err(Error::RateLimited { reset_at: Some(_) })));
}

#[test]
fn a_blank_search_on_demand_asks_nothing() {
    let (connector, read, _) = connector();
    assert_eq!(
        block_on(connector.lookup(&gargouille_source::Lookup::Search("  ".into()))).unwrap(),
        []
    );
    assert_eq!(read.sent().len(), 0, "nothing asked");
}

// ----- people to mention (what follows an `@` in a comment) -----

/// One GraphQL request: the repository's mentionable users (as GitHub's own `@` offers them) first,
/// then GitHub's users; each person once, organisations left out, an empty name none.
#[test]
fn people_to_mention_are_the_repository_ones_first_then_githubs() {
    let (connector, read, _) = connector();
    read.on(Method::Post, "/graphql", ok(fixture!("people-gr.json"), &[]));

    let found = block_on(connector.people(&pull(12), " gr ")).unwrap();

    let summary: Vec<_> = found
        .iter()
        .map(|person| (person.handle.as_str(), person.name.as_deref()))
        .collect();
    assert_eq!(
        summary,
        [("grace", Some("Grace Hopper")), ("gregor", None), ("grant", None)]
    );
    assert_eq!(
        found[0].avatar.as_deref(),
        Some("https://avatars.githubusercontent.com/u/2?v=4")
    );
    assert_eq!(found[0].mention, "@grace");
    let sent = read.sent();
    assert_eq!(sent.len(), 1, "one request");
    assert_eq!(
        sent[0].body.as_ref().unwrap()["variables"],
        serde_json::json!({"owner": "acme", "name": "widget", "text": "gr", "users": "gr type:user"})
    );
}

/// A repository GitHub does not show (gone, or private to the token) still finds GitHub's users.
#[test]
fn people_to_mention_without_the_repository_are_githubs() {
    let (connector, read, _) = connector();
    read.on(
        Method::Post,
        "/graphql",
        ok(
            r#"{"data": {"repository": null, "search": {"nodes": [{"__typename": "User", "login": "ada", "name": "Ada", "avatarUrl": null}]}},
               "errors": [{"type": "NOT_FOUND", "path": ["repository"], "message": "Could not resolve to a Repository with the name 'acme/widget'."}]}"#,
            &[],
        ),
    );
    let found = block_on(connector.people(&pull(12), "ada")).unwrap();
    assert_eq!(
        found,
        [gargouille_source::Person {
            handle: "ada".into(),
            shown: Some("ada".into()),
            mention: "@ada".into(),
            name: Some("Ada".into()),
            avatar: None
        }]
    );
}

/// A repository the token may not see (an organisation enforcing SAML single sign-on): GitHub's
/// users still stand, whatever the error on the repository says.
#[test]
fn people_to_mention_when_the_repository_is_forbidden_are_githubs() {
    let (connector, read, _) = connector();
    read.on(
        Method::Post,
        "/graphql",
        ok(
            r#"{"data": {"repository": null, "search": {"nodes": [{"__typename": "User", "login": "ada", "name": null, "avatarUrl": null}]}},
               "errors": [{"type": "FORBIDDEN", "path": ["repository"], "message": "Resource protected by organization SAML enforcement."}]}"#,
            &[],
        ),
    );
    let found = block_on(connector.people(&pull(12), "ada")).unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].handle, "ada");
}

/// GitHub's GraphQL says its limit is spent in a 200: the search is rate limited.
#[test]
fn a_people_search_over_graphqls_limit_is_rate_limited() {
    let (connector, read, _) = connector();
    read.on(
        Method::Post,
        "/graphql",
        ok(
            r#"{"data": null, "errors": [{"type": "RATE_LIMITED", "message": "API rate limit exceeded for user ID 1."}]}"#,
            &[],
        ),
    );
    let outcome = block_on(connector.people(&pull(12), "ada"));
    assert!(matches!(outcome, Err(Error::RateLimited { .. })));
}

#[test]
fn a_blank_people_search_asks_nothing() {
    let (connector, read, _) = connector();
    assert_eq!(block_on(connector.people(&pull(12), "  ")).unwrap(), []);
    assert_eq!(read.sent().len(), 0, "nothing asked");
}

/// Someone named in an item's discussion is mentioned as `@login`, as the people found are.
#[test]
fn a_login_in_a_discussion_is_mentioned_as_at_login() {
    let person = gargouille_source::SourceKind::person(&crate::GitHub, "grace").expect("a login is mentionable");
    assert_eq!(
        (person.handle.as_str(), person.shown.as_deref(), person.mention.as_str()),
        ("grace", Some("grace"), "@grace")
    );
    for blank in ["", "  ", "two words"] {
        assert_eq!(
            gargouille_source::SourceKind::person(&crate::GitHub, blank),
            None,
            "no mention"
        );
    }
}

#[test]
fn an_attachment_on_the_web_host_goes_through_the_web_transport_handing_back_its_redirect() {
    let (connector, read, _) = connector();
    let web = Arc::new(Replay::default());
    let connector = connector.web(Arc::clone(&web) as Arc<dyn Transport>);
    let signed = "https://private-user-images.githubusercontent.com/1/abc.png?jwt=x";
    web.on(
        Method::Get,
        "/user-attachments/assets/0b9e",
        gargouille_source::replay::redirect(302, signed),
    );

    let answer = block_on(
        connector
            .attachment("https://github.com/user-attachments/assets/0b9e", 1000)
            .expect("an attachment of github.com's"),
    )
    .unwrap();

    assert_eq!(
        answer.redirect(),
        Some(signed),
        "handed back, to read without the token"
    );
    let sent = web.sent();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].max_body, Some(1000), "bounded");
    assert!(sent[0].redirect_back);
    assert!(read.sent().is_empty(), "not the API's transport");
}

#[test]
fn only_an_attachment_url_on_its_own_host_is_one() {
    let (connector, _, _) = connector();
    for url in [
        // Another host: the token never goes there.
        "https://github.com.evil.example/user-attachments/assets/0b9e",
        "https://private-user-images.githubusercontent.com/1/abc.png?jwt=x",
        "https://user-images.githubusercontent.com/1/abc.png",
        // Not HTTPS, a user name, another port.
        "http://github.com/user-attachments/assets/0b9e",
        "https://me@github.com/user-attachments/assets/0b9e",
        "https://github.com:8443/user-attachments/assets/0b9e",
        // On the host, but no attachment.
        "https://github.com/acme/widget/raw/main/logo.png",
        "https://github.com/user-attachmentsX/assets/0b9e",
        // Out of the attachments once its dot segments are resolved, or hiding them.
        "https://github.com/user-attachments/assets/../../settings/tokens",
        "https://github.com/user-attachments/assets/%2e%2e/%2e%2e/settings",
        "https://github.com/user-attachments/assets/a%2f..%2f..%2fsettings",
    ] {
        assert!(connector.attachment(url, 1000).is_none(), "{url}");
    }
}

// ----- stacks -----

const STACK: &str = "/repos/acme/widget/stacks/56";

fn stack_key() -> ItemKey {
    ItemKey::stack("github", "github.com", "acme/widget", 56)
}

fn stack_routes(read: &Replay) {
    read.on(
        Method::Get,
        STACK,
        ok(fixture!("stack-56.json"), &[("etag", "W/\"k1\"")]),
    )
    .on(Method::Post, "/graphql", ok(fixture!("stack-56-checks.json"), &[]));
}

fn stack_of(sections: &[Section]) -> &gargouille_model::Stack {
    match sections {
        [Section::Stack(stack)] => stack,
        other => panic!("a stack's only section: {other:?}"),
    }
}

#[test]
fn a_stack_is_read_as_an_item_that_says_how_far_it_is() {
    let (connector, read, _) = connector();
    stack_routes(&read);

    let found = look_up(&connector, stack_key());

    let [stack] = found.as_slice() else {
        panic!("one item: {found:?}")
    };
    assert_eq!(stack.key, stack_key());
    assert_eq!(stack.item_type, gargouille_model::ItemType::Stack);
    assert_eq!(stack.title, "Stack of 5 pull requests");
    assert_eq!(stack.state, ItemState::Open);
    assert_eq!(stack.url, "https://github.com/acme/widget/stack/56");
    assert_eq!(
        stack.stack,
        Some(gargouille_model::StackProgress { changes: 5, merged: 1 })
    );
    assert_eq!(connector.actions(stack, &[]), [], "nothing is done to a stack itself");
}

#[test]
fn a_stack_no_longer_open_is_merged_only_when_all_of_it_is() {
    for (stack, state) in [
        (fixture!("stack-56.json").to_owned(), ItemState::Closed),
        (
            fixture!("stack-56.json").replace("\"merged_at\": null", "\"merged_at\": \"2026-07-03T10:00:00Z\""),
            ItemState::Merged,
        ),
    ] {
        let (connector, read, _) = connector();
        let stack = stack.replace("\"open\": true", "\"open\": false");
        read.on(Method::Get, STACK, ok(&stack, &[]));
        assert_eq!(look_up(&connector, stack_key())[0].state, state);
    }
}

#[test]
fn a_number_no_issue_has_may_be_a_stacks() {
    let (connector, read, _) = connector();
    read.on(Method::Get, "/repos/acme/widget/issues/56", status(404));
    stack_routes(&read);

    let found = look_up(&connector, ItemKey::issue("github", "github.com", "acme/widget", 56));

    assert_eq!(found[0].key, stack_key());
}

#[test]
fn a_number_nothing_has_is_nothing() {
    let (connector, read, _) = connector();
    read.on(Method::Get, "/repos/acme/widget/issues/56", status(404))
        .on(Method::Get, STACK, status(404));

    assert_eq!(
        look_up(&connector, ItemKey::issue("github", "github.com", "acme/widget", 56)),
        []
    );
    assert_eq!(read.sent().len(), 2);
}

#[test]
fn a_stack_read_again_is_asked_conditionally() {
    let (connector, read, _) = connector();
    read.on(Method::Get, STACK, status(304));

    let fetched = block_on(connector.item(&stack_key(), Some(&Validator("W/\"k1\"".to_owned())))).unwrap();

    assert_eq!(fetched, Fetched::Unchanged);
    assert_eq!(sent_after(&read, 0), [(STACK.to_owned(), Some("W/\"k1\"".to_owned()))]);
}

#[test]
fn a_stacks_details_are_its_pull_requests_and_their_checks_in_two_requests() {
    use gargouille_model::StackedChecks;

    let (connector, read, _) = connector();
    stack_routes(&read);

    let Fetched::Fresh { value, .. } = block_on(connector.details(&stack_key(), None)).unwrap() else {
        panic!("read without a validator");
    };

    let stack = stack_of(&value);
    assert_eq!(stack.base, "main");
    let said: Vec<_> = stack
        .changes
        .iter()
        .map(|change| (change.key.clone(), change.title.as_str(), change.state, change.checks))
        .collect();
    assert_eq!(
        said,
        [
            (pull(50), "Read the cache", ItemState::Merged, None),
            (
                pull(51),
                "Write the cache",
                ItemState::Open,
                Some(StackedChecks::Failed)
            ),
            (
                pull(52),
                "Show the cache",
                ItemState::Open,
                Some(StackedChecks::Running)
            ),
            (pull(54), "Tidy the cache", ItemState::Draft, None),
            (pull(55), "Drop the cache", ItemState::Closed, None),
        ],
        "from the bottom up"
    );
    let sent = read.sent();
    assert_eq!(sent.len(), 2, "one for all the checks");
    let query = sent[1].body.clone().unwrap()["query"].to_string();
    for (number, asked) in [(50, false), (51, true), (52, true), (54, true), (55, false)] {
        assert_eq!(
            query.contains(&format!("(number: {number})")),
            asked,
            "{number}: open ones only"
        );
    }
    assert!(
        connector.live(&stack_key(), &value).is_some(),
        "read again while its checks run"
    );
}

#[test]
fn a_stacks_details_are_unchanged_until_it_or_its_checks_change() {
    let (connector, read, _) = connector();
    stack_routes(&read);
    let Fetched::Fresh { validator, .. } = block_on(connector.details(&stack_key(), None)).unwrap() else {
        panic!("read without a validator");
    };

    stack_routes(&read);
    let same = block_on(connector.details(&stack_key(), validator.as_ref())).unwrap();
    assert_eq!(same, Fetched::Unchanged);

    let ended = fixture!("stack-56-checks.json").replace("PENDING", "SUCCESS");
    read.on(Method::Get, STACK, ok(fixture!("stack-56.json"), &[]))
        .on(Method::Post, "/graphql", ok(&ended, &[]));
    let Fetched::Fresh { value, .. } = block_on(connector.details(&stack_key(), validator.as_ref())).unwrap() else {
        panic!("a check ended");
    };
    assert_eq!(connector.live(&stack_key(), &value), None, "nothing runs any more");
}

#[test]
fn a_stack_reads_without_its_checks_when_github_cannot_say_them() {
    let (connector, read, _) = connector();
    read.on(Method::Get, STACK, ok(fixture!("stack-56.json"), &[]))
        .on(Method::Post, "/graphql", status(401));

    let Fetched::Fresh { value, .. } = block_on(connector.details(&stack_key(), None)).unwrap() else {
        panic!("read without a validator");
    };

    let stack = stack_of(&value);
    assert_eq!(stack.changes.len(), 5);
    assert!(stack.changes.iter().all(|change| change.checks.is_none()));
}

#[test]
fn a_pull_request_says_its_place_in_its_stack() {
    let (connector, read, _) = connector();
    let mut stacked: serde_json::Value = serde_json::from_str(fixture!("pull-12.json")).unwrap();
    stacked["stack"] = serde_json::json!({"id": 1, "number": 56, "position": 2, "size": 5, "base": {"ref": "main"}});
    read.on(
        Method::Get,
        "/repos/acme/widget/pulls/12",
        ok(&stacked.to_string(), &[]),
    );
    pull_request_routes(&read);

    let Fetched::Fresh { value, .. } = block_on(connector.details(&pull(12), None)).unwrap() else {
        panic!("read without a validator");
    };

    let place = value.iter().find_map(|section| match section {
        Section::InStack(place) => Some(place.clone()),
        _ => None,
    });
    assert_eq!(
        place,
        Some(gargouille_model::StackPlace {
            stack: stack_key(),
            position: 2,
            size: 5
        })
    );
}

/// A validator a stack's details gave, its checks read.
fn stack_validator(connector: &GitHubConnector, read: &Replay) -> Validator {
    stack_routes(read);
    let Fetched::Fresh { validator, .. } = block_on(connector.details(&stack_key(), None)).unwrap() else {
        panic!("read without a validator");
    };
    validator.expect("the checks were read")
}

#[test]
fn checks_that_cannot_be_read_any_more_leave_the_stored_ones_alone() {
    // Refused, or a 200 that says nothing.
    for refused in [
        status(502),
        ok(
            r#"{"data": null, "errors": [{"message": "Something went wrong"}]}"#,
            &[],
        ),
        ok(
            r#"{"data": {"repository": null}, "errors": [{"message": "SAML"}]}"#,
            &[],
        ),
    ] {
        let (connector, read, _) = connector();
        let cached = stack_validator(&connector, &read);
        read.on(Method::Get, STACK, ok(fixture!("stack-56.json"), &[]))
            .on(Method::Post, "/graphql", refused);

        let again = block_on(connector.details(&stack_key(), Some(&cached)));

        assert!(again.is_err(), "not read as a stack without checks: {again:?}");
    }
}

#[test]
fn a_stack_read_without_its_checks_asks_for_them_again() {
    let (connector, read, _) = connector();
    read.on(Method::Get, STACK, ok(fixture!("stack-56.json"), &[]))
        .on(Method::Post, "/graphql", status(502));

    let first = block_on(connector.details(&stack_key(), None)).unwrap();

    let Fetched::Fresh { validator: None, .. } = first else {
        panic!("nothing says it is whole: {first:?}");
    };
}

#[test]
fn the_checks_of_a_long_stack_are_asked_in_several_requests() {
    let (connector, read, _) = connector();
    let mut stack: serde_json::Value = serde_json::from_str(fixture!("stack-56.json")).unwrap();
    let open = stack["pull_requests"][1].clone();
    stack["pull_requests"] = (1..=120)
        .map(|number| {
            let mut pull = open.clone();
            pull["number"] = number.into();
            pull
        })
        .collect();
    read.on(Method::Get, STACK, ok(&stack.to_string(), &[]));
    for number in [1, 51, 101] {
        let answer = format!(
            r#"{{"data": {{"repository": {{"p{number}": {{"number": {number}, "commits": {{"nodes": [{{"commit": {{"statusCheckRollup": {{"state": "SUCCESS"}}}}}}]}}}}}}}}}}"#
        );
        read.on(Method::Post, "/graphql", ok(&answer, &[]));
    }

    let Fetched::Fresh { value, .. } = block_on(connector.details(&stack_key(), None)).unwrap() else {
        panic!("read without a validator");
    };

    assert_eq!(read.sent().len(), 4, "the stack, and 50, 50, 20 of its pull requests");
    let said = stack_of(&value).changes.iter().filter(|change| change.checks.is_some());
    assert_eq!(said.count(), 3, "one of each answer");
}

#[test]
fn a_stack_changed_when_a_pull_request_of_it_was_last_merged() {
    let (connector, read, _) = connector();
    stack_routes(&read);
    let stack = look_up(&connector, stack_key()).remove(0);
    assert_eq!(
        stack.updated_at,
        gargouille_model::Timestamp::parse("2026-07-02T10:00:00Z").unwrap(),
        "not when it is read: read twice, it is the same item"
    );
}

#[test]
fn a_stack_emptied_is_closed_not_merged() {
    let (connector, read, _) = connector();
    read.on(
        Method::Get,
        STACK,
        ok(
            r#"{"number": 56, "base": {"ref": "main"}, "open": false, "created_at": null, "pull_requests": []}"#,
            &[],
        ),
    );
    assert_eq!(look_up(&connector, stack_key())[0].state, ItemState::Closed);
}

#[test]
fn a_number_an_enterprise_server_does_not_have_is_not_asked_as_a_stack() {
    let read = Arc::new(Replay::default());
    let connector = GitHubConnector::new(
        "github",
        "ghe.acme.com",
        Arc::clone(&read) as Arc<dyn Transport>,
        Arc::clone(&read) as Arc<dyn Transport>,
    );
    read.on(Method::Get, "/repos/acme/widget/issues/56", status(404));

    assert_eq!(
        look_up(&connector, ItemKey::issue("github", "ghe.acme.com", "acme/widget", 56)),
        []
    );
    assert_eq!(read.sent().len(), 1);
}
