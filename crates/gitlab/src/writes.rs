//! What a click may do on a merge request or an issue, and doing it with the write token.

use gargouille_model::{
    Action, Item, ItemKey, ItemRef, ItemType, MergeMethod, MergeStatus, Relation, Section, Verdict,
};
use gargouille_source::http::{Method, Request};
use gargouille_source::{Error, Receipt, Result, Target};
use serde::Deserialize;

use crate::{GitLabConnector, project_id};

/// The actions of `item` with `sections`: done, a comment; while open, assigning it to me; on an
/// issue, closing it (with each merge request closing it); on a merge request, its merge box's
/// (merge with each allowed method for the head commit shown, merge when the pipeline succeeds,
/// rebase), asking for a review (whom is the user's choice: offered with an empty reviewer), a
/// retry of its failed pipeline and, for who may push, each ended pipeline run again.
pub(crate) fn actions(item: &Item, sections: &[Section]) -> Vec<Action> {
    let mut actions = vec![Action::MarkDone, Action::Comment { body: String::new() }];
    if !item.state.may_be_open() {
        return actions;
    }
    actions.push(Action::AssignToMe);
    if item.item_type == ItemType::Issue {
        let closing = sections
            .iter()
            .filter_map(|section| match section {
                Section::Links(links) => Some(links),
                _ => None,
            })
            .flatten()
            .filter(|link| link.relation == Relation::ClosedBy && matches!(link.key.item(), ItemRef::Change(_)));
        actions.extend(closing.map(|link| Action::Close {
            with: Some(link.key.clone()),
        }));
        actions.push(Action::Close { with: None });
        return actions;
    }
    if item.item_type != ItemType::MergeRequest {
        return actions;
    }
    let merge = sections.iter().find_map(|section| match section {
        Section::Merge(merge) => Some(merge),
        _ => None,
    });
    if let Some(merge) = merge {
        // With a merge train, the train merges: joining it is merging when ready.
        let train = merge.queue.filter(|_| merge.status != MergeStatus::Draft);
        if let Some(on_train) = train {
            actions.push(Action::MergeQueue { add: !on_train });
        } else if merge.status != MergeStatus::Draft {
            actions.extend(merge.methods.iter().map(|&method| Action::Merge {
                method,
                head_sha: merge.head_sha.clone(),
                message: None,
                delete_branch: None,
            }));
        }
        if train.is_some() {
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
            actions.push(Action::UpdateBranch { rebase: true });
        }
    }
    actions.push(Action::RequestReview {
        reviewer: String::new(),
    });
    // A review, its text and comments the user's; GitLab is not asked for changes here.
    actions.extend([Verdict::Comment, Verdict::Approve].map(|verdict| Action::Review {
        verdict,
        body: String::new(),
        comments: Vec::new(),
        head: None,
    }));
    let (failed, each) = gargouille_model::reruns(sections);
    actions.extend(failed);
    if merge.and_then(|merge| merge.can_push) != Some(false) {
        actions.extend(each);
    }
    actions
}

/// The request running pipeline `run` of merge request `item` (its API path) of `project` again
/// as it ran: a merge request pipeline made again for the merge request, another one for its
/// branch.
async fn run_again(connector: &GitLabConnector, project: &str, item: &str, run: &str) -> Result<Request> {
    #[derive(Deserialize)]
    struct Ran {
        #[serde(default)]
        source: String,
        #[serde(rename = "ref", default)]
        branch: String,
    }
    let ran: Ran = connector
        .write
        .send(Request::get(format!("{project}/pipelines/{run}")))
        .await?
        .json()?;
    Ok(if ran.source == "merge_request_event" {
        Request::new(Method::Post, format!("{item}/pipelines"))
    } else if ran.branch.is_empty() {
        return Err(Error::Unsupported);
    } else {
        Request::new(Method::Post, format!("{project}/pipeline")).query("ref", ran.branch)
    })
}

