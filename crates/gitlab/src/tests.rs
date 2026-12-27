//! The GitLab source against recorded responses: no network.

use std::sync::Arc;

use futures::executor::block_on;
use gargouille_model::{
    Action, ApprovalRule, ApprovalRuleKind, Branch, Care, CheckStatus, Discussion, Happened, ItemKey, ItemState,
    ItemType, LineComment, Link, MergeMethod, MergeStatus, Reason, Relation, ReviewState, Section, Side, Verdict,
};
use gargouille_source::http::{Method, Response, Transport};
use gargouille_source::replay::{Recorded, Replay, ok, status};
use gargouille_source::{
    Account, Auth, ConnectionConfig, Connector as _, Error, FeedConfig, FeedState, Fetched, Scopes, Secrets,
    SourceKind as _, Target, TokenUse, Unreported, Validator,
};

use crate::{GitLab, GitLabConnector, site};

macro_rules! fixture {
    ($name:literal) => {
        include_str!(concat!("../tests/fixtures/", $name))
    };
}

const QUOTA: [(&str, &str); 3] = [
    ("ratelimit-remaining", "1990"),
    ("ratelimit-limit", "2000"),
    ("ratelimit-reset", "1800000000"),
];

fn connector() -> (GitLabConnector, Arc<Replay>, Arc<Replay>) {
    let (read, write) = (Arc::new(Replay::default()), Arc::new(Replay::default()));
    let connector = GitLabConnector::new(
        "work",
        "gitlab.example.com",
        Arc::clone(&read) as Arc<dyn Transport>,
        Arc::clone(&write) as Arc<dyn Transport>,
    );
    (connector, read, write)
}

fn feed(kind: &str) -> FeedConfig {
    serde_json::from_value(serde_json::json!({"id": "inbox", "connection": "work", "kind": kind})).unwrap()
}

fn request(iid: u64) -> ItemKey {
    ItemKey::change("gitlab", "gitlab.example.com", "acme/tools/cli", iid)
}

