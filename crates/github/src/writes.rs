//! What a click may do on a pull request or an issue, and doing it with the write token: REST
//! where it can, GraphQL for what REST cannot (ready for review, auto-merge).

use gargouille_model::{
    Action, Item, ItemKey, ItemRef, LineComment, MergeMethod, MergeStatus, Relation, Section, Side, Verdict,
};
use gargouille_source::http::{Method, Request, Response};
use gargouille_source::{Error, Receipt, Result, Target};
use serde::Deserialize;

use crate::GitHubConnector;

/// The actions of `item` with `sections`: done, a comment; while open, assigning it to me; on
/// an issue, closing it (with each change that closes it); on a pull request, its merge box's
/// (merge with each allowed method for the head commit shown, or join the merge queue where
/// the base branch has one; merge when ready where the
/// repository allows it, update the branch, ready for review), asking for a review (whom is the
/// user's choice: offered with an empty reviewer), a rerun per failed Actions run and, for who
/// may push, each ended Actions check run again.
pub(crate) fn actions(item: &Item, sections: &[Section]) -> Vec<Action> {
    // A stack has no conversation and no inbox: what is done is done to its pull requests.
    if matches!(item.key.item(), ItemRef::Stack(_)) {
        return Vec::new();
    }
    let state = item.state;
    let mut actions = vec![Action::MarkDone, Action::Comment { body: String::new() }];
    let open = state.may_be_open();
    if !open {
        return actions;
    }
    actions.push(Action::AssignToMe);
    if matches!(item.key.item(), ItemRef::Issue(_)) {
        actions.extend(closed_by(sections).map(|key| Action::Close {
            with: Some(key.clone()),
        }));
        actions.push(Action::Close { with: None });
        return actions;
    }
    let merge = sections.iter().find_map(|section| match section {
        Section::Merge(merge) => Some(merge),
        _ => None,
    });
    if let Some(merge) = merge {
        if merge.status == MergeStatus::Draft {
            actions.push(Action::ReadyForReview);
        } else if let Some(in_queue) = merge.queue {
            // The queue merges: joining it is merging when ready.
            actions.push(Action::MergeQueue { add: !in_queue });
        } else {
            actions.extend(merge.methods.iter().map(|&method| Action::Merge {
                method,
                head_sha: merge.head_sha.clone(),
                message: None,
                delete_branch: None,
            }));
        }
        // With a queue, merging when ready is joining it.
        let queued = merge.queue.is_some() && merge.status != MergeStatus::Draft;
        if queued {
            // Offered above.
        } else if merge.auto_merge {
            actions.push(Action::AutoMerge {
                enable: false,
                method: None,
            });
        } else if merge.auto_merge_allowed
            && matches!(merge.status, MergeStatus::Blocked(_) | MergeStatus::Checking)
            && let Some(&method) = merge.methods.first()
        {
            actions.push(Action::AutoMerge {
                enable: true,
                method: Some(method),
            });
        }
        if merge.can_update_branch {
            actions.push(Action::UpdateBranch { rebase: false });
        }
    }
    actions.push(Action::RequestReview {
        reviewer: String::new(),
    });
    // A review, its text and comments the user's: offered with each verdict.
    actions.extend(
        [Verdict::Comment, Verdict::Approve, Verdict::RequestChanges].map(|verdict| Action::Review {
            verdict,
            body: String::new(),
            comments: Vec::new(),
            head: None,
        }),
    );
    let (failed, each) = gargouille_model::reruns(sections);
    actions.extend(failed);
    if merge.and_then(|merge| merge.can_push) != Some(false) {
        actions.extend(each);
    }
    actions
}

/// The changes `sections` link as closing the item.
fn closed_by(sections: &[Section]) -> impl Iterator<Item = &ItemKey> {
    sections
        .iter()
        .filter_map(|section| match section {
            Section::Links(links) => Some(links),
            _ => None,
        })
        .flatten()
        .filter(|link| link.relation == Relation::ClosedBy && matches!(link.key.item(), ItemRef::Change(_)))
        .map(|link| &link.key)
}