/// Performs `action` on `target`, the write token's.
#[allow(clippy::too_many_lines, reason = "one arm per action GitLab takes")]
pub(crate) async fn perform(connector: &GitLabConnector, target: &Target, action: &Action) -> Result<Receipt> {
    let project = format!("/projects/{}", project_id(target.key.path()));
    let (noun, iid) = match target.key.item() {
        ItemRef::Change(iid) => ("merge_requests", *iid),
        ItemRef::Issue(iid) => ("issues", *iid),
        ItemRef::Ticket(_) | ItemRef::Stack(_) => return Err(Error::Unsupported),
    };
    let item = format!("{project}/{noun}/{iid}");
    let change = |path: &str| {
        if noun == "merge_requests" {
            Ok(format!("{item}/{path}"))
        } else {
            Err(Error::Unsupported)
        }
    };
    let request = match action {
        Action::Review { .. } | Action::Reply { .. } => return reviewing(connector, action, &item, noun).await,
        Action::MarkDone => {
            // Done on GitLab is a todo's: without one, there is none.
            let todo = target.thread.as_deref().ok_or(Error::NotFound)?;
            Request::new(Method::Post, format!("/todos/{todo}/mark_as_done"))
        }
        Action::Comment { body } => {
            if body.trim().is_empty() {
                return Err(Error::Other("an empty comment is not posted".to_owned()));
            }
            Request::new(Method::Post, format!("{item}/notes")).json(serde_json::json!({ "body": body }))
        }
        Action::Merge {
            method,
            head_sha,
            message,
            delete_branch,
        } => {
            let squash = *method == MergeMethod::Squash;
            let mut body = serde_json::json!({ "sha": head_sha, "squash": squash });
            if let Some(message) = message {
                let field = if squash {
                    "squash_commit_message"
                } else {
                    "merge_commit_message"
                };
                body[field] = message.clone().into();
            }
            if let Some(delete) = delete_branch {
                body["should_remove_source_branch"] = (*delete).into();
            }
            Request::new(Method::Put, change("merge")?).json(body)
        }
        // `auto_merge` since GitLab 17; `merge_when_pipeline_succeeds` before.
        Action::AutoMerge { enable: true, method } => {
            Request::new(Method::Put, change("merge")?).json(serde_json::json!({
                "squash": *method == Some(MergeMethod::Squash),
                "auto_merge": true,
                "merge_when_pipeline_succeeds": true,
            }))
        }
        Action::AutoMerge { enable: false, .. } | Action::MergeQueue { add: false } => {
            Request::new(Method::Post, change("cancel_merge_when_pipeline_succeeds")?)
        }
        // `auto_merge` since GitLab 17.11; `when_pipeline_succeeds` before.
        Action::MergeQueue { add: true } => {
            change("merge")?;
            Request::new(Method::Post, format!("{project}/merge_trains/merge_requests/{iid}"))
                .json(serde_json::json!({ "auto_merge": true, "when_pipeline_succeeds": true }))
        }
        Action::UpdateBranch { rebase: true } => Request::new(Method::Put, change("rebase")?),
        Action::RerunFailed { run_id } => {
            if !gargouille_source::is_number(run_id) {
                return Err(Error::Other(format!("not a pipeline: {run_id:?}")));
            }
            Request::new(Method::Post, format!("{project}/pipelines/{run_id}/retry"))
        }
        Action::Rerun { run_id, job_id } => match job_id {
            Some(job) if gargouille_source::is_number(job) => {
                Request::new(Method::Post, format!("{project}/jobs/{job}/retry"))
            }
            None if gargouille_source::is_number(run_id) && noun == "merge_requests" => {
                run_again(connector, &project, &item, run_id).await?
            }
            None if gargouille_source::is_number(run_id) => return Err(Error::Unsupported),
            Some(job) => return Err(Error::Other(format!("not a job: {job:?}"))),
            None => return Err(Error::Other(format!("not a pipeline: {run_id:?}"))),
        },
        Action::AssignToMe => assign_me(connector, &item).await?,
        Action::Close { with } => {
            if noun != "issues" {
                return Err(Error::Unsupported);
            }
            if let Some(change) = with {
                let reference = merge_request_reference(connector, &target.key, change)?;
                connector
                    .write
                    .send(
                        Request::new(Method::Post, format!("{item}/notes"))
                            .json(serde_json::json!({ "body": format!("Closed with {reference}.") })),
                    )
                    .await?;
            }
            Request::new(Method::Put, item.clone()).json(serde_json::json!({ "state_event": "close" }))
        }
        Action::RequestReview { reviewer } => {
            if noun != "merge_requests" {
                return Err(Error::Unsupported);
            }
            ask_for_review(connector, &item, reviewer).await?
        }
        _ => return Err(Error::Unsupported),
    };
    let response = connector.write.send(request).await?;
    Ok(Receipt {
        quota: response.quota(),
        ..Receipt::default()
    })
}

