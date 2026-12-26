//! The feeds: pending todos, the open merge requests that ask for your review, and the open
//! issues and merge requests assigned to you or opened by you.

use gargouille_model::{FeedEntry, Item, ItemKey, ItemState, ItemType, Label, Quota, Reason, Timestamp};
use gargouille_source::http::{Request, Response};
use gargouille_source::{Error, FeedState, Poll, PollReport, Result};

use crate::{GitLabConnector, KIND, api};

/// Pending todos: everything GitLab wants you to see.
pub(crate) const TODOS: &str = "todos";
/// Open merge requests where you are a reviewer, with or without a todo.
pub(crate) const REVIEW_REQUESTS: &str = "review_requests";
/// Open issues assigned to you.
pub(crate) const ASSIGNED_ISSUES: &str = "assigned_issues";
/// Open merge requests assigned to you.
pub(crate) const ASSIGNED_MERGE_REQUESTS: &str = "assigned_merge_requests";
/// Open merge requests you opened.
pub(crate) const AUTHORED_MERGE_REQUESTS: &str = "authored_merge_requests";

const PER_PAGE: &str = "100";
/// At most 1 000 entries.
const MAX_PAGES: usize = 10;

pub(crate) async fn todos(connector: &GitLabConnector, state: &FeedState, report: &dyn PollReport) -> Result<Poll> {
    let first = Request::get("/todos")
        .query("state", "pending")
        .query("per_page", PER_PAGE);
    let (entries, quota) = pages(connector, first, report, |todos: Vec<api::Todo>| {
        todos
            .into_iter()
            .filter_map(|todo| {
                let project = todo.project?.path_with_namespace;
                let target = todo.target?;
                let item_type = match todo.target_type.as_str() {
                    "MergeRequest" => ItemType::MergeRequest,
                    "Issue" => ItemType::Issue,
                    other => {
                        tracing::debug!(kind = other, "todo target not supported yet; left out");
                        return None;
                    }
                };
                Some(FeedEntry {
                    item: item(connector, item_type, &project, target),
                    thread: Some(todo.id.to_string()),
                    reason: Some(reason(&todo.action_name)),
                    unread: true,
                    position: None,
                    board_status: None,
                    board_color: None,
                    keep_stored_item: false,
                })
            })
            .collect()
    })
    .await?;
    Ok(poll(entries, state, quota))
}

pub(crate) async fn review_requests(
    connector: &GitLabConnector,
    state: &FeedState,
    report: &dyn PollReport,
) -> Result<Poll> {
    let username = connector.username().await?;
    let first = Request::get("/merge_requests")
        .query("scope", "all")
        .query("state", "opened")
        .query("reviewer_username", username)
        .query("per_page", PER_PAGE);
    let (entries, quota) = pages(connector, first, report, |requests: Vec<api::Target>| {
        requests
            .into_iter()
            .filter_map(|request| {
                // `group/sub/app!12`: the project, across projects.
                let project = request.references.as_ref()?.full.rsplit_once('!')?.0.to_owned();
                Some(FeedEntry {
                    item: item(connector, ItemType::MergeRequest, &project, request),
                    thread: None,
                    reason: Some(Reason::ReviewRequested),
                    unread: false,
                    position: None,
                    board_status: None,
                    board_color: None,
                    keep_stored_item: false,
                })
            })
            .collect()
    })
    .await?;
    Ok(poll(entries, state, quota))
}