/// Performs `action` on `target`, the write token's.
pub(crate) async fn perform(connector: &GitHubConnector, target: &Target, action: &Action) -> Result<Receipt> {
    let (repository, number) = repository_and_number(&target.key)?;
    let repo = format!("/repos/{repository}");
    only_on_a_pull_request(target, action)?;
    if let Some(receipt) = people_and_state(connector, target, action, &repo, number).await? {
        return Ok(receipt);
    }
    let response = match action {
        Action::MarkDone => {
            // Done on GitHub is a notification's: without a thread there is none.
            let thread = target.thread.as_deref().ok_or(Error::NotFound)?;
            send(
                connector,
                Request::new(Method::Delete, format!("/notifications/threads/{thread}")),
            )
            .await?
        }
        Action::Comment { body } => {
            if body.trim().is_empty() {
                return Err(Error::Other("an empty comment is not posted".to_owned()));
            }
            let response = send(
                connector,
                Request::new(Method::Post, format!("{repo}/issues/{number}/comments"))
                    .json(serde_json::json!({ "body": body })),
            )
            .await?;
            let created: Created = response.json()?;
            return Ok(Receipt {
                link: created.html_url,
                quota: response.quota(),
                ..Receipt::default()
            });
        }
        Action::Merge {
            method,
            head_sha,
            message,
            ..
        } => {
            let mut body = serde_json::json!({ "merge_method": method_name(*method), "sha": head_sha });
            if let Some(message) = message {
                // Its first line is the commit's title, the rest after a blank line its body.
                let (title, rest) = message.split_once('\n').unwrap_or((message, ""));
                body["commit_title"] = title.trim().into();
                body["commit_message"] = rest.trim().into();
            }
            send(
                connector,
                Request::new(Method::Put, format!("{repo}/pulls/{number}/merge")).json(body),
            )
            .await?
        }
        Action::RerunFailed { run_id } => {
            if !gargouille_source::is_number(run_id) {
                return Err(Error::Other(format!("not an Actions run: {run_id:?}")));
            }
            send(
                connector,
                Request::new(Method::Post, format!("{repo}/actions/runs/{run_id}/rerun-failed-jobs")),
            )
            .await?
        }
        Action::Rerun { run_id, job_id } => {
            let path = match job_id {
                Some(job) if gargouille_source::is_number(job) => format!("{repo}/actions/jobs/{job}/rerun"),
                None if gargouille_source::is_number(run_id) => format!("{repo}/actions/runs/{run_id}/rerun"),
                _ => return Err(Error::Other(format!("not an Actions job or run: {run_id:?}"))),
            };
            send(connector, Request::new(Method::Post, path)).await?
        }
        Action::UpdateBranch { rebase: false } => {
            send(
                connector,
                Request::new(Method::Put, format!("{repo}/pulls/{number}/update-branch")).json(serde_json::json!({})),
            )
            .await?
        }
        Action::ReadyForReview | Action::AutoMerge { .. } | Action::MergeQueue { .. } => {
            pull_mutation(connector, &repo, number, action).await?
        }
        _ => return Err(Error::Unsupported),
    };
    Ok(Receipt {
        quota: response.quota(),
        ..Receipt::default()
    })
}

/// Performs `action` when it assigns, closes, asks for a review, reviews or replies in a review
/// thread: `None` for another one.
async fn people_and_state(
    connector: &GitHubConnector,
    target: &Target,
    action: &Action,
    repo: &str,
    number: u64,
) -> Result<Option<Receipt>> {
    let response = match action {
        Action::AssignToMe => {
            let me: Login = send(connector, Request::get("/user")).await?.json()?;
            send(
                connector,
                Request::new(Method::Post, format!("{repo}/issues/{number}/assignees"))
                    .json(serde_json::json!({ "assignees": [me.login] })),
            )
            .await?
        }
        Action::Close { with } => {
            let said = match with {
                Some(change) => {
                    let reference = same_forge_reference(connector, &target.key, change)?;
                    let response = send(
                        connector,
                        Request::new(Method::Post, format!("{repo}/issues/{number}/comments"))
                            .json(serde_json::json!({ "body": format!("Closed with {reference}.") })),
                    )
                    .await?;
                    let created: Created = response.json()?;
                    created.html_url
                }
                None => None,
            };
            let response = send(
                connector,
                Request::new(Method::Patch, format!("{repo}/issues/{number}"))
                    .json(serde_json::json!({ "state": "closed", "state_reason": "completed" })),
            )
            .await?;
            return Ok(Some(Receipt {
                link: said,
                quota: response.quota(),
                ..Receipt::default()
            }));
        }
        Action::RequestReview { reviewer } => {
            let reviewer = reviewer.trim();
            if !gargouille_model::is_reviewer(reviewer) {
                return Err(Error::Other(format!("not a login or a team: {reviewer:?}")));
            }
            let body = match reviewer.strip_prefix('@') {
                // `@acme/core` or `@core`: GitHub takes the team's slug.
                Some(team) => {
                    let slug = team.rsplit('/').next().unwrap_or(team);
                    serde_json::json!({ "team_reviewers": [slug] })
                }
                None => serde_json::json!({ "reviewers": [reviewer] }),
            };
            send(
                connector,
                Request::new(Method::Post, format!("{repo}/pulls/{number}/requested_reviewers")).json(body),
            )
            .await?
        }
        Action::Review { .. } | Action::Reply { .. } => return reviewing(connector, action, repo, number).await,
        _ => return Ok(None),
    };
    Ok(Some(Receipt {
        quota: response.quota(),
        ..Receipt::default()
    }))
}