#[test]
fn todos_list_merge_requests_and_issues_with_their_reason() {
    let (connector, read, _) = connector();
    let next = r#"<https://gitlab.example.com/api/v4/todos?page=2>; rel="next""#;
    read.on(
        Method::Get,
        "/todos",
        ok(fixture!("todos.json"), &[("link", next), QUOTA[0], QUOTA[1], QUOTA[2]]),
    )
    .on(Method::Get, "/api/v4/todos?page=2", ok("[]", &[]));

    let poll = block_on(connector.poll(&feed("todos"), &FeedState::default(), &Unreported)).unwrap();

    assert!(poll.complete && !poll.unchanged);
    assert_eq!(poll.quota.map(|quota| quota.remaining), Some(1990));
    let summary: Vec<_> = poll
        .entries
        .iter()
        .map(|entry| {
            (
                entry.item.key.to_string(),
                entry.item.item_type,
                entry.item.state,
                entry.reason,
                entry.thread.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        summary,
        [
            (
                "gitlab:gitlab.example.com/acme/tools/cli!12".to_owned(),
                ItemType::MergeRequest,
                ItemState::Open,
                Some(Reason::ReviewRequested),
                Some("501")
            ),
            (
                "gitlab:gitlab.example.com/acme/tools/cli#7".to_owned(),
                ItemType::Issue,
                ItemState::Done,
                Some(Reason::Mention),
                Some("502")
            ),
        ],
        "a todo on a commit is left out"
    );
    let first = &poll.entries[0].item;
    assert_eq!(
        (first.author.as_deref(), first.labels[0].name.as_str()),
        (Some("octo"), "bug")
    );
    assert_eq!(
        first.author_avatar.as_deref(),
        Some("https://gitlab.example.com/uploads/-/system/user/avatar/7/avatar.png")
    );
    assert!(poll.entries[1].item.author_is_bot);
    assert_eq!(
        read.sent()[0].query.iter().find(|(name, _)| name == "state").unwrap().1,
        "pending"
    );
}

#[test]
fn review_requests_are_my_open_merge_requests_to_review() {
    let (connector, read, _) = connector();
    read.on(Method::Get, "/user", ok(r#"{"username": "me"}"#, &[])).on(
        Method::Get,
        "/merge_requests",
        ok(fixture!("review-requests.json"), &[]),
    );

    let poll = block_on(connector.poll(&feed("review_requests"), &FeedState::default(), &Unreported)).unwrap();

    assert_eq!(poll.entries.len(), 1);
    let entry = &poll.entries[0];
    assert_eq!(
        (
            entry.item.key.to_string(),
            entry.item.state,
            entry.reason,
            entry.thread.as_deref()
        ),
        (
            "gitlab:gitlab.example.com/acme/lib!3".to_owned(),
            ItemState::Draft,
            Some(Reason::ReviewRequested),
            None
        )
    );
    let asked = &read.sent()[1];
    assert!(asked.query.contains(&("reviewer_username".to_owned(), "me".to_owned())));

    // The user is asked once.
    read.on(Method::Get, "/merge_requests", ok("[]", &[]));
    block_on(connector.poll(&feed("review_requests"), &FeedState::default(), &Unreported)).unwrap();
    assert_eq!(read.sent().len(), 3);
}

/// Merge request 12 as GitLab serves it, the user being `me`; its approval rules answer
/// `approvals` (a status: refused).
fn merge_request_routes(read: &Replay, approvals: Result<&str, u16>) {
    let base = "/projects/acme%2Ftools%2Fcli";
    read.on(Method::Get, "/user", ok(r#"{"username": "Me"}"#, &[]))
        .on(
            Method::Get,
            &format!("{base}/merge_requests/12"),
            ok(fixture!("merge-request-12.json"), &[]),
        )
        .on(
            Method::Get,
            &format!("{base}/merge_requests/12/reviewers"),
            ok(fixture!("reviewers-12.json"), &[]),
        )
        .on(
            Method::Get,
            &format!("{base}/merge_requests/12/approval_state"),
            match approvals {
                Ok(body) => ok(body, &[]),
                Err(code) => status(code),
            },
        )
        .on(Method::Get, base, ok(r#"{"squash_option": "default_off"}"#, &[]))
        .on(
            Method::Get,
            &format!("{base}/merge_requests/12/notes"),
            ok(fixture!("notes-12.json"), &[]),
        )
        // GitLab may not say: the merge box says only that it needs approval.
        .on(Method::Get, &format!("{base}/merge_requests/12/approvals"), status(404))
        .on(
            Method::Get,
            &format!("{base}/merge_requests/12/resource_state_events"),
            ok(fixture!("state-events-12.json"), &[]),
        )
        .on(
            Method::Get,
            &format!("{base}/merge_requests/12/resource_label_events"),
            ok(fixture!("label-events-12.json"), &[]),
        )
        // Its head pipeline runs: its jobs are its steps.
        .on(
            Method::Get,
            &format!("{base}/pipelines/900/jobs"),
            ok(fixture!("pipeline-900-jobs.json"), &[]),
        );
}

/// No resource events for the item at `base`: neither its state nor its labels changed.
fn no_resource_events(read: &Replay, base: &str) {
    read.on(Method::Get, &format!("{base}/resource_state_events"), ok("[]", &[]))
        .on(Method::Get, &format!("{base}/resource_label_events"), ok("[]", &[]));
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

/// The approval rules of `sections`.
fn rules_in(sections: &[Section]) -> Vec<ApprovalRule> {
    sections
        .iter()
        .find_map(|section| match section {
            Section::Reviews(reviews) => Some(reviews.rules.clone()),
            _ => None,
        })
        .expect("a reviews section")
}

#[test]
fn reviews_asked_of_me_directly_or_through_an_approval_rule_are_mine() {
    let (connector, read, _) = connector();
    merge_request_routes(&read, Ok(fixture!("approval-state-12.json")));

    let Fetched::Fresh { value: sections, .. } = block_on(connector.details(&request(12), None)).unwrap() else {
        panic!("details are always read");
    };

    assert_eq!(
        reviews_in(&sections),
        [
            ("bob".to_owned(), ReviewState::Approved, false, false),
            ("me".to_owned(), ReviewState::Requested, true, false),
            // A commit was added after carol asked for changes.
            ("carol".to_owned(), ReviewState::ChangesRequested, false, true),
        ],
        "the people only"
    );
    let asked: Vec<_> = rules_in(&sections)
        .into_iter()
        .map(|rule| (rule.kind, rule.asked_of_me))
        .collect();
    assert_eq!(
        asked,
        [
            // GitLab lists a rule's approvers with its groups' members: me among them.
            (ApprovalRuleKind::Named { name: "Backend".into() }, true),
            (
                ApprovalRuleKind::CodeOwners {
                    paths: "Docs".into(),
                    section: None
                },
                false
            ),
            // Met: asked of nobody.
            (
                ApprovalRuleKind::Named {
                    name: "Security".into()
                },
                false
            ),
        ],
        "a rule that needs no approval is left out"
    );

    // Asked once per connection.
    merge_request_routes(&read, Ok(fixture!("approval-state-12.json")));
    let before = read.sent().len();
    block_on(connector.details(&request(12), None)).unwrap();
    assert!(
        !read.sent().iter().skip(before).any(|request| request.path == "/user"),
        "who the user is is kept"
    );
    assert_eq!(block_on(connector.login()).unwrap(), "Me");
}

#[test]
fn an_approval_rule_on_my_own_merge_request_is_not_pending_on_me() {
    let (connector, read, _) = connector();
    let mut body: serde_json::Value = serde_json::from_str(fixture!("merge-request-12.json")).unwrap();
    body["author"] = serde_json::json!({"username": "ME"});
    // Recorded before the usual routes: it answers first.
    read.on(
        Method::Get,
        "/projects/acme%2Ftools%2Fcli/merge_requests/12",
        ok(&body.to_string(), &[]),
    );
    merge_request_routes(&read, Ok(fixture!("approval-state-12.json")));

    let Fetched::Fresh { value: sections, .. } = block_on(connector.details(&request(12), None)).unwrap() else {
        panic!("details are always read");
    };

    assert!(
        rules_in(&sections).iter().all(|rule| !rule.asked_of_me),
        "the author is eligible, never asked"
    );
}

#[test]
fn approval_rules_are_rules_not_people() {
    let (connector, read, _) = connector();
    // GitLab's `approval_state` as its documentation shows it, names made up.
    merge_request_routes(&read, Ok(fixture!("approval-state-rules.json")));

    let Fetched::Fresh { value: sections, .. } = block_on(connector.details(&request(12), None)).unwrap() else {
        panic!("details are always read");
    };

    let people: Vec<_> = reviews_in(&sections).into_iter().map(|(who, ..)| who).collect();
    assert_eq!(
        people,
        ["bob", "me", "carol"],
        "the reviewers are as they were, no rule among them"
    );
    let rule = |kind, required, approved, met, asked_of_me| ApprovalRule {
        kind,
        required,
        approved,
        met,
        asked_of_me,
    };
    assert_eq!(
        rules_in(&sections),
        [
            rule(ApprovalRuleKind::AnyApprover, 1, 0, false, false),
            // The code owners file's default section is no section.
            rule(
                ApprovalRuleKind::CodeOwners {
                    paths: "*".into(),
                    section: None
                },
                1,
                0,
                false,
                false
            ),
            rule(
                ApprovalRuleKind::CodeOwners {
                    paths: "/docs/".into(),
                    section: Some("Documentation".into())
                },
                2,
                2,
                true,
                false
            ),
            rule(
                ApprovalRuleKind::Named {
                    name: "Security".into()
                },
                2,
                1,
                false,
                true
            ),
        ],
        "an optional section's rule, needing no approval, is left out"
    );
}

#[test]
fn a_request_for_changes_is_found_whatever_the_case_of_its_author() {
    let (connector, read, _) = connector();
    let notes = serde_json::json!([
        {"id": 2, "author": {"username": "octo"}, "body": "added 1 commit", "created_at": "2026-11-30T10:30:00Z", "system": true},
        {"id": 1, "author": {"username": "Carol"}, "body": "requested changes", "created_at": "2026-11-30T09:00:00Z", "system": true}
    ]);
    // Recorded before the usual routes: it answers first.
    read.on(
        Method::Get,
        "/projects/acme%2Ftools%2Fcli/merge_requests/12/notes",
        ok(&notes.to_string(), &[]),
    );
    merge_request_routes(&read, Ok(r#"{"rules": []}"#));

    let Fetched::Fresh { value: sections, .. } = block_on(connector.details(&request(12), None)).unwrap() else {
        panic!("details are always read");
    };

    assert!(
        reviews_in(&sections).contains(&("carol".to_owned(), ReviewState::ChangesRequested, false, true)),
        "pushed past"
    );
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
fn a_merge_requests_events_come_from_its_system_notes_and_resource_events_oldest_first() {
    let (connector, read, _) = connector();
    merge_request_routes(&read, Ok(r#"{"rules": []}"#));

    let Fetched::Fresh { value: sections, .. } = block_on(connector.details(&request(12), None)).unwrap() else {
        panic!("details are always read");
    };

    let (alice, octo) = (|| "alice".to_owned(), || "octo".to_owned());
    assert_eq!(
        events_in(&sections),
        [
            (alice(), false, Happened::Labelled { label: "bug".into() }),
            (octo(), false, Happened::Closed),
            (octo(), false, Happened::Reopened),
            (
                alice(),
                false,
                Happened::ReviewRequested {
                    reviewer: "Me".into(),
                    of_me: true
                }
            ),
            (
                alice(),
                false,
                Happened::ReviewRequested {
                    reviewer: "dave".into(),
                    of_me: false
                }
            ),
            (
                octo(),
                false,
                Happened::Assigned {
                    assignee: "me".into(),
                    to_me: true
                }
            ),
            (octo(), false, Happened::MarkedReady),
            (
                "carol".to_owned(),
                false,
                Happened::Reviewed {
                    verdict: ReviewState::ChangesRequested
                }
            ),
            (octo(), false, Happened::Pushed { commits: 1 }),
            (
                "bob".to_owned(),
                false,
                Happened::Reviewed {
                    verdict: ReviewState::Approved
                }
            ),
        ],
        "comments are the discussion's; a label deleted since is left out"
    );
}

#[test]
fn system_notes_say_how_many_commits_and_who_is_asked() {
    let notes = serde_json::json!([
        {"id": 3, "author": {"username": "Me"}, "body": "added 3 commits\n\n<ul><li>abc - Fix</li></ul>", "created_at": "2026-11-30T10:30:00Z", "system": true},
        {"id": 2, "author": {"username": "octo"}, "body": "removed review request for @me", "created_at": "2026-11-30T10:00:00Z", "system": true},
        {"id": 1, "author": {"username": "octo"}, "body": "unassigned @carol", "created_at": "2026-11-30T09:00:00Z", "system": true}
    ]);
    let (connector, read, _) = connector();
    // Recorded before the usual routes: it answers first.
    read.on(
        Method::Get,
        "/projects/acme%2Ftools%2Fcli/merge_requests/12/notes",
        ok(&notes.to_string(), &[]),
    );
    no_resource_events(&read, "/projects/acme%2Ftools%2Fcli/merge_requests/12");
    merge_request_routes(&read, Ok(r#"{"rules": []}"#));

    let Fetched::Fresh { value: sections, .. } = block_on(connector.details(&request(12), None)).unwrap() else {
        panic!("details are always read");
    };

    assert_eq!(
        events_in(&sections),
        [
            (
                "octo".to_owned(),
                false,
                Happened::Unassigned {
                    assignee: "carol".into(),
                    to_me: false
                }
            ),
            (
                "octo".to_owned(),
                false,
                Happened::ReviewRequestRemoved {
                    reviewer: "me".into(),
                    of_me: true
                }
            ),
            ("Me".to_owned(), true, Happened::Pushed { commits: 3 }),
        ]
    );
}

#[test]
fn resource_events_a_gitlab_refuses_leave_the_details() {
    let (connector, read, _) = connector();
    let base = "/projects/acme%2Ftools%2Fcli/merge_requests/12";
    // Recorded before the usual routes: these answer first.
    read.on(Method::Get, &format!("{base}/resource_state_events"), status(404))
        .on(Method::Get, &format!("{base}/resource_label_events"), status(403));
    merge_request_routes(&read, Ok(r#"{"rules": []}"#));

    let Fetched::Fresh { value: sections, .. } = block_on(connector.details(&request(12), None)).unwrap() else {
        panic!("details are still read");
    };

    assert_eq!(events_in(&sections).len(), 7, "the system notes' events only");
}

#[test]
fn resource_events_gitlab_fails_to_give_fail_the_read_and_keep_what_was_read() {
    let (connector, read, _) = connector();
    let base = "/projects/acme%2Ftools%2Fcli/merge_requests/12";
    // Recorded before the usual routes: it answers first.
    read.on(Method::Get, &format!("{base}/resource_state_events"), status(503));
    merge_request_routes(&read, Ok(r#"{"rules": []}"#));

    assert!(
        matches!(block_on(connector.details(&request(12), None)), Err(Error::Other(_))),
        "not an empty history stored over the one read before"
    );
}

#[test]
fn a_title_changed_is_read_from_its_note_without_its_marks() {
    let notes = serde_json::json!([
        {"id": 2, "author": {"username": "octo"}, "body": "changed title from **Fix{- the-} crash on start** to **Fix{+ a+} crash on start**", "created_at": "2026-11-30T10:00:00Z", "system": true},
        {"id": 1, "author": {"username": "octo"}, "body": "changed title from **Draft** to **Ready**", "created_at": "2026-11-30T09:00:00Z", "system": true}
    ]);
    let (connector, read, _) = connector();
    read.on(
        Method::Get,
        "/projects/acme%2Ftools%2Fcli/merge_requests/12/notes",
        ok(&notes.to_string(), &[]),
    );
    no_resource_events(&read, "/projects/acme%2Ftools%2Fcli/merge_requests/12");
    merge_request_routes(&read, Ok(r#"{"rules": []}"#));

    let Fetched::Fresh { value: sections, .. } = block_on(connector.details(&request(12), None)).unwrap() else {
        panic!("details are always read");
    };

    let renamed = |from: &str, to: &str| {
        (
            "octo".to_owned(),
            false,
            Happened::Renamed {
                from: from.into(),
                to: to.into(),
            },
        )
    };
    assert_eq!(
        events_in(&sections),
        [
            renamed("Draft", "Ready"),
            renamed("Fix the crash on start", "Fix a crash on start"),
        ]
    );
}

#[test]
fn approval_rules_a_gitlab_does_not_have_leave_the_reviewers() {
    let (connector, read, _) = connector();
    merge_request_routes(&read, Err(404));

    let Fetched::Fresh { value: sections, .. } = block_on(connector.details(&request(12), None)).unwrap() else {
        panic!("details are still read");
    };

    assert_eq!(reviews_in(&sections).len(), 3, "the reviewers only");
}

#[test]
fn a_merge_request_has_its_merge_box_reviewers_pipeline_and_comments() {
    let (connector, read, _) = connector();
    merge_request_routes(&read, Ok(r#"{"rules": []}"#));

    let Fetched::Fresh { value: sections, .. } = block_on(connector.details(&request(12), None)).unwrap() else {
        panic!("details are always read");
    };

    let [
        Section::Description(description),
        Section::Facts(facts),
        Section::Merge(merge),
        Section::Reviews(reviews),
        Section::Checks(checks),
        Section::Discussion(discussion),
        Section::Events(_),
    ] = sections.as_slice()
    else {
        panic!("unexpected sections: {sections:#?}");
    };
    assert_eq!(
        discussion.total,
        Some(64),
        "as GitLab counts them, past the page of notes read"
    );
    let comments = &discussion.comments;
    assert_eq!(description, "Retries twice.");
    assert_eq!(facts[0].value, "main");
    assert_eq!(
        (facts[0].branch, facts[1].branch),
        (Some(Branch::Base), Some(Branch::Head)),
        "each branch said as such, whatever its label"
    );
    assert_eq!(
        (facts[2].label.as_str(), facts[2].value.as_str()),
        ("files", "3"),
        "a count of files, not of lines"
    );
    assert_eq!(merge.status, MergeStatus::Blocked("it needs approval".into()));
    assert!(!merge.can_merge, "not while it is blocked");
    assert_eq!(
        merge.methods,
        [MergeMethod::Squash, MergeMethod::Merge],
        "squash is ticked"
    );
    assert_eq!(merge.head_sha, "c0ffee");
    let reviews: Vec<_> = reviews
        .reviewers
        .iter()
        .map(|review| (review.reviewer.as_str(), review.state))
        .collect();
    assert_eq!(
        reviews,
        [
            ("bob", ReviewState::Approved),
            ("me", ReviewState::Requested),
            ("carol", ReviewState::ChangesRequested)
        ]
    );
    assert_eq!(
        (checks[0].status, checks[0].run_id.as_deref()),
        (CheckStatus::InProgress, Some("900"))
    );
    let ids: Vec<_> = comments.iter().map(|comment| comment.id.as_str()).collect();
    assert_eq!(ids, ["38", "40", "42"], "each known by GitLab's note id");
    let avatars: Vec<_> = sections
        .iter()
        .find_map(|section| match section {
            Section::Reviews(reviews) => Some(
                reviews
                    .reviewers
                    .iter()
                    .map(|review| review.avatar.as_deref())
                    .collect::<Vec<_>>(),
            ),
            _ => None,
        })
        .unwrap();
    assert_eq!(
        avatars,
        [
            Some("https://gitlab.example.com/uploads/-/system/user/avatar/2/avatar.png"),
            None,
            Some("https://secure.gravatar.com/avatar/0c0ffee?s=80&d=identicon"),
        ],
        "on the instance or elsewhere, as GitLab says"
    );
    assert_eq!(
        comments[1].avatar.as_deref(),
        Some("https://gitlab.example.com/uploads/-/system/user/avatar/2/avatar.png")
    );
    let comments: Vec<_> = comments
        .iter()
        .map(|comment| (comment.author.as_str(), comment.body.as_str()))
        .collect();
    assert_eq!(
        comments,
        [("carol", ""), ("bob", "Looks good."), ("dave", "Off by one here.")],
        "oldest first, GitLab's own events left out, a null body empty, a comment on the code \
         among them (GitLab's notes hold its reviews' comments: nothing is missing, unlike GitHub's \
         review bodies)"
    );
    assert!(connector.live(&request(12), &sections).is_some(), "the pipeline runs");
}

#[test]
fn a_merge_requests_comments_say_which_are_on_the_code() {
    let (connector, read, _) = connector();
    merge_request_routes(&read, Ok(r#"{"rules": []}"#));
    let Fetched::Fresh { value: sections, .. } = block_on(connector.details(&request(12), None)).unwrap() else {
        panic!("details are always read");
    };
    let discussion = sections.iter().find_map(|section| match section {
        Section::Discussion(discussion) => Some(discussion),
        _ => None,
    });
    let on_code: Vec<_> = discussion
        .unwrap()
        .comments
        .iter()
        .map(|comment| (comment.id.as_str(), comment.on_code))
        .collect();
    assert_eq!(on_code, [("38", false), ("40", false), ("42", true)]);
}

/// The review has a thread for a note on a line only: one on a whole file is the conversation's.
#[test]
fn a_note_is_on_the_code_when_it_is_on_a_line() {
    let line = |kind: Option<&str>, position: serde_json::Value| {
        let position: crate::api::Position = serde_json::from_value(position).unwrap();
        position
            .line(kind)
            .map(|(path, side, line)| (path.to_owned(), side, line))
    };
    let on = |old: Option<u32>, new: Option<u32>| serde_json::json!({"old_path": "a.rs", "new_path": "b.rs", "old_line": old, "new_line": new});
    let diff = Some("DiffNote");
    assert_eq!(line(diff, on(None, Some(12))), Some(("b.rs".into(), Side::New, 12)));
    assert_eq!(line(diff, on(Some(9), None)), Some(("b.rs".into(), Side::Old, 9)));
    assert_eq!(line(diff, on(None, None)), None, "on the whole file");
    assert_eq!(line(None, on(None, Some(12))), None, "not a note on the code");
}

#[test]
fn done_marks_the_todo_done_with_the_write_token() {
    let (connector, _, write) = connector();
    write.on(Method::Post, "/todos/501/mark_as_done", ok("{}", &[]));
    let target = |thread: Option<&str>| Target {
        key: request(12),
        thread: thread.map(str::to_owned),
    };

    block_on(connector.perform(&target(Some("501")), &Action::MarkDone)).unwrap();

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

/// The account of a token whose `GET /personal_access_tokens/self` answers `scopes` (as JSON), or
/// `status` when it is a number.
fn account_with(token: Result<&str, u16>) -> Account {
    let (connector, read, _) = connector();
    read.on(Method::Get, "/user", ok(r#"{"username": "me"}"#, &[]));
    match token {
        Ok(scopes) => read.on(
            Method::Get,
            "/personal_access_tokens/self",
            ok(&format!(r#"{{"scopes": {scopes}}}"#), &[]),
        ),
        Err(code) => read.on(Method::Get, "/personal_access_tokens/self", status(code)),
    };
    block_on(connector.account()).unwrap()
}

#[test]
fn a_token_with_api_reads_and_writes() {
    let account = account_with(Ok(r#"["api"]"#));
    assert_eq!(account.login, "me");
    assert_eq!(account.scopes, Scopes::Listed(vec!["api".into()]));
    assert!(account.can_read());
    assert_eq!(account.can_write(), Some(true));
}

#[test]
fn a_token_with_read_api_reads_only_and_lacks_api() {
    let account = account_with(Ok(r#"["read_api"]"#));
    assert!(account.can_read());
    assert_eq!(account.can_write(), Some(false));
    assert_eq!(account.missing_to_write, ["api"]);
}

#[test]
fn a_token_with_neither_says_both_are_missing() {
    let account = account_with(Ok(r#"["read_user"]"#));
    assert!(!account.can_read());
    assert_eq!(account.missing_to_read, ["read_api"]);
    assert_eq!(account.missing_to_write, ["api"]);
}

#[test]
fn a_token_that_cannot_say_its_scopes_is_not_guessed() {
    // An older GitLab, or a token that is not a personal access token.
    let account = account_with(Err(404));
    assert_eq!(account.login, "me");
    assert_eq!(account.scopes, Scopes::NotListed);
    assert_eq!(account.can_write(), None);
    assert!(account.can_read(), "it answered");
}

#[test]
fn a_token_refused_its_own_scopes_lacks_the_api_ones() {
    // `/personal_access_tokens/self` needs read_api or api itself: a `read_user` token is
    // refused there for its scope.
    let (connector, read, _) = connector();
    read.on(Method::Get, "/user", ok(r#"{"username": "me"}"#, &[])).on(
        Method::Get,
        "/personal_access_tokens/self",
        Response {
            status: 403,
            headers: Vec::new(),
            body: br#"{"error":"insufficient_scope","error_description":"The request requires higher privileges than provided by the access token.","scope":"api read_api"}"#.to_vec(),
        },
    );
    let account = block_on(connector.account()).unwrap();
    assert!(!account.can_read(), "it cannot read the API");
    assert_eq!(account.missing_to_read, ["read_api"]);
    assert_eq!(account.missing_to_write, ["api"]);
    assert_eq!(account.can_write(), Some(false));
}

#[test]
fn the_account_is_asked_with_the_read_token_only() {
    let (connector, read, write) = connector();
    read.on(Method::Get, "/user", ok(r#"{"username": "me"}"#, &[])).on(
        Method::Get,
        "/personal_access_tokens/self",
        ok(r#"{"scopes": ["api"]}"#, &[]),
    );
    block_on(connector.account()).unwrap();
    assert!(
        write.sent().is_empty(),
        "a write token is checked through a connector of its own"
    );
    assert!(GitLab.writes(), "the settings offer a write token");
}

#[test]
fn a_failed_list_fails_the_poll() {
    let (connector, read, _) = connector();
    read.on(Method::Get, "/todos", status(401));
    assert!(matches!(
        block_on(connector.poll(&feed("todos"), &FeedState::default(), &Unreported)),
        Err(Error::Unauthorized(_))
    ));
}

/// Each page is reported before the next is read (#260): a page failing later keeps the ones
/// read.
#[test]
fn a_page_failing_keeps_the_pages_read_before_it() {
    let (connector, read, _) = connector();
    let next = r#"<https://gitlab.example.com/api/v4/todos?page=2>; rel="next""#;
    read.on(Method::Get, "/todos", ok(fixture!("todos.json"), &[("link", next)]))
        .on(Method::Get, "/api/v4/todos?page=2", status(502));
    let report = Recorded::default();

    let outcome = block_on(connector.poll(&feed("todos"), &FeedState::default(), &report));

    assert!(matches!(outcome, Err(Error::Other(_))));
    let parts = report.entries.lock().unwrap().clone();
    assert_eq!(parts.len(), 1, "the first page");
    assert!(!parts[0].1, "not the whole feed: nothing leaves it");
    assert_ne!(parts[0].0.len(), 0);
}

#[test]
fn links_with_gitlabs_dash_are_ours() {
    let linked = |url| GitLab.parse_link(url).map(|link| link.key);
    assert_eq!(
        linked("https://gitlab.example.com/acme/tools/cli/-/merge_requests/12/diffs"),
        Some(request(12))
    );
    assert_eq!(
        linked("https://GitLab.com/acme/app/-/issues/7#note_1"),
        Some(ItemKey::issue("gitlab", "gitlab.com", "acme/app", 7))
    );
    for other in [
        "https://github.com/acme/app/issues/7",
        "https://gitlab.com/acme/app/-/pipelines/7",
        "https://gitlab.com//app/-/issues/7",
        "http://gitlab.com/acme/app/-/issues/7",
    ] {
        assert_eq!(GitLab.parse_link(other), None, "{other}");
    }
}

#[test]
fn a_site_may_be_served_under_a_path() {
    assert_eq!(
        site("https://GitLab.example.com/gitlab/").as_deref(),
        Some("gitlab.example.com/gitlab")
    );
    assert_eq!(site("https://gitlab.com").as_deref(), Some("gitlab.com"));
    assert_eq!(site("http://gitlab.com"), None, "no plain HTTP");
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
        serde_json::from_value(serde_json::json!({"id": "work", "kind": "gitlab", "url": "https://gitlab.com"}))
            .unwrap();
    assert!(matches!(
        GitLab.connect(&connection, &NoTokens),
        Err(Error::Unauthorized(_))
    ));
    connection.auth = Auth::None;
    assert!(GitLab.connect(&connection, &NoTokens).is_ok());
}

#[test]
fn gargouilles_git_reaches_projects_where_gitlab_is_served() {
    let connection = |url: &str| -> ConnectionConfig {
        serde_json::from_value(serde_json::json!({"id": "work", "kind": "gitlab", "url": url})).unwrap()
    };
    let access = GitLab
        .git_access(&connection("https://GitLab.example.com/gitlab/"))
        .unwrap();
    assert_eq!(
        access.clone_url("acme/tools/cli"),
        "https://gitlab.example.com/gitlab/acme/tools/cli.git"
    );
    assert_eq!(access.change_ref(12), "refs/merge-requests/12/head");
    // GitLab takes a token as the password of `oauth2`: personal, project and group tokens alike.
    assert_eq!(access.username, "oauth2");
    assert!(GitLab.git_access(&connection("http://gitlab.example.com")).is_none());
}

#[test]
fn a_merge_request_is_opened_with_the_write_token() {
    let (connector, read, write) = connector();
    write.on(
        Method::Post,
        "/projects/acme%2Ftools%2Fcli/merge_requests",
        ok(fixture!("merge-request-created.json"), &[]),
    );

    let opened = block_on(connector.open_change(
        "acme/tools/cli",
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
            "source_branch": "fix-cache",
            "target_branch": "main",
            "title": "Fix the cache key",
            "description": "Found by a session.",
        }))
    );
    assert_eq!(opened.key, request(42));
    assert_eq!(
        opened.url,
        "https://gitlab.example.com/acme/tools/cli/-/merge_requests/42"
    );
}

#[test]
fn a_connections_token_can_come_from_the_glab_login_of_its_host() {
    // glab knows instances by host, even when GitLab is served under a path.
    let cli = GitLab.login_cli("https://GitLab.example.com/gitlab/").unwrap();
    assert_eq!(cli.program, "glab");
    // `glab auth` has no `token`; this prints nothing for a host without a login.
    assert_eq!(
        cli.token_args,
        ["config", "get", "token", "--host", "gitlab.example.com"]
    );
    assert!(GitLab.login_cli("http://gitlab.example.com").is_none());
}

fn an_item(key: ItemKey, item_type: ItemType, state: ItemState) -> gargouille_model::Item {
    gargouille_model::Item {
        key,
        connection: "work".into(),
        item_type,
        title: "A merge request".into(),
        state,
        url: "https://gitlab.example.com/acme/tools/cli/-/merge_requests/12".into(),
        author: None,
        author_is_bot: false,
        created_at: None,
        updated_at: gargouille_model::Timestamp(0),
        labels: Vec::new(),
        stack: None,
        ext: None,
        author_avatar: None,
    }
}

fn merge_box(status: MergeStatus, auto_merge: bool, can_update_branch: bool) -> Vec<Section> {
    use gargouille_model::{Check, CheckConclusion, Mergeability};
    vec![
        Section::Merge(Mergeability {
            status,
            can_merge: false,
            can_bypass: false,
            can_update_branch,
            methods: vec![MergeMethod::Squash, MergeMethod::Merge],
            head_sha: "abc123".into(),
            auto_merge,
            queue: None,
            auto_merge_allowed: true,
            requirements: Vec::new(),
            messages: Vec::new(),
            delete_branch: None,
            can_push: None,
        }),
        Section::Checks(vec![Check {
            name: "pipeline".into(),
            status: CheckStatus::Completed,
            conclusion: Some(CheckConclusion::Failure),
            url: None,
            run_id: Some("700".into()),
            job_id: None,
            started_at: None,
            completed_at: None,
            steps: Vec::new(),
        }]),
    ]
}

/// Running job `job` of pipeline `run` again (the whole pipeline without a job).
fn rerun(run: &str, job: Option<&str>) -> Action {
    Action::Rerun {
        run_id: run.into(),
        job_id: job.map(Into::into),
    }
}

#[test]
fn a_pipeline_runs_again_as_it_ran_and_a_job_is_retried() {
    let (connector, _, write) = connector();
    let base = "/projects/acme%2Ftools%2Fcli";
    write
        .on(
            Method::Get,
            &format!("{base}/pipelines/700"),
            ok(r#"{"id": 700, "status": "failed", "source": "merge_request_event", "ref": "refs/merge-requests/12/head"}"#, &[]),
        )
        .on(
            Method::Post,
            &format!("{base}/merge_requests/12/pipelines"),
            ok(r#"{"id": 702, "status": "created"}"#, &[]),
        )
        .on(
            Method::Get,
            &format!("{base}/pipelines/701"),
            ok(r#"{"id": 701, "status": "success", "source": "push", "ref": "fix/parser"}"#, &[]),
        )
        .on(
            Method::Post,
            &format!("{base}/pipeline"),
            ok(r#"{"id": 703, "status": "created"}"#, &[]),
        )
        .on(
            Method::Post,
            &format!("{base}/jobs/31/retry"),
            ok(r#"{"id": 32, "status": "pending"}"#, &[]),
        );
    let on = Target {
        key: request(12),
        thread: None,
    };
    let perform = |action: Action| block_on(connector.perform(&on, &action));
    perform(rerun("700", None)).unwrap();
    perform(rerun("701", None)).unwrap();
    perform(rerun("700", Some("31"))).unwrap();
    let sent: Vec<_> = write
        .sent()
        .iter()
        .map(|request| (request.method, request.path.clone(), request.query.clone()))
        .collect();
    assert_eq!(
        sent,
        [
            (Method::Get, format!("{base}/pipelines/700"), Vec::new()),
            (Method::Post, format!("{base}/merge_requests/12/pipelines"), Vec::new()),
            (Method::Get, format!("{base}/pipelines/701"), Vec::new()),
            (
                Method::Post,
                format!("{base}/pipeline"),
                vec![("ref".to_owned(), "fix/parser".to_owned())]
            ),
            (Method::Post, format!("{base}/jobs/31/retry"), Vec::new()),
        ],
        "a merge request's pipeline is made again for it, a branch's for its branch"
    );
    for malformed in [rerun("7/x", None), rerun("700", Some("../31")), rerun("", None)] {
        assert!(perform(malformed).is_err(), "ids are numbers");
    }
    let issue = Target {
        key: ItemKey::issue("gitlab", "gitlab.example.com", "acme/tools/cli", 4),
        thread: None,
    };
    assert!(
        block_on(connector.perform(&issue, &rerun("700", None))).is_err(),
        "an issue has no pipeline"
    );
    assert_eq!(write.sent().len(), 5);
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
fn a_merge_requests_actions_follow_its_merge_box_and_pipeline() {
    let (connector, _, _) = connector();
    let open = an_item(request(12), ItemType::MergeRequest, ItemState::Open);
    let merge = |method| Action::Merge {
        method,
        head_sha: "abc123".into(),
        message: None,
        delete_branch: None,
    };
    assert_eq!(
        connector.actions(&open, &merge_box(MergeStatus::Behind, false, true)),
        [
            Action::MarkDone,
            Action::Comment { body: String::new() },
            Action::AssignToMe,
            merge(MergeMethod::Squash),
            merge(MergeMethod::Merge),
            Action::UpdateBranch { rebase: true },
            Action::RequestReview {
                reviewer: String::new()
            },
            review(Verdict::Comment),
            review(Verdict::Approve),
            Action::RerunFailed { run_id: "700".into() },
            rerun("700", None),
        ],
        "its failed pipeline retried, or run again"
    );
    let mut no_push = merge_box(MergeStatus::Behind, false, true);
    if let Section::Merge(merge) = &mut no_push[0] {
        merge.can_push = Some(false);
    }
    assert!(
        !connector
            .actions(&open, &no_push)
            .iter()
            .any(|action| matches!(action, Action::Rerun { .. })),
        "who may not push runs nothing again"
    );
    let mut running = merge_box(MergeStatus::Behind, false, true);
    if let Section::Checks(checks) = &mut running[1] {
        checks[0].status = CheckStatus::InProgress;
        checks[0].conclusion = None;
    }
    assert!(
        !connector
            .actions(&open, &running)
            .iter()
            .any(|action| matches!(action, Action::Rerun { .. })),
        "not while it runs"
    );
    let blocked = connector.actions(&open, &merge_box(MergeStatus::Blocked("ci".into()), false, false));
    assert!(blocked.contains(&Action::AutoMerge {
        enable: true,
        method: Some(MergeMethod::Squash)
    }));
    let on = connector.actions(&open, &merge_box(MergeStatus::Checking, true, false));
    assert!(on.contains(&Action::AutoMerge {
        enable: false,
        method: None
    }));

    let issue = an_item(
        ItemKey::issue("gitlab", "gitlab.example.com", "acme/tools/cli", 4),
        ItemType::Issue,
        ItemState::Closed,
    );
    assert_eq!(
        connector.actions(&issue, &[]),
        [Action::MarkDone, Action::Comment { body: String::new() }]
    );
}

const MR_12: &str = "/projects/acme%2Ftools%2Fcli/merge_requests/12";

fn on(key: ItemKey) -> Target {
    Target { key, thread: None }
}
const HEAD: &str = "2222222222222222222222222222222222222222";

fn line(path: &str, side: Side, start_line: Option<u32>, line: u32, body: &str) -> LineComment {
    LineComment {
        path: path.into(),
        side,
        start_line,
        line,
        body: body.into(),
    }
}

#[test]
fn a_review_is_drafts_its_summary_among_them_approved_then_published_together() {
    let (connector, _, write) = connector();
    write
        .on(Method::Get, MR_12, ok(fixture!("review-merge-request-12.json"), &[]))
        .on(
            Method::Get,
            &format!("{MR_12}/diffs"),
            ok(fixture!("review-diffs-12.json"), &[]),
        )
        .on(Method::Post, &format!("{MR_12}/draft_notes"), ok(r#"{"id": 1}"#, &[]))
        .on(Method::Post, &format!("{MR_12}/draft_notes"), ok(r#"{"id": 2}"#, &[]))
        .on(Method::Post, &format!("{MR_12}/draft_notes"), ok(r#"{"id": 3}"#, &[]))
        .on(
            Method::Get,
            &format!("{MR_12}/approvals"),
            ok(r#"{"user_has_approved": false}"#, &[]),
        )
        .on(Method::Post, &format!("{MR_12}/approve"), ok("{}", &[]))
        .on(
            Method::Post,
            &format!("{MR_12}/draft_notes/bulk_publish"),
            ok("", &QUOTA),
        );
    let action = Action::Review {
        verdict: Verdict::Approve,
        body: "Thanks!".into(),
        comments: vec![
            // An unchanged line: GitLab wants it on both sides.
            line("src/lib.rs", Side::New, None, 1, "Fine."),
            line("src/lib.rs", Side::New, Some(2), 3, "Why `u8`?"),
        ],
        head: Some(HEAD.into()),
    };

    let receipt = block_on(connector.perform(&on(request(12)), &action)).unwrap();

    let sent = write.sent();
    let asked: Vec<_> = sent
        .iter()
        .map(|request| (request.method, request.path.trim_start_matches(MR_12)))
        .collect();
    // Nothing is public before the approval went through: a retry adds nothing twice.
    assert_eq!(
        asked,
        [
            (Method::Get, ""),
            (Method::Get, "/diffs"),
            (Method::Post, "/draft_notes"),
            (Method::Post, "/draft_notes"),
            (Method::Post, "/draft_notes"),
            (Method::Get, "/approvals"),
            (Method::Post, "/approve"),
            (Method::Post, "/draft_notes/bulk_publish"),
        ]
    );
    let refs = serde_json::json!({
        "position_type": "text",
        "base_sha": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
        "start_sha": "cccccccccccccccccccccccccccccccccccccccc",
        "head_sha": HEAD,
        "old_path": "src/lib.rs",
        "new_path": "src/lib.rs",
    });
    // The summary first, a draft without a place: published with the rest.
    assert_eq!(sent[2].body, Some(serde_json::json!({"note": "Thanks!"})));
    let mut first = refs.clone();
    first["old_line"] = 1.into();
    first["new_line"] = 1.into();
    assert_eq!(
        sent[3].body,
        Some(serde_json::json!({"note": "Fine.", "position": first}))
    );
    // Several lines: on the last, saying which (GitLab's own ranges want its line codes).
    let mut second = refs;
    second["new_line"] = 3.into();
    assert_eq!(
        sent[4].body,
        Some(serde_json::json!({"note": "Lines 2–3: Why `u8`?", "position": second}))
    );
    assert_eq!(sent[6].body, Some(serde_json::json!({"sha": HEAD})));
    assert!(receipt.quota.is_some());
}

#[test]
fn a_review_whose_approval_fails_takes_back_its_drafts_and_publishes_nothing() {
    let (connector, _, write) = connector();
    write
        .on(Method::Get, MR_12, ok(fixture!("review-merge-request-12.json"), &[]))
        .on(
            Method::Get,
            &format!("{MR_12}/diffs"),
            ok(fixture!("review-diffs-12.json"), &[]),
        )
        .on(Method::Post, &format!("{MR_12}/draft_notes"), ok(r#"{"id": 1}"#, &[]))
        .on(Method::Post, &format!("{MR_12}/draft_notes"), ok(r#"{"id": 2}"#, &[]))
        .on(
            Method::Get,
            &format!("{MR_12}/approvals"),
            ok(r#"{"user_has_approved": false}"#, &[]),
        )
        .on(Method::Post, &format!("{MR_12}/approve"), status(401))
        .on(Method::Delete, &format!("{MR_12}/draft_notes/1"), status(204))
        .on(Method::Delete, &format!("{MR_12}/draft_notes/2"), status(204));
    let action = Action::Review {
        verdict: Verdict::Approve,
        body: "Thanks!".into(),
        comments: vec![line("src/lib.rs", Side::New, None, 1, "Fine.")],
        head: Some(HEAD.into()),
    };

    assert!(block_on(connector.perform(&on(request(12)), &action)).is_err());

    let sent = write.sent();
    let deleted: Vec<_> = sent
        .iter()
        .filter(|request| request.method == Method::Delete)
        .map(|request| request.path.trim_start_matches(MR_12))
        .collect();
    assert_eq!(deleted, ["/draft_notes/1", "/draft_notes/2"]);
    assert!(
        sent.iter().all(|request| !request.path.ends_with("/bulk_publish")),
        "nothing published"
    );
}

#[test]
fn an_approval_already_given_is_not_asked_again() {
    let (connector, _, write) = connector();
    write
        .on(Method::Get, MR_12, ok(fixture!("review-merge-request-12.json"), &[]))
        .on(Method::Post, &format!("{MR_12}/draft_notes"), ok(r#"{"id": 1}"#, &[]))
        .on(
            Method::Get,
            &format!("{MR_12}/approvals"),
            ok(r#"{"user_has_approved": true}"#, &[]),
        )
        .on(Method::Post, &format!("{MR_12}/draft_notes/bulk_publish"), status(204));
    let action = Action::Review {
        verdict: Verdict::Approve,
        body: "Still fine.".into(),
        comments: Vec::new(),
        head: Some(HEAD.into()),
    };

    block_on(connector.perform(&on(request(12)), &action)).unwrap();

    assert!(write.sent().iter().all(|request| !request.path.ends_with("/approve")));
}

#[test]
fn a_line_comment_goes_to_the_file_on_its_side_when_another_took_its_path() {
    // `src/a.rs` deleted while `src/b.rs` is renamed to it; `src/c.rs` renamed to `src/d.rs`
    // while a new `src/c.rs` is added. The entries that cannot have the side come first.
    let diffs = serde_json::json!([
        {"old_path": "src/a.rs", "new_path": "src/a.rs", "deleted_file": true,
         "diff": "@@ -1,2 +0,0 @@\n-gone\n-gone too\n"},
        {"old_path": "src/b.rs", "new_path": "src/a.rs", "renamed_file": true,
         "diff": "@@ -1,2 +1,2 @@\n kept\n-old\n+new\n"},
        {"old_path": "src/c.rs", "new_path": "src/c.rs", "new_file": true,
         "diff": "@@ -0,0 +1,2 @@\n+fresh\n+fresh too\n"},
        {"old_path": "src/c.rs", "new_path": "src/d.rs", "renamed_file": true,
         "diff": "@@ -1,2 +1,2 @@\n kept\n-was\n+is\n"}
    ]);
    let (connector, _, write) = connector();
    write
        .on(Method::Get, MR_12, ok(fixture!("review-merge-request-12.json"), &[]))
        .on(Method::Get, &format!("{MR_12}/diffs"), ok(&diffs.to_string(), &[]))
        .on(Method::Post, &format!("{MR_12}/draft_notes"), ok(r#"{"id": 1}"#, &[]))
        .on(Method::Post, &format!("{MR_12}/draft_notes"), ok(r#"{"id": 2}"#, &[]))
        .on(Method::Post, &format!("{MR_12}/draft_notes/bulk_publish"), status(204));
    let action = Action::Review {
        verdict: Verdict::Comment,
        body: String::new(),
        comments: vec![
            line("src/a.rs", Side::New, None, 2, "On the renamed file."),
            line("src/c.rs", Side::Old, None, 2, "On the file renamed away."),
        ],
        head: Some(HEAD.into()),
    };

    block_on(connector.perform(&on(request(12)), &action)).unwrap();

    let sent = write.sent();
    let position = |at: usize| sent[at].body.as_ref().unwrap()["position"].clone();
    assert_eq!(position(2)["old_path"], "src/b.rs");
    assert_eq!(position(2)["new_path"], "src/a.rs");
    assert_eq!(position(2)["new_line"], 2);
    assert_eq!(position(3)["old_path"], "src/c.rs");
    assert_eq!(position(3)["new_path"], "src/d.rs");
    assert_eq!(position(3)["old_line"], 2);
}

#[test]
fn a_review_without_its_commits_shas_sends_nothing() {
    // GitLab gave no base or start (still computing the diff): no place for a line.
    let (connector, _, write) = connector();
    write.on(Method::Get, MR_12, ok(fixture!("review-merge-request-nulls.json"), &[]));
    let action = Action::Review {
        verdict: Verdict::Comment,
        body: String::new(),
        comments: vec![line("src/lib.rs", Side::New, None, 1, "Fine.")],
        head: Some(HEAD.into()),
    };
    assert!(matches!(
        block_on(connector.perform(&on(request(12)), &action)),
        Err(Error::Other(_))
    ));
    // No head either: no approval on an empty `sha`.
    write.on(
        Method::Get,
        MR_12,
        ok(
            r#"{"iid": 12, "diff_refs": {"base_sha": "", "start_sha": null, "head_sha": ""}}"#,
            &[],
        ),
    );
    let approve = Action::Review {
        verdict: Verdict::Approve,
        body: String::new(),
        comments: vec![line("src/lib.rs", Side::New, None, 1, "Fine.")],
        head: None,
    };
    assert!(matches!(
        block_on(connector.perform(&on(request(12)), &approve)),
        Err(Error::Other(_))
    ));
    // A head that is no commit is refused before anything is asked.
    let odd = Action::Review {
        verdict: Verdict::Approve,
        body: String::new(),
        comments: Vec::new(),
        head: Some(String::new()),
    };
    assert!(block_on(connector.perform(&on(request(12)), &odd)).is_err());
    assert_eq!(write.sent().len(), 2);
    assert!(write.sent().iter().all(|request| request.method == Method::Get));
}

#[test]
fn a_review_on_a_head_that_moved_or_a_line_not_shown_sends_nothing() {
    let (connector, _, write) = connector();
    write.on(Method::Get, MR_12, ok(fixture!("review-merge-request-12.json"), &[]));
    let moved = Action::Review {
        verdict: Verdict::Approve,
        body: String::new(),
        comments: Vec::new(),
        head: Some("3333333333333333333333333333333333333333".into()),
    };
    assert!(matches!(
        block_on(connector.perform(&on(request(12)), &moved)),
        Err(Error::Other(_))
    ));

    write
        .on(Method::Get, MR_12, ok(fixture!("review-merge-request-12.json"), &[]))
        .on(
            Method::Get,
            &format!("{MR_12}/diffs"),
            ok(fixture!("review-diffs-12.json"), &[]),
        );
    let elsewhere = Action::Review {
        verdict: Verdict::Comment,
        body: String::new(),
        comments: vec![line("src/lib.rs", Side::New, None, 40, "Here?")],
        head: Some(HEAD.into()),
    };
    assert!(matches!(
        block_on(connector.perform(&on(request(12)), &elsewhere)),
        Err(Error::Other(_))
    ));
    assert!(write.sent().iter().all(|request| request.method == Method::Get));

    // Nothing said, or changes asked (GitLab has no such verdict here).
    for verdict in [Verdict::Comment, Verdict::RequestChanges] {
        assert!(block_on(connector.perform(&on(request(12)), &review(verdict))).is_err());
    }
}

#[test]
fn a_reply_is_a_note_in_its_discussion() {
    let (connector, _, write) = connector();
    write.on(
        Method::Post,
        &format!("{MR_12}/discussions/d2/notes"),
        ok(r#"{"id": 10}"#, &[]),
    );
    let reply = Action::Reply {
        thread: "d2".into(),
        body: "Done.".into(),
    };
    block_on(connector.perform(&on(request(12)), &reply)).unwrap();
    assert_eq!(write.sent()[0].body, Some(serde_json::json!({"body": "Done."})));

    let escape = Action::Reply {
        thread: "../../notes".into(),
        body: "Done.".into(),
    };
    assert!(block_on(connector.perform(&on(request(12)), &escape)).is_err());
    assert_eq!(write.sent().len(), 1);
}

#[test]
fn a_comment_is_a_note_on_the_merge_request_or_the_issue() {
    let (connector, read, write) = connector();
    write
        .on(
            Method::Post,
            "/projects/acme%2Ftools%2Fcli/merge_requests/12/notes",
            ok(r#"{"id": 9, "body": "Looks good"}"#, &QUOTA),
        )
        .on(
            Method::Post,
            "/projects/acme%2Ftools%2Fcli/issues/4/notes",
            ok(r#"{"id": 10, "body": "Same here"}"#, &[]),
        );
    let on = |key| Target { key, thread: None };
    let receipt = block_on(connector.perform(
        &on(request(12)),
        &Action::Comment {
            body: "Looks good".into(),
        },
    ))
    .unwrap();
    assert!(receipt.quota.is_some());
    block_on(connector.perform(
        &on(ItemKey::issue("gitlab", "gitlab.example.com", "acme/tools/cli", 4)),
        &Action::Comment {
            body: "Same here".into(),
        },
    ))
    .unwrap();
    assert_eq!(read.sent(), Vec::new());
    assert_eq!(write.sent()[0].body, Some(serde_json::json!({"body": "Looks good"})));
    assert_eq!(write.sent().len(), 2);
}

#[test]
fn a_merge_request_merges_rebases_retries_and_merges_when_the_pipeline_succeeds() {
    let (connector, _, write) = connector();
    let base = "/projects/acme%2Ftools%2Fcli";
    let merged = r#"{"iid": 12, "state": "merged"}"#;
    write
        .on(Method::Put, &format!("{base}/merge_requests/12/merge"), ok(merged, &[]))
        .on(Method::Put, &format!("{base}/merge_requests/12/merge"), ok(merged, &[]))
        .on(
            Method::Post,
            &format!("{base}/merge_requests/12/cancel_merge_when_pipeline_succeeds"),
            ok(merged, &[]),
        )
        .on(
            Method::Put,
            &format!("{base}/merge_requests/12/rebase"),
            ok(r#"{"rebase_in_progress": true}"#, &[]),
        )
        .on(Method::Post, &format!("{base}/pipelines/700/retry"), ok("{}", &[]));
    let on = Target {
        key: request(12),
        thread: None,
    };
    let perform = |action: Action| block_on(connector.perform(&on, &action));
    perform(Action::Merge {
        method: MergeMethod::Squash,
        head_sha: "abc123".into(),
        message: None,
        delete_branch: None,
    })
    .unwrap();
    perform(Action::AutoMerge {
        enable: true,
        method: Some(MergeMethod::Merge),
    })
    .unwrap();
    perform(Action::AutoMerge {
        enable: false,
        method: None,
    })
    .unwrap();
    perform(Action::UpdateBranch { rebase: true }).unwrap();
    perform(Action::RerunFailed { run_id: "700".into() }).unwrap();
    let sent = write.sent();
    assert_eq!(sent[0].body, Some(serde_json::json!({"sha": "abc123", "squash": true})));
    assert_eq!(
        sent[1].body,
        Some(serde_json::json!({"squash": false, "auto_merge": true, "merge_when_pipeline_succeeds": true}))
    );
    assert_eq!(sent.len(), 5);
    assert!(matches!(
        perform(Action::UpdateBranch { rebase: false }),
        Err(Error::Unsupported)
    ));
    assert!(perform(Action::RerunFailed { run_id: "7/x".into() }).is_err());
}

#[test]
fn open_merge_requests_that_need_me_are_read_in_the_background() {
    let (connector, _, _) = connector();
    let item = |item_type, state| gargouille_model::Item {
        key: request(4),
        connection: "work".into(),
        item_type,
        title: "Fix".into(),
        state,
        url: "https://gitlab.example.com/acme/tools/cli/-/merge_requests/4".into(),
        author: None,
        author_is_bot: false,
        created_at: None,
        updated_at: gargouille_model::Timestamp(0),
        labels: Vec::new(),
        stack: None,
        ext: None,
        author_avatar: None,
    };
    let reads = |item: &gargouille_model::Item, care| connector.reads_in_background(item, Some(care));
    let open = item(ItemType::MergeRequest, ItemState::Open);

    assert!(reads(&open, Care::NeedsMe));
    assert!(reads(&item(ItemType::MergeRequest, ItemState::Draft), Care::NeedsMe));
    assert!(!reads(&open, Care::Later));
    assert!(!reads(&item(ItemType::MergeRequest, ItemState::Merged), Care::NeedsMe));
    assert!(
        !reads(&item(ItemType::Issue, ItemState::Open), Care::NeedsMe),
        "an issue: only when opened"
    );
}

// ----- one item by its key -----

fn look_up(connector: &GitLabConnector, key: ItemKey) -> Vec<gargouille_model::Item> {
    block_on(connector.lookup(&gargouille_source::Lookup::Reference(key))).unwrap()
}

#[test]
fn a_merge_request_is_read_by_its_key() {
    let (connector, read, _) = connector();
    read.on(
        Method::Get,
        "/projects/acme%2Ftools%2Fcli/merge_requests/12",
        ok(fixture!("merge-request-12-item.json"), &[]),
    );

    let found = look_up(&connector, request(12));

    assert_eq!(found.len(), 1);
    assert_eq!(found[0].key, request(12));
    assert_eq!(
        (found[0].item_type, found[0].state, found[0].title.as_str()),
        (ItemType::MergeRequest, ItemState::Open, "Retry the upload")
    );
    assert_eq!(found[0].connection, "work");
}

#[test]
fn a_merge_request_closed_unmerged_is_closed() {
    let (connector, read, _) = connector();
    let closed = fixture!("merge-request-12-item.json").replace("\"opened\"", "\"closed\"");
    read.on(
        Method::Get,
        "/projects/acme%2Ftools%2Fcli/merge_requests/12",
        ok(&closed, &[]),
    );

    assert_eq!(look_up(&connector, request(12))[0].state, ItemState::Closed);
}

#[test]
fn an_issue_is_read_by_its_key() {
    let (connector, read, _) = connector();
    read.on(
        Method::Get,
        "/projects/acme%2Ftools%2Fcli/issues/5",
        ok(fixture!("issue-5.json"), &[]),
    );
    let key = ItemKey::issue("gitlab", "gitlab.example.com", "acme/tools/cli", 5);

    let found = look_up(&connector, key.clone());

    assert_eq!(found.len(), 1);
    assert_eq!(found[0].key, key);
    assert_eq!(
        (found[0].item_type, found[0].state, found[0].title.as_str()),
        (ItemType::Issue, ItemState::Done, "Uploads time out")
    );
}

#[test]
fn an_item_not_found_is_nothing() {
    let (connector, read, _) = connector();
    read.on(
        Method::Get,
        "/projects/acme%2Ftools%2Fcli/merge_requests/99",
        status(404),
    );
    assert_eq!(look_up(&connector, request(99)), Vec::new());
}

// ----- one item read again, conditionally -----

/// GitLab's `ETag`s are weak: one sent back in any other form gets a 200.
#[test]
fn a_merge_request_read_again_sends_its_weak_etag_as_received_and_is_unchanged_on_a_304() {
    let (connector, read, _) = connector();
    read.on(Method::Get, MR_12, status(304));
    let etag = "W/\"5d4f\"";

    let fetched = block_on(connector.item(&request(12), Some(&Validator(etag.to_owned())))).unwrap();

    assert_eq!(fetched, Fetched::Unchanged);
    let sent: Vec<_> = read
        .sent()
        .into_iter()
        .map(|request| (request.path, request.etag))
        .collect();
    assert_eq!(sent, [(MR_12.to_owned(), Some(etag.to_owned()))]);
}

#[test]
fn a_merge_request_read_again_gives_its_item_and_etag_when_changed() {
    let (connector, read, _) = connector();
    read.on(
        Method::Get,
        MR_12,
        ok(fixture!("merge-request-12-item.json"), &[("etag", "W/\"6e50\"")]),
    );

    let Fetched::Fresh { value, validator } =
        block_on(connector.item(&request(12), Some(&Validator("W/\"5d4f\"".to_owned())))).unwrap()
    else {
        panic!("a 200 is a fresh item");
    };

    assert_eq!((value.key, value.state), (request(12), ItemState::Open));
    assert_eq!(validator, Some(Validator("W/\"6e50\"".to_owned())));
}

#[test]
fn an_issue_read_again_is_asked_of_the_issues_endpoint() {
    let (connector, read, _) = connector();
    read.on(
        Method::Get,
        "/projects/acme%2Ftools%2Fcli/issues/5",
        ok(fixture!("issue-5.json"), &[]),
    );
    let key = ItemKey::issue("gitlab", "gitlab.example.com", "acme/tools/cli", 5);

    let Fetched::Fresh { value, validator } = block_on(connector.item(&key, None)).unwrap() else {
        panic!("a 200 is a fresh item");
    };

    assert_eq!((value.key, value.state), (key, ItemState::Done));
    assert_eq!(validator, None, "no ETag answered, none kept");
}

#[test]
fn an_item_read_again_that_is_gone_is_not_found() {
    let (connector, read, _) = connector();
    read.on(
        Method::Get,
        "/projects/acme%2Ftools%2Fcli/merge_requests/99",
        status(404),
    );
    assert!(matches!(
        block_on(connector.item(&request(99), None)),
        Err(Error::NotFound)
    ));
    let elsewhere = ItemKey::change("gitlab", "gitlab.other.com", "acme/tools/cli", 12);
    assert!(matches!(
        block_on(connector.item(&elsewhere, None)),
        Err(Error::NotFound)
    ));
    assert_eq!(read.sent().len(), 1, "nothing asked of a host it does not read");
}

// ----- details read again, conditionally -----

const MR_12_NOTES: &str = "/projects/acme%2Ftools%2Fcli/merge_requests/12/notes";
const ISSUE_4: &str = "/projects/acme%2Ftools%2Fcli/issues/4";
const ISSUE_4_JSON: &str = r#"{"iid": 4, "title": "Crash", "state": "opened", "web_url": "https://gitlab.example.com/acme/tools/cli/-/issues/4",
  "updated_at": "2026-11-02T08:00:00Z", "description": "It crashes.", "user_notes_count": 0}"#;

/// The details' validator: the item's `ETag`, then its notes'.
fn details_validator(item: &str, notes: &str) -> Validator {
    Validator(format!("{item}\n{notes}"))
}

/// Each request sent: its path and the `ETag` it was conditional on.
fn sent_etags(read: &Replay) -> Vec<(String, Option<String>)> {
    read.sent()
        .into_iter()
        .map(|request| (request.path, request.etag))
        .collect()
}

/// Whether `sections` hold a discussion: a full read.
fn has_discussion(sections: &[Section]) -> bool {
    sections.iter().any(|section| matches!(section, Section::Discussion(_)))
}

/// Merge request 12's routes, its endpoint and its notes answering first with `ETag`s.
fn merge_request_routes_with_etags(read: &Replay, item: &str, notes: &str) {
    read.on(
        Method::Get,
        MR_12,
        ok(fixture!("merge-request-12.json"), &[("etag", item)]),
    )
    .on(
        Method::Get,
        MR_12_NOTES,
        ok(fixture!("notes-12.json"), &[("etag", notes)]),
    );
    merge_request_routes(read, Ok(fixture!("approval-state-12.json")));
}

#[test]
fn merge_request_details_changed_are_read_whole_with_both_etags_as_their_validator() {
    let (connector, read, _) = connector();
    merge_request_routes_with_etags(&read, "W/\"m1\"", "W/\"n1\"");
    let cached = details_validator("W/\"m0\"", "W/\"n0\"");

    let Fetched::Fresh { value, validator } = block_on(connector.details(&request(12), Some(&cached))).unwrap() else {
        panic!("a 200 on the merge request is a full read");
    };

    assert!(has_discussion(&value));
    assert_eq!(validator, Some(details_validator("W/\"m1\"", "W/\"n1\"")));
    let sent = sent_etags(&read);
    assert_eq!(sent[0], (MR_12.to_owned(), Some("W/\"m0\"".to_owned())));
    let notes: Vec<_> = sent.iter().filter(|(path, _)| path == MR_12_NOTES).collect();
    assert_eq!(notes, [&(MR_12_NOTES.to_owned(), None)], "the notes read once, whole");
    assert_eq!(
        sent.iter().filter(|(path, _)| path == MR_12).count(),
        1,
        "the merge request's body is reused"
    );
}

#[test]
fn merge_request_details_read_for_the_first_time_keep_both_etags() {
    let (connector, read, _) = connector();
    merge_request_routes_with_etags(&read, "W/\"m1\"", "W/\"n1\"");

    let Fetched::Fresh { validator, .. } = block_on(connector.details(&request(12), None)).unwrap() else {
        panic!("details are always read without a validator");
    };

    assert_eq!(validator, Some(details_validator("W/\"m1\"", "W/\"n1\"")));
    assert!(sent_etags(&read).iter().all(|(_, etag)| etag.is_none()));
}

#[test]
fn merge_request_details_with_an_empty_etag_keep_no_validator() {
    for (item, notes) in [("", "W/\"n1\""), ("W/\"m1\"", "")] {
        let (connector, read, _) = connector();
        merge_request_routes_with_etags(&read, item, notes);

        let Fetched::Fresh { validator, .. } = block_on(connector.details(&request(12), None)).unwrap() else {
            panic!("details are always read without a validator");
        };

        assert_eq!(validator, None, "{item:?} {notes:?}");
    }
}

#[test]
fn merge_request_details_without_an_etag_keep_no_validator() {
    let (connector, read, _) = connector();
    read.on(
        Method::Get,
        MR_12,
        ok(fixture!("merge-request-12.json"), &[("etag", "W/\"m1\"")]),
    );
    // The notes answer without one.
    merge_request_routes(&read, Ok(fixture!("approval-state-12.json")));

    let Fetched::Fresh { validator, .. } = block_on(connector.details(&request(12), None)).unwrap() else {
        panic!("details are always read without a validator");
    };

    assert_eq!(validator, None);
}

/// Unchanged costs two requests, each sent back the stored weak `ETag` as received.
#[test]
fn merge_request_details_unchanged_are_two_not_modified() {
    let (connector, read, _) = connector();
    read.on(Method::Get, MR_12, status(304))
        .on(Method::Get, MR_12_NOTES, status(304));
    let cached = details_validator("W/\"m0\"", "W/\"n0\"");

    let fetched = block_on(connector.details(&request(12), Some(&cached))).unwrap();

    assert_eq!(fetched, Fetched::Unchanged);
    assert_eq!(
        sent_etags(&read),
        [
            (MR_12.to_owned(), Some("W/\"m0\"".to_owned())),
            (MR_12_NOTES.to_owned(), Some("W/\"n0\"".to_owned())),
        ]
    );
    let query = &read.sent()[1].query;
    for (name, value) in [("sort", "desc"), ("order_by", "created_at"), ("per_page", "100")] {
        assert!(
            query.contains(&(name.to_owned(), value.to_owned())),
            "the notes' first page as a full read asks it: {name}"
        );
    }
}

/// A new note (a comment, an approval: GitLab writes a system note for it) leaves the merge
/// request's `ETag` as it was.
#[test]
fn merge_request_details_with_new_notes_are_read_whole_reusing_the_notes() {
    let (connector, read, _) = connector();
    read.on(Method::Get, MR_12, status(304));
    merge_request_routes_with_etags(&read, "W/\"m0\"", "W/\"n1\"");
    let cached = details_validator("W/\"m0\"", "W/\"n0\"");

    let Fetched::Fresh { value, validator } = block_on(connector.details(&request(12), Some(&cached))).unwrap() else {
        panic!("new notes are a full read");
    };

    assert!(has_discussion(&value));
    assert_eq!(validator, Some(details_validator("W/\"m0\"", "W/\"n1\"")));
    let sent = sent_etags(&read);
    let notes: Vec<_> = sent.iter().filter(|(path, _)| path == MR_12_NOTES).collect();
    assert_eq!(
        notes,
        [&(MR_12_NOTES.to_owned(), Some("W/\"n0\"".to_owned()))],
        "the notes' 200 is reused"
    );
    let item: Vec<_> = sent.iter().filter(|(path, _)| path == MR_12).collect();
    assert_eq!(
        item,
        [
            &(MR_12.to_owned(), Some("W/\"m0\"".to_owned())),
            &(MR_12.to_owned(), None)
        ],
        "the merge request read again, whole"
    );
}

#[test]
fn merge_request_details_with_a_validator_not_theirs_are_read_unconditionally() {
    // An `ETag` holds no line break: one in an `If-None-Match` header fails the request.
    for cached in [
        "W/\"m0\"",
        "W/\"m0\"\n",
        "\nW/\"n0\"",
        "",
        "W/\"m0\"\nW/\"n0\"\nW/\"x0\"",
        "W/\"m0\"\nW/\"n0\"\n",
        "W/\"m0\"\r\nW/\"n0\"",
        "W/\"m0\"\nW/\"n0\"\r",
    ] {
        let (connector, read, _) = connector();
        merge_request_routes_with_etags(&read, "W/\"m1\"", "W/\"n1\"");

        let Fetched::Fresh { validator, .. } =
            block_on(connector.details(&request(12), Some(&Validator(cached.to_owned())))).unwrap()
        else {
            panic!("{cached:?}: a full read");
        };

        assert_eq!(validator, Some(details_validator("W/\"m1\"", "W/\"n1\"")), "{cached:?}");
        assert!(
            sent_etags(&read).iter().all(|(_, etag)| etag.is_none()),
            "{cached:?}: nothing conditional"
        );
    }
}

/// Issue 4's routes but the issue and its notes, which `read` answers first.
fn issue_routes(read: &Replay) {
    read.on(Method::Get, "/user", ok(r#"{"username": "me"}"#, &[])).on(
        Method::Get,
        &format!("{ISSUE_4}/closed_by"),
        ok("[]", &[]),
    );
    no_resource_events(read, ISSUE_4);
}

#[test]
fn issue_details_are_read_conditionally_on_the_issue_and_its_notes() {
    let notes = format!("{ISSUE_4}/notes");
    let cached = details_validator("W/\"i0\"", "W/\"n0\"");

    // Changed: read whole, both ETags kept.
    let (gitlab, read, _) = connector();
    read.on(Method::Get, ISSUE_4, ok(ISSUE_4_JSON, &[("etag", "W/\"i1\"")]))
        .on(Method::Get, &notes, ok("[]", &[("etag", "W/\"n1\"")]));
    issue_routes(&read);
    let Fetched::Fresh { value, validator } = block_on(gitlab.details(&issue(4), Some(&cached))).unwrap() else {
        panic!("a 200 on the issue is a full read");
    };
    assert!(has_discussion(&value));
    assert_eq!(validator, Some(details_validator("W/\"i1\"", "W/\"n1\"")));
    let sent = sent_etags(&read);
    assert_eq!(sent[0], (ISSUE_4.to_owned(), Some("W/\"i0\"".to_owned())));
    assert_eq!(sent.iter().filter(|(path, _)| *path == notes).count(), 1);

    // Unchanged: two 304s.
    let (gitlab, read, _) = connector();
    read.on(Method::Get, ISSUE_4, status(304))
        .on(Method::Get, &notes, status(304));
    assert_eq!(
        block_on(gitlab.details(&issue(4), Some(&cached))).unwrap(),
        Fetched::Unchanged
    );
    assert_eq!(
        sent_etags(&read),
        [
            (ISSUE_4.to_owned(), Some("W/\"i0\"".to_owned())),
            (notes.clone(), Some("W/\"n0\"".to_owned())),
        ]
    );

    // New notes: read whole, the notes reused.
    let (gitlab, read, _) = connector();
    read.on(Method::Get, ISSUE_4, status(304))
        .on(Method::Get, ISSUE_4, ok(ISSUE_4_JSON, &[("etag", "W/\"i0\"")]))
        .on(Method::Get, &notes, ok("[]", &[("etag", "W/\"n1\"")]));
    issue_routes(&read);
    let Fetched::Fresh { value, validator } = block_on(gitlab.details(&issue(4), Some(&cached))).unwrap() else {
        panic!("new notes are a full read");
    };
    assert!(has_discussion(&value));
    assert_eq!(validator, Some(details_validator("W/\"i0\"", "W/\"n1\"")));
    assert_eq!(sent_etags(&read).iter().filter(|(path, _)| *path == notes).count(), 1);

    // A validator not theirs: unconditional.
    let (gitlab, read, _) = connector();
    read.on(Method::Get, ISSUE_4, ok(ISSUE_4_JSON, &[("etag", "W/\"i1\"")]))
        .on(Method::Get, &notes, ok("[]", &[("etag", "W/\"n1\"")]));
    issue_routes(&read);
    let Fetched::Fresh { validator, .. } =
        block_on(gitlab.details(&issue(4), Some(&Validator("W/\"i0\"".to_owned())))).unwrap()
    else {
        panic!("a full read");
    };
    assert_eq!(validator, Some(details_validator("W/\"i1\"", "W/\"n1\"")));
    assert!(sent_etags(&read).iter().all(|(_, etag)| etag.is_none()));
}

/// A project's path from untrusted text with a dot segment reaches no endpoint.
#[test]
fn a_path_with_dot_segments_is_not_looked_up() {
    let (connector, read, _) = connector();
    for path in ["acme/../cli", "acme/tools/..", "acme/%2e%2e/cli"] {
        let key = ItemKey::change("gitlab", "gitlab.example.com", path, 12);
        assert_eq!(look_up(&connector, key), Vec::new());
    }
    assert_eq!(read.sent().len(), 0, "nothing sent");
    assert_eq!(
        GitLab.parse_link("https://gitlab.example.com/acme/../cli/-/merge_requests/12"),
        None
    );
}

// ----- what is assigned to me, what I opened -----

/// Each of the three feeds: its list, what it asks, why its items are here.
#[test]
fn assigned_issues_and_assigned_or_authored_merge_requests_are_listed_with_their_reason() {
    for (kind, path, scope, fixture, key, reason) in [
        (
            "assigned_issues",
            "/issues",
            "assigned_to_me",
            fixture!("assigned-issues.json"),
            "gitlab:gitlab.example.com/acme/tools/cli#7",
            Reason::Assigned,
        ),
        (
            "assigned_merge_requests",
            "/merge_requests",
            "assigned_to_me",
            fixture!("mine-merge-requests.json"),
            "gitlab:gitlab.example.com/acme/tools/cli!12",
            Reason::Assigned,
        ),
        (
            "authored_merge_requests",
            "/merge_requests",
            "created_by_me",
            fixture!("mine-merge-requests.json"),
            "gitlab:gitlab.example.com/acme/tools/cli!12",
            Reason::Author,
        ),
    ] {
        let (connector, read, _) = connector();
        let next = format!(r#"<https://gitlab.example.com/api/v4{path}?page=2>; rel="next""#);
        read.on(
            Method::Get,
            path,
            ok(
                fixture,
                &[("link", &next), ("etag", "W/\"m1\""), QUOTA[0], QUOTA[1], QUOTA[2]],
            ),
        )
        .on(Method::Get, &format!("/api/v4{path}?page=2"), ok("[]", &[]));
        let report = Recorded::default();

        let poll = block_on(connector.poll(&feed(kind), &FeedState::default(), &report)).unwrap();

        let summary: Vec<_> = poll
            .entries
            .iter()
            .map(|entry| (entry.item.key.to_string(), entry.item.state, entry.reason))
            .collect();
        assert_eq!(summary, [(key.to_owned(), ItemState::Open, Some(reason))], "{kind}");
        assert!(poll.complete, "{kind}");
        assert_eq!(poll.quota.map(|quota| quota.remaining), Some(1990), "{kind}");
        assert_eq!(poll.state.etag, None, "{kind}: two pages are read in full next time");
        assert_eq!(
            report.entries.lock().unwrap().len(),
            1,
            "{kind}: the first page shows first"
        );
        let asked = &read.sent()[0];
        for wanted in [("scope", scope), ("state", "opened"), ("order_by", "updated_at")] {
            assert!(
                asked.query.contains(&(wanted.0.to_owned(), wanted.1.to_owned())),
                "{kind}: {wanted:?}"
            );
        }
        assert_eq!(read.sent().len(), 2, "{kind}: no user asked");
    }
}

#[test]
fn a_list_on_one_page_is_asked_again_conditionally() {
    let (connector, read, _) = connector();
    read.on(
        Method::Get,
        "/issues",
        ok(fixture!("assigned-issues.json"), &[("etag", "W/\"i1\"")]),
    )
    .on(Method::Get, "/issues", status(304));

    let first = block_on(connector.poll(&feed("assigned_issues"), &FeedState::default(), &Unreported)).unwrap();
    assert_eq!(first.state.etag.as_deref(), Some("W/\"i1\""));
    let again = block_on(connector.poll(&feed("assigned_issues"), &first.state, &Unreported)).unwrap();

    assert!(again.unchanged && again.entries.is_empty());
    assert_eq!(again.state.etag.as_deref(), Some("W/\"i1\""));
    assert_eq!(read.sent()[1].etag.as_deref(), Some("W/\"i1\""));
}

#[test]
fn a_spent_quota_fails_the_assigned_feeds() {
    let (connector, read, _) = connector();
    read.on(
        Method::Get,
        "/merge_requests",
        Response {
            status: 429,
            headers: vec![
                ("ratelimit-remaining".into(), "0".into()),
                ("ratelimit-limit".into(), "2000".into()),
                ("ratelimit-reset".into(), "1800000000".into()),
            ],
            body: Vec::new(),
        },
    );
    let outcome = block_on(connector.poll(&feed("authored_merge_requests"), &FeedState::default(), &Unreported));
    assert!(matches!(outcome, Err(Error::RateLimited { reset_at: Some(_) })));
}

#[test]
fn the_new_feeds_are_offered_without_options() {
    let kinds: Vec<_> = GitLab.feed_kinds().iter().map(|kind| (kind.id, kind.label)).collect();
    for (id, label) in [
        ("assigned_issues", "Issues assigned to you"),
        ("assigned_merge_requests", "Merge requests assigned to you"),
        ("authored_merge_requests", "Merge requests you opened"),
    ] {
        assert!(kinds.contains(&(id, label)), "{id}");
        assert!(GitLab.feed_options(id).is_empty(), "{id}");
    }
}

fn issue(iid: u64) -> ItemKey {
    ItemKey::issue("gitlab", "gitlab.example.com", "acme/tools/cli", iid)
}

#[test]
fn an_issue_has_its_description_the_merge_requests_closing_it_and_its_comments() {
    let (connector, read, _) = connector();
    let base = "/projects/acme%2Ftools%2Fcli/issues/4";
    read.on(
        Method::Get,
        base,
        ok(
            r#"{"iid": 4, "title": "Crash", "state": "opened", "web_url": "https://gitlab.example.com/acme/tools/cli/-/issues/4",
              "updated_at": "2026-11-02T08:00:00Z", "description": "It crashes.", "user_notes_count": 3}"#,
            &[],
        ),
    )
    .on(Method::Get, &format!("{base}/notes"), ok("[]", &[]))
    .on(Method::Get, "/user", ok(r#"{"username": "me"}"#, &[]))
    .on(
        Method::Get,
        &format!("{base}/closed_by"),
        ok(
            r#"[{"iid": 12, "references": {"full": "acme/tools/cli!12"}},
               {"iid": 3, "references": {"full": "acme/docs!3"}}]"#,
            &[],
        ),
    );
    no_resource_events(&read, base);
    let Fetched::Fresh { value: sections, .. } = block_on(connector.details(&issue(4), None)).unwrap() else {
        panic!("details are always read");
    };
    assert_eq!(
        sections,
        [
            Section::Description("It crashes.".into()),
            Section::Links(vec![
                Link {
                    relation: Relation::ClosedBy,
                    key: request(12),
                },
                Link {
                    relation: Relation::ClosedBy,
                    key: ItemKey::change("gitlab", "gitlab.example.com", "acme/docs", 3),
                },
            ]),
            Section::Discussion(Discussion {
                comments: Vec::new(),
                total: Some(3),
            }),
            Section::Events(Vec::new()),
        ]
    );
}

#[test]
fn an_open_issue_is_assigned_closed_or_closed_with_the_merge_request_closing_it() {
    let (connector, _, _) = connector();
    let open = an_item(issue(4), ItemType::Issue, ItemState::Open);
    let links = [Section::Links(vec![Link {
        relation: Relation::ClosedBy,
        key: request(12),
    }])];
    assert_eq!(
        connector.actions(&open, &links),
        [
            Action::MarkDone,
            Action::Comment { body: String::new() },
            Action::AssignToMe,
            Action::Close {
                with: Some(request(12))
            },
            Action::Close { with: None },
        ]
    );
    let mut sections = merge_box(MergeStatus::Blocked("ci".into()), false, false);
    if let Section::Merge(merge) = &mut sections[0] {
        merge.auto_merge_allowed = false;
    }
    let request = an_item(request(12), ItemType::MergeRequest, ItemState::Open);
    assert!(
        !connector
            .actions(&request, &sections)
            .iter()
            .any(|action| matches!(action, Action::AutoMerge { enable: true, .. })),
        "not where the project does not allow it"
    );
}

#[test]
fn assign_to_me_adds_the_tokens_user_to_the_assignees() {
    let (connector, _, write) = connector();
    let base = "/projects/acme%2Ftools%2Fcli/issues/4";
    write
        .on(Method::Get, "/user", ok(r#"{"id": 42, "username": "grace"}"#, &[]))
        .on(
            Method::Get,
            base,
            ok(r#"{"iid": 4, "assignees": [{"id": 7, "username": "ada"}]}"#, &[]),
        )
        .on(Method::Put, base, ok(r#"{"iid": 4}"#, &QUOTA));
    let on = Target {
        key: issue(4),
        thread: None,
    };
    let receipt = block_on(connector.perform(&on, &Action::AssignToMe)).unwrap();
    assert_eq!(write.sent()[2].body, Some(serde_json::json!({"assignee_ids": [7, 42]})));
    assert!(receipt.quota.is_some());
}

#[test]
fn closing_with_a_merge_request_says_so_first_then_closes() {
    let (connector, _, write) = connector();
    let base = "/projects/acme%2Ftools%2Fcli/issues/4";
    write
        .on(Method::Post, &format!("{base}/notes"), ok(r#"{"id": 9}"#, &[]))
        .on(Method::Put, base, ok(r#"{"iid": 4, "state": "closed"}"#, &[]))
        .on(Method::Put, base, ok(r#"{"iid": 4, "state": "closed"}"#, &[]));
    let on = Target {
        key: issue(4),
        thread: None,
    };
    block_on(connector.perform(
        &on,
        &Action::Close {
            with: Some(request(12)),
        },
    ))
    .unwrap();
    block_on(connector.perform(&on, &Action::Close { with: None })).unwrap();
    let sent = write.sent();
    assert_eq!(sent[0].body, Some(serde_json::json!({"body": "Closed with !12."})));
    assert_eq!(sent[1].body, Some(serde_json::json!({"state_event": "close"})));
    assert_eq!(sent.len(), 3);
    let on_request = Target {
        key: request(12),
        thread: None,
    };
    assert!(matches!(
        block_on(connector.perform(&on_request, &Action::Close { with: None })),
        Err(Error::Unsupported)
    ));
}

#[test]
fn a_review_is_asked_of_a_user_found_by_name() {
    let (connector, _, write) = connector();
    let base = "/projects/acme%2Ftools%2Fcli/merge_requests/12";
    write
        .on(Method::Get, "/users", ok(r#"[{"id": 7, "username": "ada"}]"#, &[]))
        .on(
            Method::Get,
            base,
            ok(r#"{"iid": 12, "reviewers": [{"id": 3, "username": "alan"}]}"#, &[]),
        )
        .on(Method::Put, base, ok(r#"{"iid": 12}"#, &[]))
        .on(Method::Get, "/users", ok("[]", &[]));
    let on = Target {
        key: request(12),
        thread: None,
    };
    let ask = |reviewer: &str| {
        block_on(connector.perform(
            &on,
            &Action::RequestReview {
                reviewer: reviewer.into(),
            },
        ))
    };
    ask("ada").unwrap();
    assert_eq!(write.sent()[0].query, [("username".to_owned(), "ada".to_owned())]);
    assert_eq!(write.sent()[2].body, Some(serde_json::json!({"reviewer_ids": [3, 7]})));
    assert!(matches!(ask("nobody"), Err(Error::NotFound)));
    assert!(
        matches!(ask("@core"), Err(Error::Unsupported)),
        "GitLab asks people, not teams"
    );
    assert!(ask("").is_err());
    assert_eq!(write.sent().len(), 4);
}

/// The projects the user is a member of, for the clone picker: every page, the most recently
/// active first, with their clone URL and default branch.
#[test]
fn the_projects_the_user_is_a_member_of_are_listed_page_by_page() {
    let (connector, read, _) = connector();
    let next = r#"<https://gitlab.example.com/api/v4/projects?page=2>; rel="next""#;
    read.on(
        Method::Get,
        "/projects",
        ok(
            r#"[{"path_with_namespace": "group/sub/app", "http_url_to_repo": "https://gitlab.example.com/group/sub/app.git", "default_branch": "main"}]"#,
            &[("link", next)],
        ),
    )
    .on(
        Method::Get,
        "/api/v4/projects?page=2",
        ok(
            r#"[{"path_with_namespace": "me/empty", "http_url_to_repo": "https://gitlab.example.com/me/empty.git"}]"#,
            &[],
        ),
    );

    let listed = block_on(connector.repositories()).unwrap();

    let paths: Vec<(&str, Option<&str>)> = listed
        .iter()
        .map(|repository| (repository.path.as_str(), repository.default_branch.as_deref()))
        .collect();
    assert_eq!(paths, [("group/sub/app", Some("main")), ("me/empty", None)]);
    assert_eq!(listed[0].clone_url, "https://gitlab.example.com/group/sub/app.git");
    let sent = read.sent();
    assert_eq!(
        sent[0].query,
        [
            ("membership".to_owned(), "true".to_owned()),
            ("simple".to_owned(), "true".to_owned()),
            ("per_page".to_owned(), "100".to_owned()),
            ("order_by".to_owned(), "last_activity_at".to_owned()),
        ]
    );
}

/// Without an account (`auth = "none"`) there is nobody whose projects to list.
#[test]
fn a_connection_without_an_account_lists_no_projects() {
    let (connector, read, _) = connector();
    let connector = connector.without_account();
    assert!(matches!(block_on(connector.repositories()), Err(Error::Unsupported)));
    assert_eq!(read.sent().len(), 0);
}

fn running_pipeline() -> gargouille_model::Check {
    gargouille_model::Check {
        name: "pipeline".into(),
        status: CheckStatus::InProgress,
        conclusion: None,
        url: None,
        run_id: Some("900".into()),
        job_id: None,
        started_at: None,
        completed_at: None,
        steps: Vec::new(),
    }
}

#[test]
fn a_running_head_pipelines_jobs_come_with_the_details_as_its_steps() {
    let (connector, read, _) = connector();
    merge_request_routes(&read, Ok(fixture!("approval-state-12.json")));

    let Fetched::Fresh { value: sections, .. } = block_on(connector.details(&request(12), None)).unwrap() else {
        panic!("details are always read");
    };

    let checks = sections
        .iter()
        .find_map(|section| match section {
            Section::Checks(checks) => Some(checks.clone()),
            _ => None,
        })
        .expect("a checks section");
    let steps: Vec<_> = checks[0]
        .steps
        .iter()
        .map(|step| (step.name.as_str(), step.status))
        .collect();
    assert_eq!(
        steps,
        [("lint", CheckStatus::Completed), ("test", CheckStatus::InProgress)],
        "the details give the steps the live read gives (#907)"
    );
}

#[test]
fn a_pipeline_whose_jobs_may_not_be_read_leaves_its_check_without_steps() {
    let (connector, read, _) = connector();
    // A guest may see a merge request and not its pipeline's jobs.
    read.on(
        Method::Get,
        "/projects/acme%2Ftools%2Fcli/pipelines/900/jobs",
        status(403),
    );
    merge_request_routes(&read, Ok(fixture!("approval-state-12.json")));

    let Fetched::Fresh { value: sections, .. } = block_on(connector.details(&request(12), None)).unwrap() else {
        panic!("the details are read all the same");
    };

    assert!(
        sections
            .iter()
            .any(|section| matches!(section, Section::Checks(checks) if checks[0].steps.is_empty())),
        "no steps known"
    );
}

#[test]
fn a_jobs_request_that_fails_leaves_the_pipeline_without_steps_and_the_details_read() {
    let (connector, read, _) = connector();
    read.on(
        Method::Get,
        "/projects/acme%2Ftools%2Fcli/pipelines/900/jobs",
        status(502),
    );
    merge_request_routes(&read, Ok(fixture!("approval-state-12.json")));

    let Fetched::Fresh { value: sections, .. } = block_on(connector.details(&request(12), None)).unwrap() else {
        panic!("the details are read all the same");
    };

    assert!(
        sections
            .iter()
            .any(|section| matches!(section, Section::Checks(checks) if checks[0].steps.is_empty())),
        "no steps known"
    );
}

#[test]
fn a_pipeline_of_more_than_a_page_of_jobs_is_read_in_full() {
    let (connector, read, _) = connector();
    let jobs = "/projects/acme%2Ftools%2Fcli/pipelines/900/jobs";
    let next = r#"<https://gitlab.example.com/api/v4/projects/1/pipelines/900/jobs?page=2>; rel="next""#;
    read.on(
        Method::Get,
        jobs,
        ok(
            r#"[{"id": 2, "name": "lint", "stage": "build", "status": "success"}]"#,
            &[("link", next)],
        ),
    )
    .on(
        Method::Get,
        "/api/v4/projects/1/pipelines/900/jobs?page=2",
        ok(
            r#"[{"id": 3, "name": "test", "stage": "test", "status": "success"}]"#,
            &[],
        ),
    );
    let Fetched::Fresh { value, .. } =
        block_on(connector.live_checks(&request(12), &[running_pipeline()], None)).unwrap()
    else {
        panic!("read");
    };
    assert_eq!(value[0].steps.len(), 2, "both pages");
    assert_eq!(
        value[0].status,
        CheckStatus::Completed,
        "ended once every job of every page did"
    );
}

#[test]
fn a_running_pipelines_jobs_are_its_steps_read_again() {
    use gargouille_model::{CheckConclusion, CheckStep};
    let (connector, read, _) = connector();
    let jobs = "/projects/acme%2Ftools%2Fcli/pipelines/900/jobs";
    // GitLab lists the latest job first.
    read.on(
        Method::Get,
        jobs,
        ok(
            r#"[{"id": 3, "name": "test", "stage": "test", "status": "running"},
                {"id": 2, "name": "lint", "stage": "build", "status": "success"},
                {"id": 4, "name": "deploy", "stage": "deploy", "status": "created"}]"#,
            &[],
        ),
    )
    .on(
        Method::Get,
        jobs,
        ok(
            r#"[{"id": 3, "name": "test", "stage": "test", "status": "failed"},
                {"id": 2, "name": "lint", "stage": "build", "status": "success"},
                {"id": 4, "name": "deploy", "stage": "deploy", "status": "skipped"}]"#,
            &[],
        ),
    );
    let Fetched::Fresh { value, .. } =
        block_on(connector.live_checks(&request(12), &[running_pipeline()], None)).unwrap()
    else {
        panic!("read");
    };
    let step = |name: &str, status, conclusion| CheckStep {
        name: name.into(),
        status,
        conclusion,
    };
    assert_eq!(
        value[0].steps,
        [
            step("lint", CheckStatus::Completed, Some(CheckConclusion::Success)),
            step("test", CheckStatus::InProgress, None),
            step("deploy", CheckStatus::Queued, None),
        ],
        "in the order they run"
    );
    assert_eq!(value[0].status, CheckStatus::InProgress);

    let Fetched::Fresh { value, .. } = block_on(connector.live_checks(&request(12), &value, None)).unwrap() else {
        panic!("read");
    };
    assert_eq!(
        (value[0].status, value[0].conclusion),
        (CheckStatus::Completed, Some(CheckConclusion::Failure)),
        "every job done: the pipeline ended"
    );
    let answer = block_on(connector.live_checks(&request(12), &value, None)).unwrap();
    assert_eq!(answer, Fetched::Unchanged, "nothing runs: nothing read");
    assert_eq!(read.sent().len(), 2);
}

/// Merge request 12's merge box with `changes` merged into its recorded fields, the project's
/// settings `project`, and the routes `more` records.
fn merge_box_of(changes: serde_json::Value, project: &str, more: impl Fn(&Replay)) -> gargouille_model::Mergeability {
    let (connector, read, _) = connector();
    merge_box_read(&connector, &read, changes, project, more)
}

/// [`merge_box_of`], read by `connector` through `read`.
fn merge_box_read(
    connector: &GitLabConnector,
    read: &Replay,
    changes: serde_json::Value,
    project: &str,
    more: impl Fn(&Replay),
) -> gargouille_model::Mergeability {
    let base = "/projects/acme%2Ftools%2Fcli";
    let mut answer: serde_json::Value = serde_json::from_str(fixture!("merge-request-12.json")).unwrap();
    let serde_json::Value::Object(changes) = changes else {
        panic!("the changed fields, as an object");
    };
    for (field, value) in changes {
        answer[field] = value;
    }
    read.on(
        Method::Get,
        &format!("{base}/merge_requests/12"),
        ok(&answer.to_string(), &[]),
    )
    .on(
        Method::Get,
        &format!("{base}/merge_requests/12/reviewers"),
        ok(fixture!("reviewers-12.json"), &[]),
    )
    .on(Method::Get, base, ok(project, &[]))
    .on(Method::Get, &format!("{base}/merge_requests/12/notes"), ok("[]", &[]))
    .on(Method::Get, "/user", ok(r#"{"username": "me"}"#, &[]))
    .on(
        Method::Get,
        &format!("{base}/merge_requests/12/resource_state_events"),
        ok("[]", &[]),
    )
    .on(
        Method::Get,
        &format!("{base}/merge_requests/12/resource_label_events"),
        ok("[]", &[]),
    )
    .on(
        Method::Get,
        &format!("{base}/merge_requests/12/approval_state"),
        ok(r#"{"rules": []}"#, &[]),
    )
    .on(
        Method::Get,
        &format!("{base}/pipelines/900/jobs"),
        ok(fixture!("pipeline-900-jobs.json"), &[]),
    );
    more(read);
    let Fetched::Fresh { value: sections, .. } = block_on(connector.details(&request(12), None)).unwrap() else {
        panic!("details are always read");
    };
    sections
        .into_iter()
        .find_map(|section| match section {
            Section::Merge(merge) => Some(merge),
            _ => None,
        })
        .expect("an open merge request has a merge box")
}

#[test]
fn who_may_not_merge_may_still_run_the_pipeline_again() {
    let project = r#"{"squash_option": "default_off"}"#;
    let approvals = |read: &Replay| {
        read.on(
            Method::Get,
            "/projects/acme%2Ftools%2Fcli/merge_requests/12/approvals",
            ok(
                r#"{"approvals_required": 0, "approvals_left": 0, "approved_by": []}"#,
                &[],
            ),
        );
    };
    // Merging the target branch is another right than running pipelines: a developer may not
    // merge into a protected main, yet runs its pipelines. GitLab's merge request does not say.
    let merge = merge_box_of(serde_json::json!({ "user": {"can_merge": false} }), project, approvals);
    assert_eq!(merge.can_push, None);
    let (connector, _, _) = connector();
    let open = an_item(request(12), ItemType::MergeRequest, ItemState::Open);
    let mut sections = merge_box(MergeStatus::Behind, false, false);
    sections[0] = Section::Merge(merge);
    assert!(
        connector.actions(&open, &sections).contains(&rerun("700", None)),
        "who may not merge still runs the pipeline again"
    );
}

/// The project's settings, the user's access to it as `permissions` says.
fn project_with(permissions: &str) -> String {
    format!(r#"{{"squash_option": "default_off", "permissions": {permissions}}}"#)
}

/// `permissions` with the project's and the group's access, each a level or none (`null`).
fn levels(project: Option<u32>, group: Option<u32>) -> String {
    let access = |level: Option<u32>| {
        level.map_or_else(
            || "null".to_owned(),
            |level| format!(r#"{{"access_level": {level}, "notification_level": 3}}"#),
        )
    };
    format!(
        r#"{{"project_access": {}, "group_access": {}}}"#,
        access(project),
        access(group)
    )
}

/// The merge request's source branch `retry`: protected or not, whether the token's account may
/// push to it.
fn branch(protected: bool, can_push: bool) -> Response {
    ok(
        &format!(
            r#"{{"name": "retry", "protected": {protected}, "developers_can_push": false,
                "developers_can_merge": false, "can_push": {can_push}}}"#
        ),
        &[],
    )
}

const SOURCE_BRANCH: &str = "/projects/acme%2Ftools%2Fcli/repository/branches/retry";

/// Merge request 12's `can_push`, the project answering `permissions` and its source branch
/// `branch` (not asked when `None`), read with one token.
fn can_push_of(permissions: &str, branch: Option<Response>) -> (Option<bool>, bool) {
    let (connector, read, _) = connector();
    if let Some(branch) = branch {
        read.on(Method::Get, SOURCE_BRANCH, branch);
    }
    let merge = merge_box_read(&connector, &read, mergeable(), &project_with(permissions), |_| {});
    let asked = read.sent().iter().any(|sent| sent.path == SOURCE_BRANCH);
    (merge.can_push, asked)
}

fn mergeable() -> serde_json::Value {
    serde_json::json!({"detailed_merge_status": "mergeable"})
}

#[test]
fn a_maintainer_may_run_the_pipeline_again_without_more_asked() {
    assert_eq!(can_push_of(&levels(Some(40), None), None), (Some(true), false));
    assert_eq!(
        can_push_of(&levels(None, Some(50)), None),
        (Some(true), false),
        "an owner of its group"
    );
}

#[test]
fn a_developer_may_run_the_pipeline_again_where_the_branch_takes_their_pushes() {
    assert_eq!(
        can_push_of(&levels(Some(30), None), Some(branch(false, true))),
        (Some(true), true)
    );
    assert_eq!(
        can_push_of(&levels(Some(20), Some(30)), Some(branch(false, true))),
        (Some(true), true),
        "the higher of the two counts"
    );
}

#[test]
fn a_protected_source_branch_refuses_a_developer() {
    assert_eq!(
        can_push_of(&levels(Some(30), None), Some(branch(true, false))),
        (Some(false), true),
        "pipelines of a protected branch are for who may push to it"
    );
}

#[test]
fn a_source_branch_is_one_segment_of_the_path() {
    let (connector, read, _) = connector();
    let mut changes = mergeable();
    changes["source_branch"] = serde_json::json!("release/1.x");
    let merge = merge_box_read(
        &connector,
        &read,
        changes,
        &project_with(&levels(Some(30), None)),
        |read| {
            read.on(
                Method::Get,
                "/projects/acme%2Ftools%2Fcli/repository/branches/release%2F1.x",
                branch(true, false),
            );
        },
    );
    assert_eq!(merge.can_push, Some(false));
}

#[test]
fn a_reporter_may_not_run_the_pipeline_again() {
    assert_eq!(
        can_push_of(&levels(Some(20), None), Some(branch(false, false))),
        (Some(false), true)
    );
}

#[test]
fn access_through_a_shared_group_is_said_by_the_branch() {
    // A group invited to the project counts in neither `project_access` nor `group_access`.
    assert_eq!(
        can_push_of(&levels(None, None), Some(branch(false, true))),
        (Some(true), true)
    );
    assert_eq!(
        can_push_of(&levels(None, None), Some(status(404))),
        (None, true),
        "the branch unread: unknown, never refused"
    );
    assert_eq!(
        can_push_of(&levels(Some(20), None), Some(status(500))),
        (None, true),
        "a reporter may still be a developer through a shared group"
    );
    assert_eq!(
        can_push_of(&levels(Some(30), None), Some(status(404))),
        (Some(true), true),
        "a developer, the branch unread"
    );
}

#[test]
fn without_permissions_said_it_is_unknown_and_nothing_more_is_asked() {
    let (connector, read, _) = connector();
    let merge = merge_box_read(
        &connector,
        &read,
        mergeable(),
        r#"{"squash_option": "default_off"}"#,
        |_| {},
    );
    assert_eq!(merge.can_push, None);
}

#[test]
fn a_fork_merge_requests_branch_is_not_asked_of_the_target_project() {
    let (connector, read, _) = connector();
    let mut changes = mergeable();
    changes["source_project_id"] = serde_json::json!(8);
    changes["target_project_id"] = serde_json::json!(7);
    let merge = merge_box_read(
        &connector,
        &read,
        changes,
        &project_with(&levels(Some(30), None)),
        |_| {},
    );
    assert_eq!(merge.can_push, Some(true));
}

#[test]
fn a_reporter_is_offered_no_run_again() {
    let (merge_can_push, _) = can_push_of(&levels(Some(20), None), Some(branch(false, false)));
    let mut merge = merge_box_of(mergeable(), r#"{"squash_option": "default_off"}"#, |_| {});
    merge.can_push = merge_can_push;
    let (connector, _, _) = connector();
    let open = an_item(request(12), ItemType::MergeRequest, ItemState::Open);
    let mut sections = merge_box(MergeStatus::Behind, false, false);
    sections[0] = Section::Merge(merge);
    assert!(!connector.actions(&open, &sections).contains(&rerun("700", None)));
}

#[test]
fn the_write_tokens_access_is_read_when_it_is_apart() {
    let (apart, read, write) = connector();
    let apart = apart.write_token_apart();
    write
        .on(
            Method::Get,
            "/projects/acme%2Ftools%2Fcli",
            ok(&project_with(&levels(Some(30), None)), &[]),
        )
        .on(Method::Get, SOURCE_BRANCH, branch(true, false));
    let merge = merge_box_read(
        &apart,
        &read,
        mergeable(),
        &project_with(&levels(Some(40), None)),
        |_| {},
    );
    assert_eq!(
        merge.can_push,
        Some(false),
        "the write token's account may not push to the branch"
    );
    assert_eq!(
        write.sent().len(),
        2,
        "the project and its branch, with the write token"
    );
    assert!(read.sent().iter().all(|sent| sent.path != SOURCE_BRANCH));

    let (connector, read, write) = connector();
    let merge = merge_box_read(
        &connector,
        &read,
        mergeable(),
        &project_with(&levels(Some(40), None)),
        |_| {},
    );
    assert_eq!(merge.can_push, Some(true));
    assert!(write.sent().is_empty(), "one token: the read answer says it");
}

#[test]
fn the_write_tokens_access_unread_is_unknown() {
    let (connector, read, write) = connector();
    let connector = connector.write_token_apart();
    write.on(Method::Get, "/projects/acme%2Ftools%2Fcli", status(500));
    let merge = merge_box_read(
        &connector,
        &read,
        mergeable(),
        &project_with(&levels(Some(40), None)),
        |_| {},
    );
    assert_eq!(
        merge.can_push, None,
        "the read token's access says nothing of the write token's"
    );
}

/// Tokens by use: the write one its own when `apart`.
struct Tokens {
    apart: bool,
}

impl Secrets for Tokens {
    fn token(&self, _connection: &str, usage: TokenUse) -> Option<String> {
        Some(match usage {
            TokenUse::Write if self.apart => "write-token".to_owned(),
            _ => "read-token".to_owned(),
        })
    }
}

#[test]
fn a_write_token_of_its_own_is_read_apart() {
    let connection: ConnectionConfig =
        serde_json::from_value(serde_json::json!({"id": "work", "kind": "gitlab", "url": "https://gitlab.com"}))
            .unwrap();
    let apart = |apart| crate::connector(&connection, &Tokens { apart }).unwrap().write_apart;
    assert!(apart(true), "two tokens");
    assert!(!apart(false), "the write token falls back to the read one");
}

#[test]
fn a_merge_request_waiting_on_approvals_says_how_many_and_its_branch_default() {
    use gargouille_model::{MergeRequirement, MergeRule, RuleState};
    let merge = merge_box_of(
        serde_json::json!({"has_conflicts": false, "force_remove_source_branch": null}),
        r#"{"squash_option": "default_off", "remove_source_branch_after_merge": true}"#,
        |read| {
            read.on(
                Method::Get,
                "/projects/acme%2Ftools%2Fcli/merge_requests/12/approvals",
                ok(
                    r#"{"approvals_required": 2, "approvals_left": 1,
                        "approved_by": [{"user": {"username": "bob"}}]}"#,
                    &[],
                ),
            );
        },
    );
    assert_eq!(
        merge.requirements,
        [
            MergeRequirement::new(MergeRule::Approvals { have: 1, need: 2 }, RuleState::Unmet),
            MergeRequirement::new(MergeRule::NoConflicts { base: "main".into() }, RuleState::Met),
        ]
    );
    assert_eq!(merge.status, MergeStatus::Blocked("1 more approval needed".into()));
    assert_eq!(merge.delete_branch, Some(true), "the project's default");
    assert_eq!(merge.queue, None, "no merge trains");
}

#[test]
fn each_reason_gitlab_gives_is_the_rule_it_breaks() {
    use gargouille_model::{MergeRequirement, MergeRule, RuleState};
    let cases = [
        (
            "requested_changes",
            MergeRule::NoChangesRequested {
                by: vec!["carol".into()],
            },
            RuleState::Unmet,
            "carol asked for changes",
        ),
        (
            "discussions_not_resolved",
            MergeRule::ResolvedConversations { unresolved: 0 },
            RuleState::Unmet,
            "threads are not resolved",
        ),
        (
            "ci_must_pass",
            MergeRule::Pipeline,
            RuleState::Unmet,
            "the pipeline must succeed",
        ),
        (
            "ci_still_running",
            MergeRule::Pipeline,
            RuleState::Pending,
            "the pipeline is still running",
        ),
        (
            "merge_request_blocked",
            MergeRule::Other {
                reason: "another merge request must merge first".into(),
            },
            RuleState::Unmet,
            "another merge request must merge first",
        ),
    ];
    for (status, rule, state, reason) in cases {
        let merge = merge_box_of(
            serde_json::json!({"detailed_merge_status": status, "has_conflicts": false}),
            r#"{"squash_option": "default_off"}"#,
            |_| {},
        );
        assert_eq!(merge.requirements[0], MergeRequirement::new(rule, state), "{status}");
        assert_eq!(merge.status, MergeStatus::Blocked(reason.into()), "{status}");
    }
    let conflict = merge_box_of(
        serde_json::json!({"detailed_merge_status": "conflict", "has_conflicts": true}),
        r#"{"squash_option": "default_off"}"#,
        |_| {},
    );
    assert_eq!(
        conflict.requirements,
        [MergeRequirement::new(
            MergeRule::NoConflicts { base: "main".into() },
            RuleState::Unmet
        )]
    );
    let behind = merge_box_of(
        serde_json::json!({"detailed_merge_status": "need_rebase"}),
        r#"{"squash_option": "default_off"}"#,
        |_| {},
    );
    assert_eq!(
        behind.requirements,
        [
            MergeRequirement::new(MergeRule::UpToDate { base: "main".into() }, RuleState::Unmet),
            MergeRequirement::new(MergeRule::NoConflicts { base: "main".into() }, RuleState::Met),
        ]
    );
}

#[test]
fn the_merge_requests_own_choices_come_before_the_projects() {
    let merge = merge_box_of(
        serde_json::json!({"force_remove_source_branch": false, "squash": false, "squash_on_merge": true}),
        r#"{"squash_option": "default_off", "remove_source_branch_after_merge": true}"#,
        |read| {
            read.on(
                Method::Get,
                "/projects/acme%2Ftools%2Fcli/merge_requests/12/approvals",
                ok(
                    r#"{"approvals_required": 1, "approvals_left": 1, "approved_by": []}"#,
                    &[],
                ),
            );
        },
    );
    assert_eq!(merge.delete_branch, Some(false), "unticked on the merge request");
    assert_eq!(
        merge.methods,
        [MergeMethod::Squash, MergeMethod::Merge],
        "squashed on merge"
    );
}

#[test]
fn a_merge_train_is_said_and_merging_when_ready_joins_it() {
    let train = |answer: Response| {
        merge_box_of(
            serde_json::json!({"detailed_merge_status": "mergeable"}),
            r#"{"squash_option": "default_off", "merge_trains_enabled": true}"#,
            move |read| {
                read.on(
                    Method::Get,
                    "/projects/acme%2Ftools%2Fcli/merge_trains/merge_requests/12",
                    answer.clone(),
                );
            },
        )
    };
    let waiting = train(status(404));
    assert_eq!(waiting.queue, Some(false));
    assert_eq!(train(ok(r#"{"id": 3, "status": "idle"}"#, &[])).queue, Some(true));

    let (connector, _, _) = connector();
    let open = an_item(request(12), ItemType::MergeRequest, ItemState::Open);
    let with_train = |in_train| {
        let mut sections = merge_box(MergeStatus::Clean, false, false);
        if let Section::Merge(merge) = &mut sections[0] {
            merge.queue = Some(in_train);
        }
        connector.actions(&open, &sections)
    };
    let actions = with_train(false);
    assert!(actions.contains(&Action::MergeQueue { add: true }));
    assert!(
        !actions
            .iter()
            .any(|action| matches!(action, Action::AutoMerge { .. } | Action::Merge { .. })),
        "the train merges: {actions:?}"
    );
    assert!(with_train(true).contains(&Action::MergeQueue { add: false }));
}

#[test]
fn a_merge_says_its_message_and_whether_the_branch_goes_and_a_train_is_joined() {
    let (connector, _, write) = connector();
    let base = "/projects/acme%2Ftools%2Fcli";
    let merged = r#"{"iid": 12, "state": "merged"}"#;
    write
        .on(Method::Put, &format!("{base}/merge_requests/12/merge"), ok(merged, &[]))
        .on(Method::Put, &format!("{base}/merge_requests/12/merge"), ok(merged, &[]))
        .on(
            Method::Post,
            &format!("{base}/merge_trains/merge_requests/12"),
            ok("[]", &[]),
        )
        .on(
            Method::Post,
            &format!("{base}/merge_requests/12/cancel_merge_when_pipeline_succeeds"),
            ok(merged, &[]),
        );
    let on = Target {
        key: request(12),
        thread: None,
    };
    let perform = |action: Action| block_on(connector.perform(&on, &action));
    perform(Action::Merge {
        method: MergeMethod::Squash,
        head_sha: "abc123".into(),
        message: Some("Retry twice".into()),
        delete_branch: Some(false),
    })
    .unwrap();
    perform(Action::Merge {
        method: MergeMethod::Merge,
        head_sha: "abc123".into(),
        message: Some("Merge branch 'retry'".into()),
        delete_branch: Some(true),
    })
    .unwrap();
    perform(Action::MergeQueue { add: true }).unwrap();
    perform(Action::MergeQueue { add: false }).unwrap();
    let sent = write.sent();
    assert_eq!(
        sent[0].body,
        Some(serde_json::json!({"sha": "abc123", "squash": true,
            "squash_commit_message": "Retry twice", "should_remove_source_branch": false}))
    );
    assert_eq!(
        sent[1].body,
        Some(serde_json::json!({"sha": "abc123", "squash": false,
            "merge_commit_message": "Merge branch 'retry'", "should_remove_source_branch": true}))
    );
    assert_eq!(
        sent[2].body,
        Some(serde_json::json!({"auto_merge": true, "when_pipeline_succeeds": true}))
    );
    assert_eq!(sent.len(), 4);
}

#[test]
fn an_issue_whose_closing_merge_requests_cannot_be_read_still_has_its_details() {
    let (connector, read, _) = connector();
    let base = "/projects/acme%2Ftools%2Fcli/issues/4";
    read.on(
        Method::Get,
        base,
        ok(
            r#"{"iid": 4, "title": "Crash", "state": "opened", "web_url": "https://gitlab.example.com/acme/tools/cli/-/issues/4",
              "updated_at": "2026-11-02T08:00:00Z", "description": "It crashes.", "user_notes_count": 3}"#,
            &[],
        ),
    )
    .on(Method::Get, &format!("{base}/notes"), ok("[]", &[]))
    .on(Method::Get, "/user", ok(r#"{"username": "me"}"#, &[]))
    // Merge requests turned off in the project, or a Guest: refused.
    .on(Method::Get, &format!("{base}/closed_by"), status(403));
    no_resource_events(&read, base);
    let Fetched::Fresh { value: sections, .. } = block_on(connector.details(&issue(4), None)).unwrap() else {
        panic!("details are always read");
    };
    assert_eq!(
        sections,
        [
            Section::Description("It crashes.".into()),
            Section::Discussion(Discussion {
                comments: Vec::new(),
                total: Some(3),
            }),
            Section::Events(Vec::new()),
        ]
    );
}

#[test]
fn a_squash_merge_takes_the_edited_message_as_the_squash_commits() {
    let (connector, _, write) = connector();
    let base = "/projects/acme%2Ftools%2Fcli/merge_requests/12";
    let merged = r#"{"iid": 12, "state": "merged"}"#;
    write.on(Method::Put, &format!("{base}/merge"), ok(merged, &[])).on(
        Method::Put,
        &format!("{base}/merge"),
        ok(merged, &[]),
    );
    let on = Target {
        key: request(12),
        thread: None,
    };
    let merge = |method| Action::Merge {
        method,
        head_sha: "abc123".into(),
        message: Some("Cache the reader".into()),
        delete_branch: None,
    };
    block_on(connector.perform(&on, &merge(MergeMethod::Squash))).unwrap();
    block_on(connector.perform(&on, &merge(MergeMethod::Merge))).unwrap();
    let sent = write.sent();
    assert_eq!(
        sent[0].body,
        Some(serde_json::json!({"sha": "abc123", "squash": true, "squash_commit_message": "Cache the reader"}))
    );
    assert_eq!(
        sent[1].body,
        Some(serde_json::json!({"sha": "abc123", "squash": false, "merge_commit_message": "Cache the reader"}))
    );
}

#[test]
fn approvals_count_what_the_rules_still_need_not_every_approver() {
    use gargouille_model::{MergeRequirement, MergeRule, RuleState};
    // Two rules of one approval each; two of the same rule's approvers approved.
    let merge = merge_box_of(serde_json::json!({}), r#"{"squash_option": "default_off"}"#, |read| {
        read.on(
            Method::Get,
            "/projects/acme%2Ftools%2Fcli/merge_requests/12/approvals",
            ok(
                r#"{"approvals_required": 2, "approvals_left": 1,
                        "approved_by": [{"user": {"username": "bob"}}, {"user": {"username": "carol"}}]}"#,
                &[],
            ),
        );
    });
    assert_eq!(
        merge.requirements[0],
        MergeRequirement::new(MergeRule::Approvals { have: 1, need: 2 }, RuleState::Unmet)
    );
    assert_eq!(merge.status, MergeStatus::Blocked("1 more approval needed".into()));
}

#[test]
fn merging_when_ready_on_a_train_project_is_queued_and_can_be_cancelled() {
    // Merge when ready asked while the pipeline runs: not on the train yet, waiting for it.
    let merge = merge_box_of(
        serde_json::json!({"detailed_merge_status": "ci_still_running", "auto_merge_enabled": true}),
        r#"{"squash_option": "default_off", "merge_trains_enabled": true}"#,
        |read| {
            read.on(
                Method::Get,
                "/projects/acme%2Ftools%2Fcli/merge_trains/merge_requests/12",
                status(404),
            );
        },
    );
    assert_eq!(merge.queue, Some(true), "it waits for the train");
    let (connector, _, _) = connector();
    let open = an_item(request(12), ItemType::MergeRequest, ItemState::Open);
    let actions = connector.actions(&open, &[Section::Merge(merge)]);
    assert!(actions.contains(&Action::MergeQueue { add: false }), "{actions:?}");
    assert!(!actions.contains(&Action::MergeQueue { add: true }));
}

mod review {
    use gargouille_model::{ChangeRange, FileStatus, Side};

    use super::*;

    const MR: &str = "/projects/acme%2Ftools%2Fcli/merge_requests/12";
    const PROJECT: &str = "/projects/acme%2Ftools%2Fcli";
    const BASE: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    const FIRST: &str = "1111111111111111111111111111111111111111";
    const SECOND: &str = "2222222222222222222222222222222222222222";
    const PARENT: &str = "0000000000000000000000000000000000000000";

    /// The merge request, its commits and its discussions: what every range reads.
    fn change(read: &Replay) {
        read.on(Method::Get, MR, ok(fixture!("review-merge-request-12.json"), &[]))
            .on(
                Method::Get,
                &format!("{MR}/commits"),
                ok(fixture!("review-commits-12.json"), &[]),
            )
            .on(
                Method::Get,
                &format!("{MR}/discussions"),
                ok(fixture!("review-discussions-12.json"), &[]),
            );
    }

    #[test]
    fn all_changes_are_the_diffs_with_the_commits_oldest_first_and_the_diff_threads() {
        let (connector, read, _) = connector();
        change(&read);
        read.on(
            Method::Get,
            &format!("{MR}/diffs"),
            ok(fixture!("review-diffs-12.json"), &[]),
        );

        let changes = block_on(connector.changes(&request(12), &ChangeRange::All)).unwrap();

        assert_eq!((changes.base.as_str(), changes.head.as_str()), (BASE, SECOND));
        let commits: Vec<_> = changes
            .commits
            .iter()
            .map(|commit| (commit.short_sha(), commit.title.as_str()))
            .collect();
        assert_eq!(
            commits,
            [("1111111", "Release the reference"), ("2222222", "Add a test")]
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
                ("big.json", FileStatus::Added, 0, 0, false),
            ]
        );
        assert_eq!(changes.files[1].old_path.as_deref(), Some("src/old_name.rs"));
        assert_eq!(changes.files_left_out, None);

        // The discussion on no line is the item's conversation, not a thread here.
        let [open, gone] = changes.threads.as_slice() else {
            panic!("two threads: {:?}", changes.threads)
        };
        assert_eq!(open.id, "d2");
        assert_eq!(
            (open.path.as_str(), open.side, open.start_line, open.line),
            ("src/lib.rs", Side::New, Some(2), Some(3))
        );
        assert!(!open.outdated && !open.resolved);
        // A system note ("changed this line") is not a comment.
        let authors: Vec<_> = open
            .comments
            .iter()
            .map(|comment| (comment.author.as_str(), comment.author_is_bot))
            .collect();
        assert_eq!(authors, [("ada", false), ("renovate-bot", true)]);
        let ids: Vec<_> = open.comments.iter().map(|comment| comment.id.as_str()).collect();
        assert_eq!(ids, ["2", "3"], "each known by GitLab's note id");
        assert_eq!(
            open.comments[0].avatar.as_deref(),
            Some("https://gitlab.example.com/uploads/-/system/user/avatar/9/avatar.png")
        );
        // Given on an earlier head: outdated.
        assert_eq!((gone.side, gone.line), (Side::Old, Some(2)));
        assert!(gone.outdated && gone.resolved);

        let sent = read.sent();
        let diffs = sent
            .iter()
            .find(|request| request.path == format!("{MR}/diffs"))
            .unwrap();
        assert!(diffs.query.contains(&("per_page".to_owned(), "100".to_owned())));
    }

    #[test]
    fn one_commit_is_its_own_diff_from_its_parent() {
        let (connector, read, _) = connector();
        change(&read);
        read.on(
            Method::Get,
            &format!("{PROJECT}/repository/commits/{FIRST}"),
            ok(fixture!("review-commit-1.json"), &[]),
        )
        .on(
            Method::Get,
            &format!("{PROJECT}/repository/commits/{FIRST}/diff"),
            ok(fixture!("review-commit-1-diff.json"), &[]),
        );

        let range = ChangeRange::Commits {
            first: FIRST.into(),
            last: FIRST.into(),
        };
        let changes = block_on(connector.changes(&request(12), &range)).unwrap();

        assert_eq!(changes.base, PARENT);
        assert_eq!(changes.files.len(), 1);
        assert_eq!((changes.files[0].added, changes.files[0].removed), (1, 1));
        assert_eq!(changes.commits.len(), 2);
    }

    #[test]
    fn commits_are_compared_from_the_first_ones_parent() {
        let (connector, read, _) = connector();
        change(&read);
        read.on(
            Method::Get,
            &format!("{PROJECT}/repository/commits/{FIRST}"),
            ok(fixture!("review-commit-1.json"), &[]),
        )
        .on(
            Method::Get,
            &format!("{PROJECT}/repository/compare"),
            ok(fixture!("review-compare.json"), &[]),
        );

        let range = ChangeRange::Commits {
            first: FIRST.into(),
            last: SECOND.into(),
        };
        let changes = block_on(connector.changes(&request(12), &range)).unwrap();

        assert_eq!(changes.base, PARENT);
        assert_eq!((changes.files[0].added, changes.files[0].removed), (2, 1));
        let compare = read
            .sent()
            .into_iter()
            .find(|request| request.path.ends_with("/compare"))
            .unwrap();
        assert!(compare.query.contains(&("from".to_owned(), PARENT.to_owned())));
        assert!(compare.query.contains(&("to".to_owned(), SECOND.to_owned())));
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
            block_on(connector.changes(&request(12), &elsewhere)),
            Err(Error::NotFound)
        ));

        let (connector, read, _) = super::connector();
        let escape = ChangeRange::Commits {
            first: FIRST.into(),
            last: "../../../users".into(),
        };
        assert!(matches!(
            block_on(connector.changes(&request(12), &escape)),
            Err(Error::Other(_))
        ));
        assert_eq!(read.sent(), []);
    }

    const ROOT: &str = "9999999999999999999999999999999999999999";

    #[test]
    fn nulls_gitlab_sends_read_as_nothing_and_a_binary_diff_is_not_shown() {
        let (connector, read, _) = connector();
        read.on(Method::Get, MR, ok(fixture!("review-merge-request-nulls.json"), &[]))
            .on(
                Method::Get,
                &format!("{MR}/commits"),
                ok(fixture!("review-commits-12.json"), &[]),
            )
            .on(
                Method::Get,
                &format!("{MR}/discussions"),
                ok(fixture!("review-discussions-nulls.json"), &[]),
            )
            .on(
                Method::Get,
                &format!("{MR}/diffs"),
                ok(fixture!("review-diffs-nulls.json"), &[]),
            );

        let changes = block_on(connector.changes(&request(12), &ChangeRange::All)).unwrap();

        assert_eq!(changes.base, "");
        let shown: Vec<_> = changes.files.iter().map(|file| file.patch.is_some()).collect();
        assert_eq!(shown, [false, false], "no diff, a binary file's placeholder");
        let thread = &changes.threads[0];
        assert!(!thread.resolved);
        assert_eq!(thread.comments[0].body, "");
        assert!(!thread.comments[0].author_is_bot);
        // On a removed line of a renamed file: on the file as the changes name it.
        assert_eq!((thread.side, thread.path.as_str()), (Side::Old, "src/new_name.rs"));
    }

    #[test]
    fn a_range_says_no_total_of_the_whole_change_and_a_compare_cut_short_says_more() {
        let (connector, read, _) = connector();
        read.on(Method::Get, MR, ok(fixture!("review-merge-request-large.json"), &[]))
            .on(
                Method::Get,
                &format!("{MR}/commits"),
                ok(fixture!("review-commits-12.json"), &[]),
            )
            .on(
                Method::Get,
                &format!("{MR}/discussions"),
                ok(fixture!("review-discussions-12.json"), &[]),
            )
            .on(
                Method::Get,
                &format!("{PROJECT}/repository/commits/{FIRST}"),
                ok(fixture!("review-commit-1.json"), &[]),
            )
            .on(
                Method::Get,
                &format!("{PROJECT}/repository/compare"),
                ok(fixture!("review-compare-timeout.json"), &[]),
            );
        let range = ChangeRange::Commits {
            first: FIRST.into(),
            last: SECOND.into(),
        };

        let changes = block_on(connector.changes(&request(12), &range)).unwrap();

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
            block_on(connector.changes(&request(12), &reversed)),
            Err(Error::Other(_))
        ));
        assert!(read.sent().iter().all(|request| !request.path.contains("/repository/")));
    }

    #[test]
    fn a_root_commit_is_its_own_diff() {
        let (connector, read, _) = connector();
        read.on(Method::Get, MR, ok(fixture!("review-merge-request-12.json"), &[]))
            .on(
                Method::Get,
                &format!("{MR}/commits"),
                ok(fixture!("review-commits-root.json"), &[]),
            )
            .on(
                Method::Get,
                &format!("{MR}/discussions"),
                ok(fixture!("review-discussions-12.json"), &[]),
            )
            .on(
                Method::Get,
                &format!("{PROJECT}/repository/commits/{ROOT}"),
                ok(fixture!("review-commit-root.json"), &[]),
            )
            .on(
                Method::Get,
                &format!("{PROJECT}/repository/commits/{ROOT}/diff"),
                ok(fixture!("review-commit-1-diff.json"), &[]),
            );
        let root = ChangeRange::Commits {
            first: ROOT.into(),
            last: ROOT.into(),
        };
        let changes = block_on(connector.changes(&request(12), &root)).unwrap();
        assert_eq!(changes.base, "");
        assert_eq!(changes.files.len(), 1);
    }

    #[test]
    fn diffs_past_the_pages_read_are_said_left_out() {
        let (connector, read, _) = connector();
        change(&read);
        let page = |n: usize| format!("/api/v4{MR}/diffs?per_page=100&page={n}");
        let next = |n: usize| format!("<https://gitlab.example.com{}>; rel=\"next\"", page(n));
        read.on(
            Method::Get,
            &format!("{MR}/diffs"),
            ok(fixture!("review-diffs-12.json"), &[("link", &next(2))]),
        );
        for n in 2..=30 {
            read.on(
                Method::Get,
                &page(n),
                ok(fixture!("review-diffs-12.json"), &[("link", &next(n + 1))]),
            );
        }

        let changes = block_on(connector.changes(&request(12), &ChangeRange::All)).unwrap();

        assert_eq!(changes.files.len(), 3 * 10);
        // "3" files, says the merge request: fewer than read, so no total.
        assert_eq!(
            changes.files_left_out,
            Some(gargouille_model::FilesLeftOut { total: None })
        );
    }
}

#[test]
fn only_the_to_do_items_are_an_event_feed() {
    use gargouille_source::SourceKind as _;
    let events: Vec<&str> = GitLab
        .feed_kinds()
        .iter()
        .filter(|kind| kind.event)
        .map(|kind| kind.id)
        .collect();
    assert_eq!(events, ["todos"], "the assigned and created lists feed views only");
}

#[test]
fn a_connections_default_views_read_the_users_own_lists() {
    use gargouille_source::SourceKind as _;
    let views = GitLab.default_views();
    assert_eq!(
        views.iter().map(|view| view.name).collect::<Vec<_>>(),
        [
            "Open MRs I wrote",
            "Open MRs I'm asked to review",
            "Open issues assigned to me"
        ]
    );
    for (view, path, fixture, reason) in [
        (
            &views[0],
            "/merge_requests",
            fixture!("mine-merge-requests.json"),
            Reason::Author,
        ),
        (
            &views[1],
            "/merge_requests",
            fixture!("review-requests.json"),
            Reason::ReviewRequested,
        ),
        (&views[2], "/issues", fixture!("assigned-issues.json"), Reason::Assigned),
    ] {
        let (connector, read, _) = connector();
        read.on(Method::Get, "/user", ok(r#"{"username": "me"}"#, &[]))
            .on(Method::Get, path, ok(fixture, &[]));
        let feed = view.feed_config("work");
        assert_eq!(feed.id, format!("work/{}", view.id));

        let poll = block_on(connector.poll(&feed, &FeedState::default(), &Unreported)).unwrap();

        assert!(poll.complete && !poll.entries.is_empty(), "{}", view.id);
        assert!(
            poll.entries.iter().all(|entry| entry.reason == Some(reason)),
            "{}",
            view.id
        );
    }
}

/// A self-hosted instance's pictures are read with the token; Gravatar's without.
#[test]
fn a_picture_goes_through_the_connection_only_on_its_own_host() {
    let (connector, read, write) = connector();
    read.on(
        Method::Get,
        "/uploads/-/system/user/avatar/2/avatar.png",
        ok("png", &[]),
    );
    let picture = connector
        .picture(
            "https://gitlab.example.com/uploads/-/system/user/avatar/2/avatar.png",
            None,
        )
        .expect("its own host");
    assert_eq!(block_on(picture).unwrap().body, b"png");
    assert!(
        connector
            .picture("https://secure.gravatar.com/avatar/0c0ffee?s=80&d=identicon", None)
            .is_none()
    );
    assert_eq!(read.sent().len(), 1);
    assert!(write.sent().is_empty(), "read with the read token");
}

// ----- a search on demand (the palette's "Search GitLab for …") -----

const FOUND_ISSUES: &str = r#"[
  {"iid": 7, "title": "Crash on start", "state": "opened", "web_url": "https://gitlab.example.com/acme/tools/cli/-/issues/7",
   "author": {"username": "ada"}, "created_at": "2026-11-20T09:00:00Z", "updated_at": "2026-11-29T10:00:00Z",
   "labels": ["bug"], "references": {"full": "acme/tools/cli#7"}}
]"#;

const FOUND_REQUESTS: &str = r#"[
  {"iid": 41, "title": "Fix the crash on start", "state": "merged", "web_url": "https://gitlab.example.com/acme/tools/cli/-/merge_requests/41",
   "author": {"username": "octocat"}, "created_at": "2026-11-28T09:00:00Z", "updated_at": "2026-11-30T11:00:00Z",
   "labels": [], "references": {"full": "acme/tools/cli!41"}}
]"#;

/// The instance's search, for issues and merge requests, one page each; the latest updated first.
#[test]
fn a_search_on_demand_finds_issues_and_merge_requests_on_the_instance() {
    let (connector, read, _) = connector();
    read.on(Method::Get, "/search", ok(FOUND_ISSUES, &[]))
        .on(Method::Get, "/search", ok(FOUND_REQUESTS, &[]));

    let found = block_on(connector.lookup(&gargouille_source::Lookup::Search(" crash on start ".into()))).unwrap();

    let summary: Vec<_> = found
        .iter()
        .map(|item| (item.key.clone(), item.item_type, item.state))
        .collect();
    assert_eq!(
        summary,
        [
            (request(41), ItemType::MergeRequest, ItemState::Merged),
            (issue(7), ItemType::Issue, ItemState::Open),
        ]
    );
    assert_eq!(found[1].labels[0].name, "bug");
    assert_eq!(found[1].connection, "work");
    let asked: Vec<Vec<(String, String)>> = read.sent().iter().map(|sent| sent.query.clone()).collect();
    let pair = |name: &str, value: &str| (name.to_owned(), value.to_owned());
    assert_eq!(
        asked,
        [
            vec![
                pair("scope", "issues"),
                pair("search", "crash on start"),
                pair("per_page", "20")
            ],
            vec![
                pair("scope", "merge_requests"),
                pair("search", "crash on start"),
                pair("per_page", "20")
            ],
        ]
    );
}

/// Refused for its rate limit, the search fails with it; a blank text asks nothing.
#[test]
fn a_search_on_demand_respects_the_rate_limit_and_a_blank_text_asks_nothing() {
    let (refused, read, _) = connector();
    read.on(
        Method::Get,
        "/search",
        Response {
            status: 429,
            headers: vec![
                ("ratelimit-remaining".into(), "0".into()),
                ("ratelimit-limit".into(), "10".into()),
                ("ratelimit-reset".into(), "1800000000".into()),
            ],
            body: Vec::new(),
        },
    );
    let outcome = block_on(refused.lookup(&gargouille_source::Lookup::Search("crash".into())));
    assert!(matches!(outcome, Err(Error::RateLimited { reset_at: Some(_) })));
    assert_eq!(read.sent().len(), 1, "the merge requests not asked");

    let (connector, read, _) = connector();
    assert_eq!(
        block_on(connector.lookup(&gargouille_source::Lookup::Search(" ".into()))).unwrap(),
        []
    );
    assert_eq!(read.sent().len(), 0, "nothing asked");
}

/// An instance that keeps one scope out of its search (Admin › Search) refuses it: what the other
/// finds is the answer. Both refused, the search fails with the first refusal.
#[test]
fn a_search_on_demand_keeps_what_one_scope_finds_when_the_other_is_refused() {
    let (partial, read, _) = connector();
    read.on(
        Method::Get,
        "/search",
        Response {
            status: 403,
            headers: Vec::new(),
            body: br#"{"message":"403 Forbidden - Global Search is disabled for this scope"}"#.to_vec(),
        },
    )
    .on(Method::Get, "/search", ok(FOUND_REQUESTS, &[]));
    let found = block_on(partial.lookup(&gargouille_source::Lookup::Search("crash".into()))).unwrap();
    assert_eq!(
        found.iter().map(|item| item.key.clone()).collect::<Vec<_>>(),
        [request(41)]
    );

    let (refused, read, _) = connector();
    read.on(Method::Get, "/search", status(400))
        .on(Method::Get, "/search", status(403));
    let outcome = block_on(refused.lookup(&gargouille_source::Lookup::Search("crash".into())));
    assert!(matches!(outcome, Err(Error::Other(_))), "{outcome:?}");
}

// ----- people to mention (what follows an `@` in a comment) -----

/// The project's members (inherited ones too) first, then the instance's users; each person once,
/// blocked accounts left out.
#[test]
fn people_to_mention_are_the_projects_members_first_then_the_instances() {
    let (connector, read, _) = connector();
    read.on(
        Method::Get,
        "/projects/acme%2Ftools%2Fcli/members/all",
        ok(
            r#"[{"id": 2, "username": "grace", "name": "Grace Hopper", "state": "active", "avatar_url": "https://gitlab.example.com/uploads/-/system/user/avatar/2/avatar.png"},
                {"id": 5, "username": "gregor", "name": "Gregor", "state": "blocked", "avatar_url": null},
                {"id": 9, "username": "project_3_bot_4f2a", "name": "Group bot", "state": "active", "bot": true}]"#,
            &[],
        ),
    )
    .on(
        Method::Get,
        "/users",
        ok(
            r#"[{"id": 2, "username": "grace", "name": "Grace Hopper", "state": "active", "avatar_url": null},
                {"id": 7, "username": "grant", "name": "Grant", "state": "active", "avatar_url": "https://secure.gravatar.com/avatar/7"}]"#,
            &[],
        ),
    );

    let found = block_on(connector.people(
        &ItemKey::change("gitlab", "gitlab.example.com", "acme/tools/cli", 12),
        " gr ",
    ))
    .unwrap();

    let summary: Vec<_> = found
        .iter()
        .map(|person| (person.handle.as_str(), person.name.as_deref(), person.avatar.is_some()))
        .collect();
    assert_eq!(
        summary,
        [("grace", Some("Grace Hopper"), true), ("grant", Some("Grant"), true)],
        "blocked accounts and bots left out"
    );
    assert_eq!(found[0].mention, "@grace");
    assert_eq!(found[0].shown.as_deref(), Some("grace"));
    let asked: Vec<_> = read
        .sent()
        .iter()
        .map(|sent| (sent.path.clone(), sent.query.clone()))
        .collect();
    assert_eq!(
        asked,
        [
            (
                "/projects/acme%2Ftools%2Fcli/members/all".to_owned(),
                vec![
                    ("query".to_owned(), "gr".to_owned()),
                    ("per_page".to_owned(), "20".to_owned())
                ]
            ),
            (
                "/users".to_owned(),
                vec![
                    ("search".to_owned(), "gr".to_owned()),
                    ("per_page".to_owned(), "20".to_owned())
                ]
            ),
        ]
    );
}

/// An instance that keeps its user list to admins still finds the project's members.
#[test]
fn people_to_mention_when_the_instance_refuses_its_users_are_the_members() {
    let (connector, read, _) = connector();
    read.on(
        Method::Get,
        "/projects/acme%2Ftools%2Fcli/members/all",
        ok(
            r#"[{"id": 2, "username": "grace", "name": "Grace Hopper", "state": "active"}]"#,
            &[],
        ),
    )
    .on(Method::Get, "/users", status(403));
    let found = block_on(connector.people(
        &ItemKey::issue("gitlab", "gitlab.example.com", "acme/tools/cli", 3),
        "gr",
    ))
    .unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].handle, "grace");
}

#[test]
fn a_people_search_rate_limited_is_rate_limited() {
    let (connector, read, _) = connector();
    read.on(Method::Get, "/projects/acme%2Ftools%2Fcli/members/all", status(429))
        .on(Method::Get, "/users", status(429));
    let outcome = block_on(connector.people(
        &ItemKey::issue("gitlab", "gitlab.example.com", "acme/tools/cli", 3),
        "gr",
    ));
    assert!(matches!(outcome, Err(Error::RateLimited { .. })));
}

#[test]
fn a_blank_people_search_asks_nothing() {
    let (connector, read, _) = connector();
    let key = ItemKey::issue("gitlab", "gitlab.example.com", "acme/tools/cli", 3);
    assert_eq!(block_on(connector.people(&key, " ")).unwrap(), []);
    assert_eq!(read.sent().len(), 0, "nothing asked");
}

/// Only a refusal means the instance keeps its users to admins: a broken answer is the search's.
#[test]
fn people_to_mention_when_the_users_answer_fails_fails() {
    let (connector, read, _) = connector();
    read.on(
        Method::Get,
        "/projects/acme%2Ftools%2Fcli/members/all",
        ok(
            r#"[{"id": 2, "username": "grace", "name": "Grace Hopper", "state": "active"}]"#,
            &[],
        ),
    )
    .on(Method::Get, "/users", status(500));
    let outcome = block_on(connector.people(
        &ItemKey::issue("gitlab", "gitlab.example.com", "acme/tools/cli", 3),
        "gr",
    ));
    assert!(outcome.is_err());
}

/// Someone named in an item's discussion is mentioned as `@login`, as the people found are.
#[test]
fn a_login_in_a_discussion_is_mentioned_as_at_login() {
    let person = gargouille_source::SourceKind::person(&crate::GitLab, "grace").expect("a login is mentionable");
    assert_eq!(
        (person.handle.as_str(), person.shown.as_deref(), person.mention.as_str()),
        ("grace", Some("grace"), "@grace")
    );
    for blank in ["", "  ", "two words"] {
        assert_eq!(
            gargouille_source::SourceKind::person(&crate::GitLab, blank),
            None,
            "no mention"
        );
    }
}

#[test]
fn an_issues_uploads_are_made_absolute_on_its_instance() {
    let (connector, read, _) = connector();
    let base = "/projects/acme%2Ftools%2Fcli/issues/4";
    read.on(
        Method::Get,
        base,
        ok(
            r#"{"iid": 4, "title": "Crash", "state": "opened", "web_url": "https://gitlab.example.com/acme/tools/cli/-/issues/4",
              "updated_at": "2026-11-02T08:00:00Z", "description": "It crashes: ![shot](/uploads/0a1b/shot.png)", "user_notes_count": 1}"#,
            &[],
        ),
    )
    .on(
        Method::Get,
        &format!("{base}/notes"),
        ok(
            r#"[{"id": 1, "body": "Same <img src=\"/uploads/2c3d/mine.png\">", "system": false,
                 "author": {"username": "grace"}, "created_at": "2026-11-02T08:00:00Z"}]"#,
            &[],
        ),
    )
    .on(Method::Get, "/user", ok(r#"{"username": "me"}"#, &[]))
    .on(Method::Get, &format!("{base}/closed_by"), ok("[]", &[]));
    no_resource_events(&read, base);
    let Fetched::Fresh { value: sections, .. } = block_on(connector.details(&issue(4), None)).unwrap() else {
        panic!("details are always read");
    };
    assert_eq!(
        sections[0],
        Section::Description(
            "It crashes: ![shot](https://gitlab.example.com/acme/tools/cli/uploads/0a1b/shot.png)".into()
        )
    );
    let Some(Section::Discussion(discussion)) = sections
        .iter()
        .find(|section| matches!(section, Section::Discussion(_)))
    else {
        panic!("a discussion");
    };
    assert_eq!(
        discussion.comments[0].body,
        "Same <img src=\"https://gitlab.example.com/acme/tools/cli/uploads/2c3d/mine.png\">"
    );
}

#[test]
fn an_upload_of_its_instance_is_read_through_the_api_with_its_token() {
    let (connector, read, _) = connector();
    read.on(
        Method::Get,
        "/projects/acme%2Ftools%2Fcli/uploads/0a1b/shot.png",
        ok("\u{89}PNG", &[("content-type", "image/png")]),
    );

    let answer = block_on(
        connector
            .attachment("https://gitlab.example.com/acme/tools/cli/uploads/0a1b/shot.png", 1000)
            .expect("an upload of its instance"),
    )
    .unwrap();

    assert_eq!(answer.status, 200);
    let sent = read.sent();
    assert_eq!((sent[0].max_body, sent[0].redirect_back), (Some(1000), true));
    for elsewhere in [
        "https://gitlab.other.example/acme/tools/cli/uploads/0a1b/shot.png",
        "http://gitlab.example.com/acme/tools/cli/uploads/0a1b/shot.png",
        "https://gitlab.example.com/uploads/-/system/user/avatar/7/avatar.png",
    ] {
        assert!(connector.attachment(elsewhere, 1000).is_none(), "{elsewhere}");
    }
}