/// The open issues or merge requests (`item_type`) of `scope` (`assigned_to_me`,
/// `created_by_me`), each brought for `reason`, the most recently updated first.
///
/// A list that fits on one page is asked again conditionally: unchanged, GitLab answers 304 and
/// nothing is read. A longer one is read in full every time (an item leaving a later page does
/// not change the first).
pub(crate) async fn mine(
    connector: &GitLabConnector,
    state: &FeedState,
    report: &dyn PollReport,
    item_type: ItemType,
    scope: &str,
    reason: Reason,
) -> Result<Poll> {
    let (path, mark) = match item_type {
        ItemType::MergeRequest => ("/merge_requests", '!'),
        _ => ("/issues", '#'),
    };
    let first = Request::get(path)
        .query("scope", scope)
        .query("state", "opened")
        .query("order_by", "updated_at")
        .query("sort", "desc")
        .query("per_page", PER_PAGE)
        .etag(state.etag.clone());
    let mut etag = None;
    let listed = pages_with(
        connector,
        first,
        report,
        |response| etag = response.etag().map(str::to_owned),
        |targets: Vec<api::Target>| {
            targets
                .into_iter()
                .filter_map(|target| {
                    // `group/sub/app!12`, `group/sub/app#7`: the project, across projects.
                    let project = target.references.as_ref()?.full.rsplit_once(mark)?.0.to_owned();
                    Some(FeedEntry {
                        item: item(connector, item_type, &project, target),
                        thread: None,
                        reason: Some(reason),
                        unread: false,
                        position: None,
                        board_status: None,
                        board_color: None,
                        keep_stored_item: false,
                    })
                })
                .collect()
        },
    )
    .await?;
    let Some((entries, quota, one_page)) = listed else {
        return Ok(Poll {
            entries: Vec::new(),
            unchanged: true,
            complete: true,
            state: state.clone(),
            next_poll_after: None,
            quota: None,
        });
    };
    let mut poll = poll(entries, state, quota);
    poll.state.etag = if one_page { etag } else { None };
    Ok(poll)
}

fn poll(entries: Vec<FeedEntry>, state: &FeedState, quota: Option<Quota>) -> Poll {
    Poll {
        entries,
        unchanged: false,
        complete: true,
        state: state.clone(),
        next_poll_after: None,
        quota,
    }
}

/// The entries of every page of a list, following `Link: rel="next"`, at most [`MAX_PAGES`].
/// Each page's entries are reported before the next page is read: they show sooner, and a page
/// failing later keeps them.
async fn pages<T: serde::de::DeserializeOwned>(
    connector: &GitLabConnector,
    first: Request,
    report: &dyn PollReport,
    entries: impl Fn(Vec<T>) -> Vec<FeedEntry>,
) -> Result<(Vec<FeedEntry>, Option<Quota>)> {
    let read = pages_with(connector, first, report, |_| {}, entries).await?;
    // Asked without a validator: never unchanged.
    let (entries, quota, _) = read.unwrap_or_default();
    Ok((entries, quota))
}

/// [`pages`], `seen` given the first response; `None` when it is unchanged (a 304), else the
/// entries, the quota, and whether they fit on one page.
async fn pages_with<T: serde::de::DeserializeOwned>(
    connector: &GitLabConnector,
    first: Request,
    report: &dyn PollReport,
    mut seen: impl FnMut(&Response),
    entries: impl Fn(Vec<T>) -> Vec<FeedEntry>,
) -> Result<Option<(Vec<FeedEntry>, Option<Quota>, bool)>> {
    let mut response: Response = connector.read.send(first).await?;
    if response.not_modified() {
        return Ok(None);
    }
    seen(&response);
    let one_page = response.next_page().is_none();
    let mut quota = response.quota();
    let mut page = entries(response.json()?);
    let mut all = Vec::new();
    for _ in 1..MAX_PAGES {
        let Some(next) = response.next_page() else { break };
        report.entries(page.clone(), false).await;
        all.append(&mut page);
        response = connector.read.send(Request::get(next)).await?;
        quota = response.quota().or(quota);
        page = entries(response.json()?);
    }
    all.append(&mut page);
    if response.next_page().is_some() {
        tracing::warn!(
            connection = connector.connection,
            "more than {MAX_PAGES} pages; the oldest are left out"
        );
    }
    Ok(Some((all, quota, one_page)))
}

/// How many hits a search on demand reads, of each of issues and merge requests: one page.
const SEARCH_PER_PAGE: &str = "20";