/// Refuses a pull request's write on an issue: they share their numbers, so it would reach the
/// pull request numbered as the issue.
fn only_on_a_pull_request(target: &Target, action: &Action) -> Result<()> {
    let pull_only = matches!(
        action,
        Action::Merge { .. }
            | Action::UpdateBranch { .. }
            | Action::ReadyForReview
            | Action::AutoMerge { .. }
            | Action::RequestReview { .. }
            | Action::Review { .. }
            | Action::Reply { .. }
    );
    let change = matches!(target.key.item(), ItemRef::Change(_));
    // Closing is an issue's: a pull request closed so would be abandoned.
    if (pull_only && !change) || (matches!(action, Action::Close { .. }) && change) {
        return Err(Error::Unsupported);
    }
    Ok(())
}

/// How `change` is named in a comment on `issue`: `#12` in its repository, `acme/docs#3` in
/// another one of the same host. A change elsewhere is not linked from here.
fn same_forge_reference(connector: &GitHubConnector, issue: &ItemKey, change: &ItemKey) -> Result<String> {
    let ItemRef::Change(number) = change.item() else {
        return Err(Error::Unsupported);
    };
    if change.kind() != crate::KIND || change.host() != connector.host {
        return Err(Error::Unsupported);
    }
    Ok(if change.path() == issue.path() {
        format!("#{number}")
    } else {
        format!("{}#{number}", change.path())
    })
}

fn repository_and_number(key: &ItemKey) -> Result<(&str, u64)> {
    match key.item() {
        ItemRef::Change(number) | ItemRef::Issue(number) => Ok((key.path(), *number)),
        ItemRef::Ticket(_) | ItemRef::Stack(_) => Err(Error::Unsupported),
    }
}

async fn send(connector: &GitHubConnector, request: Request) -> Result<Response> {
    connector.write.send(request).await
}

/// A review submitted or a reply in a thread; `None` for any other action.
async fn reviewing(connector: &GitHubConnector, action: &Action, repo: &str, number: u64) -> Result<Option<Receipt>> {
    match action {
        Action::Review {
            verdict,
            body,
            comments,
            head,
        } => Ok(Some(
            review(connector, repo, number, *verdict, body, comments, head.as_deref()).await?,
        )),
        Action::Reply { thread, body } => {
            if body.trim().is_empty() {
                return Err(Error::Other("an empty reply is not posted".to_owned()));
            }
            let response = mutation(
                connector,
                "mutation($thread: ID!, $body: String!) { addPullRequestReviewThreadReply(input: {pullRequestReviewThreadId: $thread, body: $body}) { comment { url } } }",
                serde_json::json!({ "thread": thread, "body": body }),
            )
            .await?;
            let replied: Replied = response.json()?;
            Ok(Some(Receipt {
                link: replied
                    .data
                    .and_then(|data| data.add_pull_request_review_thread_reply)
                    .and_then(|reply| reply.comment)
                    .and_then(|comment| comment.url),
                quota: response.quota(),
                ..Receipt::default()
            }))
        }
        _ => Ok(None),
    }
}

/// Submits a review of pull request `number`: one request, its line comments in it, given on
/// `head` when said. A comment or a request for changes says something: a text or a comment.
#[allow(
    clippy::too_many_arguments,
    reason = "the review's parts, as the action carries them"
)]
async fn review(
    connector: &GitHubConnector,
    repo: &str,
    number: u64,
    verdict: Verdict,
    body: &str,
    comments: &[LineComment],
    head: Option<&str>,
) -> Result<Receipt> {
    let silent = body.trim().is_empty();
    match verdict {
        Verdict::Comment if silent && comments.is_empty() => {
            return Err(Error::Other("an empty review is not submitted".to_owned()));
        }
        Verdict::RequestChanges if silent => {
            return Err(Error::Other("a request for changes says what to change".to_owned()));
        }
        _ => {}
    }
    // A head that is no commit would be refused (422), or reach another endpoint.
    if head.is_some_and(|head| !gargouille_model::is_commit_id(head)) {
        return Err(Error::Other("a review is given on a commit".to_owned()));
    }
    let side = |side: Side| match side {
        Side::Old => "LEFT",
        Side::New => "RIGHT",
    };
    let comments: Vec<serde_json::Value> = comments
        .iter()
        .map(|comment| {
            let mut json = serde_json::json!({
                "path": comment.path,
                "body": comment.body,
                "line": comment.line,
                "side": side(comment.side),
            });
            if let Some(start) = comment.start_line.filter(|&start| start < comment.line) {
                json["start_line"] = start.into();
                json["start_side"] = side(comment.side).into();
            }
            json
        })
        .collect();
    let event = match verdict {
        Verdict::Comment => "COMMENT",
        Verdict::Approve => "APPROVE",
        Verdict::RequestChanges => "REQUEST_CHANGES",
    };
    let mut json = serde_json::json!({ "event": event, "body": body, "comments": comments });
    if let Some(head) = head {
        json["commit_id"] = head.into();
    }
    let response = send(
        connector,
        Request::new(Method::Post, format!("{repo}/pulls/{number}/reviews")).json(json),
    )
    .await?;
    let created: Created = response.json()?;
    Ok(Receipt {
        link: created.html_url,
        quota: response.quota(),
        ..Receipt::default()
    })
}