/// A review submitted on merge request `item` (its API path), or a reply in one of its
/// discussions.
async fn reviewing(connector: &GitLabConnector, action: &Action, item: &str, noun: &str) -> Result<Receipt> {
    if noun != "merge_requests" {
        return Err(Error::Unsupported);
    }
    match action {
        Action::Review {
            verdict,
            body,
            comments,
            head,
        } => {
            crate::review::submit(
                connector.write.as_ref(),
                item,
                *verdict,
                body,
                comments,
                head.as_deref(),
            )
            .await
        }
        Action::Reply { thread, body } => {
            if body.trim().is_empty() {
                return Err(Error::Other("an empty reply is not posted".to_owned()));
            }
            // A discussion's id goes into the path: letters and digits only.
            if thread.is_empty() || !thread.chars().all(|c| c.is_ascii_alphanumeric()) {
                return Err(Error::NotFound);
            }
            let response = connector
                .write
                .send(
                    Request::new(Method::Post, format!("{item}/discussions/{thread}/notes"))
                        .json(serde_json::json!({ "body": body })),
                )
                .await?;
            Ok(Receipt {
                quota: response.quota(),
                ..Receipt::default()
            })
        }
        _ => Err(Error::Unsupported),
    }
}

/// How `change` is named in a note on `issue`: `!12` in its project, `acme/docs!3` in another
/// one of the same site. A change elsewhere is not linked from here.
fn merge_request_reference(connector: &GitLabConnector, issue: &ItemKey, change: &ItemKey) -> Result<String> {
    let ItemRef::Change(iid) = change.item() else {
        return Err(Error::Unsupported);
    };
    if change.kind() != crate::KIND || change.host() != connector.host {
        return Err(Error::Unsupported);
    }
    Ok(if change.path() == issue.path() {
        format!("!{iid}")
    } else {
        format!("{}!{iid}", change.path())
    })
}

/// Someone, by id.
#[derive(Debug, Deserialize)]
struct Someone {
    id: u64,
}

/// Who an item is assigned to, who reviews it.
#[derive(Debug, Deserialize)]
struct People {
    #[serde(default)]
    assignees: Vec<Someone>,
    #[serde(default)]
    reviewers: Vec<Someone>,
}

/// The request adding the token's user to `item`'s assignees.
async fn assign_me(connector: &GitLabConnector, item: &str) -> Result<Request> {
    let me: Someone = connector.write.send(Request::get("/user")).await?.json()?;
    let now: People = connector.write.send(Request::get(item)).await?.json()?;
    let mut ids: Vec<u64> = now.assignees.iter().map(|someone| someone.id).collect();
    if !ids.contains(&me.id) {
        ids.push(me.id);
    }
    Ok(Request::new(Method::Put, item.to_owned()).json(serde_json::json!({ "assignee_ids": ids })))
}

/// The request adding user `reviewer` (a username) to merge request `item`'s reviewers.
async fn ask_for_review(connector: &GitLabConnector, item: &str, reviewer: &str) -> Result<Request> {
    let reviewer = reviewer.trim();
    if reviewer.starts_with('@') {
        // GitLab asks people; a group is not a reviewer.
        return Err(Error::Unsupported);
    }
    if reviewer.is_empty() {
        return Err(Error::Other("nobody to ask for a review".to_owned()));
    }
    let found: Vec<Someone> = connector
        .write
        .send(Request::get("/users").query("username", reviewer))
        .await?
        .json()?;
    let asked = found.first().ok_or(Error::NotFound)?.id;
    let now: People = connector.write.send(Request::get(item)).await?.json()?;
    let mut ids: Vec<u64> = now.reviewers.iter().map(|someone| someone.id).collect();
    if !ids.contains(&asked) {
        ids.push(asked);
    }
    Ok(Request::new(Method::Put, item.to_owned()).json(serde_json::json!({ "reviewer_ids": ids })))
}