/// A search on demand (`Lookup::Search`, the palette's "Search GitLab for …"): the instance's
/// search (`GET /search`) for `said`, its issues then its merge requests, one page each; merged,
/// the latest updated first. A scope the instance refuses finds nothing; both refused, the search
/// fails with the first refusal. Nothing is asked for a blank text.
pub(crate) async fn search(connector: &GitLabConnector, said: &str) -> Result<Vec<Item>> {
    let said = said.trim();
    if said.is_empty() {
        return Ok(Vec::new());
    }
    let mut items = Vec::new();
    let mut refused = None;
    let mut answered = false;
    for (scope, item_type, mark) in [
        ("issues", ItemType::Issue, '#'),
        ("merge_requests", ItemType::MergeRequest, '!'),
    ] {
        let response = connector
            .read
            .send(
                Request::get("/search")
                    .query("scope", scope)
                    .query("search", said)
                    .query("per_page", SEARCH_PER_PAGE),
            )
            .await;
        let targets: Vec<api::Target> = match response {
            Ok(response) => response.json()?,
            // An instance may keep one scope out of its search (Admin › Search): the other's
            // answer stands. A rate limit or no answer is the search's.
            Err(error @ (Error::Unauthorized(_) | Error::Other(_) | Error::NotFound)) => {
                refused.get_or_insert(error);
                continue;
            }
            Err(error) => return Err(error),
        };
        answered = true;
        items.extend(targets.into_iter().filter_map(|target| {
            // `group/sub/app#7`, `group/sub/app!12`: the project, across projects.
            let project = target.references.as_ref()?.full.rsplit_once(mark)?.0.to_owned();
            Some(item(connector, item_type, &project, target))
        }));
    }
    if let (false, Some(error)) = (answered, refused) {
        return Err(error);
    }
    items.sort_by_key(|item| std::cmp::Reverse(item.updated_at));
    Ok(items)
}

pub(crate) fn item(connector: &GitLabConnector, item_type: ItemType, project: &str, target: api::Target) -> Item {
    let key = match item_type {
        ItemType::MergeRequest => ItemKey::change(KIND, &connector.host, project, target.iid),
        _ => ItemKey::issue(KIND, &connector.host, project, target.iid),
    };
    let state = match target.state.as_str() {
        "merged" => ItemState::Merged,
        // GitLab's state says no more than closed: an issue closed is done. A merge request closed
        // was not merged.
        "closed" if item_type == ItemType::Issue => ItemState::Done,
        "closed" => ItemState::Closed,
        "opened" if target.draft => ItemState::Draft,
        "opened" => ItemState::Open,
        _ => ItemState::Unknown,
    };
    let updated_at = Timestamp::parse(&target.updated_at).unwrap_or(Timestamp(0));
    Item {
        key,
        connection: connector.connection.clone(),
        item_type,
        title: target.title,
        state,
        url: target.web_url,
        author: target.author.as_ref().map(|author| author.username.clone()),
        author_is_bot: target.author.as_ref().is_some_and(|author| author.bot),
        author_avatar: target.author.as_ref().and_then(|author| author.avatar_url.clone()),
        created_at: target.created_at.as_deref().and_then(Timestamp::parse),
        updated_at,
        labels: target
            .labels
            .into_iter()
            .map(|name| Label { name, color: None })
            .collect(),
        stack: None,
        ext: None,
    }
}

/// GitLab's todo actions.
pub(crate) fn reason(action: &str) -> Reason {
    match action {
        "review_requested" => Reason::ReviewRequested,
        "approval_required" => Reason::ApprovalRequired,
        "mentioned" | "directly_addressed" => Reason::Mention,
        // `marked`: you added it yourself, you mean to do it.
        "assigned" | "marked" => Reason::Assigned,
        "build_failed" => Reason::CiFailed,
        "unmergeable" => Reason::Unmergeable,
        _ => Reason::Other,
    }
}