#[derive(Debug, Deserialize)]
struct Replied {
    data: Option<RepliedData>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RepliedData {
    add_pull_request_review_thread_reply: Option<Reply>,
}

#[derive(Debug, Deserialize)]
struct Reply {
    comment: Option<ReplyComment>,
}

#[derive(Debug, Deserialize)]
struct ReplyComment {
    url: Option<String>,
}

/// GitHub's name of a merge method, as REST takes it.
fn method_name(method: MergeMethod) -> &'static str {
    match method {
        MergeMethod::Merge => "merge",
        MergeMethod::Squash => "squash",
        MergeMethod::Rebase => "rebase",
    }
}

#[derive(Debug, Deserialize)]
struct Created {
    html_url: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Login {
    login: String,
}

#[derive(Debug, Deserialize)]
struct NodeId {
    node_id: String,
}

/// Performs `action` on pull request `number` through GraphQL: what REST cannot do (ready for
/// review, merge when ready, the merge queue).
async fn pull_mutation(connector: &GitHubConnector, repo: &str, number: u64, action: &Action) -> Result<Response> {
    let id = node_id(connector, repo, number).await?;
    let (query, variables) = match action {
        Action::ReadyForReview => (
            "mutation($id: ID!) { markPullRequestReadyForReview(input: {pullRequestId: $id}) { clientMutationId } }",
            serde_json::json!({ "id": id }),
        ),
        Action::AutoMerge { enable: true, method } => (
            "mutation($id: ID!, $method: PullRequestMergeMethod!) { enablePullRequestAutoMerge(input: {pullRequestId: $id, mergeMethod: $method}) { clientMutationId } }",
            serde_json::json!({
                "id": id,
                "method": method_name(method.unwrap_or(MergeMethod::Merge)).to_ascii_uppercase(),
            }),
        ),
        Action::AutoMerge { enable: false, .. } => (
            "mutation($id: ID!) { disablePullRequestAutoMerge(input: {pullRequestId: $id}) { clientMutationId } }",
            serde_json::json!({ "id": id }),
        ),
        Action::MergeQueue { add: true } => (
            "mutation($id: ID!) { enqueuePullRequest(input: {pullRequestId: $id}) { clientMutationId } }",
            serde_json::json!({ "id": id }),
        ),
        Action::MergeQueue { add: false } => (
            "mutation($id: ID!) { dequeuePullRequest(input: {id: $id}) { clientMutationId } }",
            serde_json::json!({ "id": id }),
        ),
        _ => return Err(Error::Unsupported),
    };
    mutation(connector, query, variables).await
}

/// The GraphQL id of pull request `number`.
async fn node_id(connector: &GitHubConnector, repo: &str, number: u64) -> Result<String> {
    let pull: NodeId = send(connector, Request::get(format!("{repo}/pulls/{number}")))
        .await?
        .json()?;
    Ok(pull.node_id)
}

#[derive(Debug, Deserialize)]
struct Answer {
    #[serde(default)]
    errors: Vec<GraphQlError>,
}

#[derive(Debug, Deserialize)]
struct GraphQlError {
    message: String,
    #[serde(rename = "type")]
    kind: Option<String>,
}

/// Sends `query` with `variables`; an error GitHub answers with (a 200 with `errors`) is one.
async fn mutation(connector: &GitHubConnector, query: &str, variables: serde_json::Value) -> Result<Response> {
    let response = send(
        connector,
        Request::new(Method::Post, connector.graphql())
            .json(serde_json::json!({ "query": query, "variables": variables })),
    )
    .await?;
    let answer: Answer = response.json()?;
    if let Some(error) = answer.errors.first() {
        return Err(match error.kind.as_deref() {
            Some("NOT_FOUND") => Error::NotFound,
            Some("FORBIDDEN") => Error::Unauthorized(error.message.clone()),
            _ => Error::Other(format!("GitHub: {}", error.message)),
        });
    }
    Ok(response)
}
