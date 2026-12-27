//! A pull request's or an issue's details, as sections.

use std::collections::HashMap;

use gargouille_model::{
    Branch, ChangeSize, Check, CheckConclusion, CheckStatus, CheckStep, Comment, CommentReview, Discussion, Fact,
    Happened, ItemKey, Link, MergeMessage, MergeMethod, MergeRequirement, MergeRule, MergeStatus, Mergeability,
    Relation, Review, ReviewState, RuleState, Section, SourceEvent, Timestamp,
};
use gargouille_source::http::{Method, Request, Transport, last_pages};
use gargouille_source::{Error, Fetched, Result, Validator};

use crate::me::Me;
use crate::{GitHubConnector, KIND, api, stacks};

/// The latest comments kept: the rows count them from the source's total.
const COMMENTS: usize = gargouille_model::LATEST_COMMENTS;
/// Pages read at most for one list (reviews, check runs): 1 000 entries.
const MAX_PAGES: usize = 10;
/// A page of a timeline: the most GitHub gives.
const TIMELINE_PAGE: usize = 100;

/// What identifies a version of a pull request's details: the `ETag`s of the pull request and
/// of its head's check runs and status, and that head. A new review or comment changes the pull
/// request (its update time); CI changes the checks.
#[derive(Debug, Clone, PartialEq, Eq)]
struct PullVersion {
    pull: String,
    head: String,
    runs: String,
    status: String,
}

impl PullVersion {
    fn validator(&self) -> Validator {
        Validator(format!(
            "pull {}\nhead {}\nruns {}\nstatus {}",
            self.pull, self.head, self.runs, self.status
        ))
    }

    fn parse(validator: &Validator) -> Option<Self> {
        let mut fields = HashMap::new();
        for line in validator.0.lines() {
            let (name, value) = line.split_once(' ')?;
            fields.insert(name, value.to_owned());
        }
        Some(Self {
            pull: fields.remove("pull")?,
            head: fields.remove("head")?,
            runs: fields.remove("runs")?,
            status: fields.remove("status")?,
        })
    }
}

/// Description, facts, merge box (while open), reviews, checks and the latest comments of pull
/// request `number` in `repository`. With `cached`, the pull request and its head's checks are
/// asked for conditionally first: three 304s (which cost no quota) are [`Fetched::Unchanged`].
pub(crate) async fn pull_request(
    connector: &GitHubConnector,
    repository: &str,
    number: u64,
    cached: Option<&Validator>,
) -> Result<Fetched<Vec<Section>>> {
    let transport = connector.read.as_ref();
    let base = format!("/repos/{repository}");
    let path = format!("{base}/pulls/{number}");
    let cached = cached.and_then(PullVersion::parse);
    let mut response = transport
        .send(Request::get(path.clone()).etag(cached.as_ref().map(|cached| cached.pull.clone())))
        .await?;
    if let Some(cached) = &cached
        && response.not_modified()
    {
        let commit = format!("{base}/commits/{}", cached.head);
        let (runs, status) = futures::try_join!(
            transport.send(runs_request(&commit).etag(Some(cached.runs.clone()))),
            transport.send(status_request(&commit).etag(Some(cached.status.clone()))),
        )?;
        if runs.not_modified() && status.not_modified() {
            return Ok(Fetched::Unchanged);
        }
        // The checks changed: read the whole again.
        response = transport.send(Request::get(path)).await?;
    }
    let pull: api::Pull = response.json()?;
    let pull_etag = response.etag().map(str::to_owned);
    // Which reviews are the user's; without an account (public data), none.
    let me = match connector.me().await {
        Ok(me) => Some(me),
        Err(Error::Unauthorized(_)) => None,
        Err(error) => return Err(error),
    };
    let open = pull.state == "open" && !pull.merged;
    let owner = repository.split('/').next().unwrap_or_default();
    let (reviews, on_code, settings, comments, rules, events) = futures::try_join!(
        pages::<api::Review, Vec<api::Review>>(
            transport,
            Request::get(format!("{base}/pulls/{number}/reviews")).query("per_page", "100"),
            |page| page,
        ),
        code_comments(transport, &base, number, pull.review_comments),
        get::<api::RepositorySettings>(transport, Request::get(base.clone())),
        comments(transport, &base, number),
        merge_rules(connector, repository, number, open),
        events(transport, &base, number, me.as_deref(), owner),
    )?;
    let commit = format!("{base}/commits/{}", pull.head.sha);
    let (runs, statuses) = futures::try_join!(
        pages_with_etag::<api::CheckRun, api::CheckRuns>(transport, runs_request(&commit), |page| page.check_runs),
        transport.send(status_request(&commit)),
    )?;
    let ((runs, runs_etag), status_etag) = (runs, statuses.etag().map(str::to_owned));
    let statuses: api::CombinedStatus = statuses.json()?;

    let mut sections = vec![
        Section::Description(pull.body.clone()),
        Section::Facts(vec![
            branch_fact("base", &pull.base.name, Branch::Base),
            branch_fact("head", &pull.head.name, Branch::Head),
        ]),
        Section::Changes(ChangeSize {
            added: pull.additions,
            removed: pull.deletions,
            files: pull.changed_files,
        }),
    ];
    sections.extend(stacks::place(connector, repository, &pull));
    let comments = with_reviews(comments, &reviews, &on_code);
    let reviews = reviews_of(&pull, reviews, me.as_deref(), owner);
    let mut checks: Vec<Check> = runs
        .into_iter()
        .map(check)
        .chain(statuses.statuses.into_iter().map(status_check))
        .collect();
    running_jobs(transport, &base, &mut checks).await?;
    if open {
        let merge = mergeability(&pull, &settings, rules.as_ref(), &reviews, &checks);
        sections.push(Section::Merge(merge));
    }
    sections.push(Section::Reviews(reviews.into()));
    sections.push(Section::Checks(checks));
    sections.push(Section::Discussion(Discussion {
        comments,
        total: Some(pull.comments.saturating_add(pull.review_comments)),
    }));
    sections.push(Section::Events(events));
    let validator = match (pull_etag, runs_etag, status_etag) {
        (Some(pull_etag), Some(runs), Some(status)) => Some(
            PullVersion {
                pull: pull_etag,
                head: pull.head.sha.clone(),
                runs,
                status,
            }
            .validator(),
        ),
        _ => None,
    };
    Ok(Fetched::Fresh {
        value: sections,
        validator,
    })
}

/// The first page of a commit's check runs.
fn runs_request(commit: &str) -> Request {
    Request::get(format!("{commit}/check-runs")).query("per_page", "100")
}

/// A commit's combined status.
fn status_request(commit: &str) -> Request {
    Request::get(format!("{commit}/status")).query("per_page", "100")
}

/// The description, the changes that close it, and the latest comments of issue `number` in
/// `repository`. With `cached` (the issue's `ETag`: a comment changes it too), a 304 is
/// [`Fetched::Unchanged`].
pub(crate) async fn issue(
    connector: &GitHubConnector,
    repository: &str,
    number: u64,
    cached: Option<&Validator>,
) -> Result<Fetched<Vec<Section>>> {
    let transport = connector.read.as_ref();
    let base = format!("/repos/{repository}");
    let response = transport
        .send(Request::get(format!("{base}/issues/{number}")).etag(cached.map(|cached| cached.0.clone())))
        .await?;
    if cached.is_some() && response.not_modified() {
        return Ok(Fetched::Unchanged);
    }
    let issue: api::Issue = response.json()?;
    // Which events are the user's; without an account (public data), none.
    let me = match connector.me().await {
        Ok(me) => Some(me),
        Err(Error::Unauthorized(_)) => None,
        Err(error) => return Err(error),
    };
    let owner = repository.split('/').next().unwrap_or_default();
    let (comments, closing, events) = futures::try_join!(
        comments(transport, &base, number),
        closing_changes(connector, repository, number),
        events(transport, &base, number, me.as_deref(), owner),
    )?;
    let mut sections = vec![Section::Description(issue.body)];
    if !closing.is_empty() {
        sections.push(Section::Links(closing));
    }
    sections.push(Section::Discussion(Discussion {
        comments,
        total: Some(issue.comments),
    }));
    sections.push(Section::Events(events));
    Ok(Fetched::Fresh {
        value: sections,
        validator: response.etag().map(|etag| Validator(etag.to_owned())),
    })
}

/// The open pull requests that close issue `number` of `repository` once merged (GraphQL only
/// says it); none when GitHub cannot say (an older Enterprise Server).
async fn closing_changes(connector: &GitHubConnector, repository: &str, number: u64) -> Result<Vec<Link>> {
    const QUERY: &str = "query($owner: String!, $name: String!, $number: Int!) { repository(owner: $owner, name: $name) { issue(number: $number) { closedByPullRequestsReferences(first: 10) { nodes { number repository { nameWithOwner } } } } } }";
    let Some((owner, name)) = repository.split_once('/') else {
        return Ok(Vec::new());
    };
    let answer = connector
        .read
        .send(Request::new(Method::Post, connector.graphql()).json(serde_json::json!({
            "query": QUERY,
            "variables": { "owner": owner, "name": name, "number": number },
        })))
        .await
        .and_then(|response| response.json::<api::Closing>());
    // The issue reads without them: they only add a way to close it.
    let answer = match answer {
        Ok(answer) if answer.errors.is_empty() => answer,
        Ok(_) => {
            tracing::debug!("the changes closing an issue are not read: GitHub refused the query");
            return Ok(Vec::new());
        }
        Err(error) => {
            tracing::debug!("the changes closing an issue are not read: {error}");
            return Ok(Vec::new());
        }
    };
    Ok(answer
        .data
        .and_then(|data| data.repository)
        .and_then(|repository| repository.issue)
        .map_or_default(|issue| issue.closed_by_pull_requests_references.nodes)
        .into_iter()
        .map(|change| Link {
            relation: Relation::ClosedBy,
            key: ItemKey::change(KIND, &connector.host, &change.repository.name_with_owner, change.number),
        })
        .collect())
}

async fn get<T: serde::de::DeserializeOwned>(transport: &dyn Transport, request: Request) -> Result<T> {
    transport.send(request).await?.json()
}

/// Every page of a list, following `Link: rel="next"`, at most [`MAX_PAGES`].
async fn pages<T, P: serde::de::DeserializeOwned>(
    transport: &dyn Transport,
    first: Request,
    entries: impl Fn(P) -> Vec<T>,
) -> Result<Vec<T>> {
    Ok(pages_with_etag(transport, first, entries).await?.0)
}

/// Every page of a list, as [`pages`], and the first page's `ETag` when it is the only page: a
/// change on a later page leaves the first page's `ETag` as it was.
async fn pages_with_etag<T, P: serde::de::DeserializeOwned>(
    transport: &dyn Transport,
    first: Request,
    entries: impl Fn(P) -> Vec<T>,
) -> Result<(Vec<T>, Option<String>)> {
    let mut response = transport.send(first).await?;
    let etag = response
        .next_page()
        .is_none()
        .then(|| response.etag().map(str::to_owned))
        .flatten();
    let mut all = entries(response.json()?);
    for _ in 1..MAX_PAGES {
        let Some(next) = response.next_page() else { break };
        response = transport.send(Request::get(next)).await?;
        all.extend(entries(response.json()?));
    }
    Ok((all, etag))
}

/// The latest [`COMMENTS`] comments. GitHub lists them oldest first: read the last page, and the
/// one before when the last is short.
async fn comments(transport: &dyn Transport, base: &str, number: u64) -> Result<Vec<Comment>> {
    let mut page: Vec<api::Comment> = last_pages(
        transport,
        Request::get(format!("{base}/issues/{number}/comments")).query("per_page", COMMENTS.to_string()),
        COMMENTS,
    )
    .await?;
    let skip = page.len().saturating_sub(COMMENTS);
    page.drain(..skip);
    Ok(page
        .into_iter()
        .map(|comment| Comment {
            id: comment.id.to_string(),
            author: comment
                .user
                .as_ref()
                .map_or_else(String::new, |user| user.login.clone()),
            author_is_bot: comment.user.as_ref().is_some_and(api::User::is_bot),
            avatar: comment.user.and_then(|user| user.avatar_url),
            body: comment.body,
            at: Timestamp::parse(&comment.created_at).unwrap_or(Timestamp(0)),
            review: None,
            on_code: false,
        })
        .collect())
}

/// The comments on the code of pull request `number` (`count` of them, as it says): none asked
/// for when it has none; the newest first, so that what the cap on pages leaves out is the
/// oldest.
async fn code_comments(
    transport: &dyn Transport,
    base: &str,
    number: u64,
    count: u32,
) -> Result<Vec<api::CodeComment>> {
    if count == 0 {
        return Ok(Vec::new());
    }
    pages::<api::CodeComment, Vec<api::CodeComment>>(
        transport,
        Request::get(format!("{base}/pulls/{number}/comments"))
            .query("per_page", "100")
            .query("sort", "created")
            .query("direction", "desc"),
        |page| page,
    )
    .await
}

/// The [`Comment::id`] of the review GitHub numbers `id`: apart from a comment's, which may have
/// the same number.
pub(crate) fn review_id(id: impl std::fmt::Display) -> String {
    format!("review-{id}")
}

/// The conversation of a pull request: its `comments`, and among them, by when they were given,
/// the `reviews` that say something (a body) or hold comments on the code of their own
/// (`on_code`, counted per review), as their reviewer's entries; the latest [`COMMENTS`]. A bare
/// approval says no more than the Reviews section does; a pending review is the reviewer's own
/// draft; a review holding only replies in threads on the code is how GitHub keeps a reply, not
/// something said to the change.
fn with_reviews(comments: Vec<Comment>, reviews: &[api::Review], on_code: &[api::CodeComment]) -> Vec<Comment> {
    // Each review's comments on the code: (all of them, its own: not replies).
    let mut held: HashMap<u64, (u32, u32)> = HashMap::new();
    for comment in on_code {
        if let Some(review) = comment.pull_request_review_id {
            let counts = held.entry(review).or_default();
            counts.0 = counts.0.saturating_add(1);
            if comment.in_reply_to_id.is_none() {
                counts.1 = counts.1.saturating_add(1);
            }
        }
    }
    let mut entries: Vec<Comment> = comments;
    for review in reviews {
        let state = match review.state.as_str() {
            "APPROVED" => ReviewState::Approved,
            "CHANGES_REQUESTED" => ReviewState::ChangesRequested,
            "COMMENTED" => ReviewState::Commented,
            "DISMISSED" => ReviewState::Dismissed,
            _ => continue,
        };
        let (all, own) = held.get(&review.id).copied().unwrap_or_default();
        let body = review.body.clone().unwrap_or_default();
        if body.trim().is_empty() && own == 0 {
            continue;
        }
        entries.push(Comment {
            id: review_id(review.id),
            author: review
                .user
                .as_ref()
                .map_or_else(|| "ghost".to_owned(), |user| user.login.clone()),
            author_is_bot: review.user.as_ref().is_some_and(api::User::is_bot),
            avatar: review.user.as_ref().and_then(|user| user.avatar_url.clone()),
            body,
            at: review
                .submitted_at
                .as_deref()
                .and_then(Timestamp::parse)
                .unwrap_or(Timestamp(0)),
            review: Some(CommentReview { state, on_code: all }),
            on_code: false,
        });
    }
    // Stable: comments said in the same second keep GitHub's order.
    entries.sort_by_key(|entry| entry.at);
    let skip = entries.len().saturating_sub(COMMENTS);
    entries.drain(..skip);
    entries
}

/// The latest events of issue or pull request `number`, oldest first, from its timeline (its end:
/// the last two pages); the user's (`me`) said so, a team of `owner` asked theirs when known.
async fn events(
    transport: &dyn Transport,
    base: &str,
    number: u64,
    me: Option<&Me>,
    owner: &str,
) -> Result<Vec<SourceEvent>> {
    let timeline: Vec<api::TimelineEvent> = last_pages(
        transport,
        Request::get(format!("{base}/issues/{number}/timeline")).query("per_page", TIMELINE_PAGE.to_string()),
        TIMELINE_PAGE,
    )
    .await?;
    Ok(gargouille_model::latest_events(timeline_events(timeline, me, owner)))
}

/// What `timeline` tells, in its order: comments left out (the discussion's), and reviews only
/// commenting with them; commits one after the other are one push.
fn timeline_events(timeline: Vec<api::TimelineEvent>, me: Option<&Me>, owner: &str) -> Vec<SourceEvent> {
    let is_me = |login: &str| me.is_some_and(|me| me.is(login));
    let mut events: Vec<SourceEvent> = Vec::new();
    for entry in timeline {
        if entry.event == "committed" {
            push_commit(&mut events, entry);
            continue;
        }
        let Some((actor, when, what)) = timeline_event(entry, me, owner) else {
            continue;
        };
        let Some(at) = when.as_deref().and_then(Timestamp::parse) else {
            continue;
        };
        events.push(SourceEvent {
            by_me: !actor.is_empty() && is_me(&actor),
            actor,
            at,
            what,
        });
    }
    events
}

/// A commit of the timeline: one more of the push just before it by the same author, or a push
/// of its own.
fn push_commit(events: &mut Vec<SourceEvent>, entry: api::TimelineEvent) {
    let at = [entry.committer.as_ref(), entry.author.as_ref()]
        .into_iter()
        .flatten()
        .find_map(|person| person.date.as_deref().and_then(Timestamp::parse));
    let name = entry.author.map_or_else(String::new, |author| author.name);
    if let Some(last) = events.last_mut()
        && let Happened::Pushed { commits } = &mut last.what
        && last.actor == name
    {
        *commits = commits.saturating_add(1);
        if let Some(at) = at {
            last.at = at;
        }
        return;
    }
    if let Some(at) = at {
        events.push(SourceEvent {
            actor: name,
            by_me: false,
            at,
            what: Happened::Pushed { commits: 1 },
        });
    }
}

/// Who did what `entry` tells, when (as GitHub writes it), and what; `None` for what is not an
/// event of ours (a comment, a review only commenting, a subscription).
fn timeline_event(
    entry: api::TimelineEvent,
    me: Option<&Me>,
    owner: &str,
) -> Option<(String, Option<String>, Happened)> {
    let is_me = |login: &str| me.is_some_and(|me| me.is(login));
    let login = |user: Option<api::User>| user.map_or_else(String::new, |user| user.login);
    let what = match entry.event.as_str() {
        "reviewed" => {
            let verdict = match entry.state.as_deref() {
                Some("approved") => ReviewState::Approved,
                Some("changes_requested") => ReviewState::ChangesRequested,
                Some("dismissed") => ReviewState::Dismissed,
                _ => return None,
            };
            return Some((login(entry.user), entry.submitted_at, Happened::Reviewed { verdict }));
        }
        kind @ ("review_requested" | "review_request_removed") => {
            let (reviewer, of_me) = match (entry.requested_reviewer, entry.requested_team) {
                (Some(user), _) => (user.login.clone(), is_me(&user.login)),
                (None, Some(team)) => (
                    format!("@{}", team.slug),
                    // What happened says only what is known: a team of theirs, not one that may be.
                    me.is_some_and(|me| me.in_team(owner, &team.slug)),
                ),
                (None, None) => return None,
            };
            if kind == "review_requested" {
                Happened::ReviewRequested { reviewer, of_me }
            } else {
                Happened::ReviewRequestRemoved { reviewer, of_me }
            }
        }
        kind @ ("labeled" | "unlabeled") => {
            let label = entry.label?.name;
            if kind == "labeled" {
                Happened::Labelled { label }
            } else {
                Happened::Unlabelled { label }
            }
        }
        kind @ ("assigned" | "unassigned") => {
            let assignee = entry.assignee?.login;
            let to_me = is_me(&assignee);
            if kind == "assigned" {
                Happened::Assigned { assignee, to_me }
            } else {
                Happened::Unassigned { assignee, to_me }
            }
        }
        "renamed" => {
            let rename = entry.rename?;
            Happened::Renamed {
                from: rename.from,
                to: rename.to,
            }
        }
        "head_ref_force_pushed" => Happened::ForcePushed,
        "closed" => Happened::Closed,
        "reopened" => Happened::Reopened,
        "merged" => Happened::Merged,
        "ready_for_review" => Happened::MarkedReady,
        "convert_to_draft" => Happened::MarkedDraft,
        _ => return None,
    };
    Some((login(entry.actor), entry.created_at, what))
}

fn fact(label: &str, value: &str) -> Fact {
    Fact {
        label: label.to_owned(),
        value: value.to_owned(),
        branch: None,
    }
}

/// A fact naming `branch` of the change, labelled as the forge words it.
fn branch_fact(label: &str, value: &str, branch: Branch) -> Fact {
    Fact {
        branch: Some(branch),
        ..fact(label, value)
    }
}

/// What GitHub says of pull request `number`'s merge box that REST does not: the base branch's
/// rules (as anyone who can read the repository sees them), the review decision, whether the
/// viewer may bypass the rules, the merge queue, the viewer's default method and the proposed
/// messages. `None` when it is closed, or when GitHub cannot say (a token that may not ask, an
/// older Enterprise Server): the merge box is then REST's alone.
async fn merge_rules(
    connector: &GitHubConnector,
    repository: &str,
    number: u64,
    open: bool,
) -> Result<Option<api::MergeRepository>> {
    const QUERY: &str = "query($owner: String!, $name: String!, $number: Int!) { repository(owner: $owner, name: $name) { viewerDefaultMergeMethod pullRequest(number: $number) { mergeStateStatus reviewDecision isInMergeQueue isMergeQueueEnabled viewerCanMergeAsAdmin squashHeadline: viewerMergeHeadlineText(mergeType: SQUASH) squashBody: viewerMergeBodyText(mergeType: SQUASH) mergeHeadline: viewerMergeHeadlineText(mergeType: MERGE) mergeBody: viewerMergeBodyText(mergeType: MERGE) reviewThreads(first: 100) { nodes { isResolved } } commits(last: 100) { totalCount nodes { commit { signature { isValid } } } } baseRef { refUpdateRule { requiredApprovingReviewCount requiredStatusCheckContexts requiresConversationResolution requiresSignatures } } } } }";
    let Some((owner, name)) = repository.split_once('/').filter(|_| open) else {
        return Ok(None);
    };
    let answer = connector
        .read
        .send(Request::new(Method::Post, connector.graphql()).json(serde_json::json!({
            "query": QUERY,
            "variables": { "owner": owner, "name": name, "number": number },
        })))
        .await;
    let answer = match answer {
        // Without quota or network nothing else reads either: say so.
        Err(error @ (Error::RateLimited { .. } | Error::Unreachable(_))) => return Err(error),
        answer => answer.and_then(|response| response.json::<api::MergeAnswer>()),
    };
    match answer {
        Ok(answer) if answer.errors.is_empty() => Ok(answer.data.and_then(|data| data.repository)),
        Ok(_) => {
            tracing::debug!("the merge box's rules are not read: GitHub refused the query");
            Ok(None)
        }
        Err(error) => {
            tracing::debug!("the merge box's rules are not read: {error}");
            Ok(None)
        }
    }
}

/// GitHub's merge box: REST's state, and with `rules` (GraphQL's answer) the rules it breaks
/// and why, whether the viewer may bypass them, the merge queue, the viewer's default method
/// first and the proposed messages.
fn mergeability(
    pull: &api::Pull,
    settings: &api::RepositorySettings,
    rules: Option<&api::MergeRepository>,
    reviews: &[Review],
    checks: &[Check],
) -> Mergeability {
    let graphql = rules.and_then(|rules| rules.pull_request.as_ref());
    let state = pull
        .mergeable_state
        .clone()
        .filter(|state| state != "unknown")
        .or_else(|| graphql.and_then(|pull| pull.merge_state_status.as_deref().map(str::to_ascii_lowercase)));
    let requirements = graphql.map_or_else(Vec::new, |graphql| {
        requirements(pull, state.as_deref(), graphql, reviews, checks)
    });
    let status = match state.as_deref() {
        _ if pull.draft => MergeStatus::Draft,
        Some("clean" | "has_hooks") => MergeStatus::Clean,
        Some("unstable") => MergeStatus::Unstable,
        Some("behind") => MergeStatus::Behind,
        Some("dirty") => MergeStatus::Conflicts,
        Some("blocked") => MergeStatus::Blocked(blocked_reason(&requirements)),
        _ => MergeStatus::Checking,
    };
    let mut methods: Vec<MergeMethod> = [
        (settings.allow_merge_commit, MergeMethod::Merge),
        (settings.allow_squash_merge, MergeMethod::Squash),
        (settings.allow_rebase_merge, MergeMethod::Rebase),
    ]
    .into_iter()
    .filter_map(|(allowed, method)| allowed.then_some(method))
    .collect();
    let default = rules
        .and_then(|rules| rules.viewer_default_merge_method.as_deref())
        .and_then(method_of);
    if let Some(at) = default.and_then(|default| methods.iter().position(|&method| method == default)) {
        let default = methods.remove(at);
        methods.insert(0, default);
    }
    let messages = graphql.map_or_else(Vec::new, |graphql| {
        [
            (MergeMethod::Squash, &graphql.squash_headline, &graphql.squash_body),
            (MergeMethod::Merge, &graphql.merge_headline, &graphql.merge_body),
        ]
        .into_iter()
        .filter(|(method, _, _)| methods.contains(method))
        .filter_map(|(method, title, body)| {
            let title = title.as_deref().filter(|title| !title.trim().is_empty())?;
            let message = match body.as_deref().map(str::trim).filter(|body| !body.is_empty()) {
                Some(body) => format!("{title}\n\n{body}"),
                None => title.to_owned(),
            };
            Some(MergeMessage { method, message })
        })
        .collect()
    });
    Mergeability {
        can_merge: matches!(status, MergeStatus::Clean | MergeStatus::Unstable),
        can_bypass: graphql.is_some_and(|graphql| graphql.viewer_can_merge_as_admin)
            && matches!(status, MergeStatus::Blocked(_)),
        can_update_branch: status == MergeStatus::Behind,
        status,
        methods,
        head_sha: pull.head.sha.clone(),
        auto_merge: pull.auto_merge.is_some(),
        queue: graphql
            .filter(|graphql| graphql.is_merge_queue_enabled)
            .map(|graphql| graphql.is_in_merge_queue),
        auto_merge_allowed: settings.allow_auto_merge,
        requirements,
        messages,
        delete_branch: None,
        can_push: pull
            .base
            .repo
            .as_ref()
            .and_then(|repo| repo.permissions.as_ref())
            .map(|permissions| permissions.push),
    }
}

/// A method as GraphQL names it.
fn method_of(name: &str) -> Option<MergeMethod> {
    match name {
        "MERGE" => Some(MergeMethod::Merge),
        "SQUASH" => Some(MergeMethod::Squash),
        "REBASE" => Some(MergeMethod::Rebase),
        _ => None,
    }
}

/// The base branch's rules and where the pull request stands on each: approvals, changes asked
/// for, the required checks by name, conversations, signed commits, conflicts (`merge_state`:
/// REST's, else GraphQL's; none said of a draft).
fn requirements(
    pull: &api::Pull,
    merge_state: Option<&str>,
    graphql: &api::MergePull,
    reviews: &[Review],
    checks: &[Check],
) -> Vec<MergeRequirement> {
    let rule = graphql.base_ref.as_ref().and_then(|base| base.ref_update_rule.as_ref());
    let decision = graphql.review_decision.as_deref();
    let state = |met: bool| if met { RuleState::Met } else { RuleState::Unmet };
    let mut requirements = Vec::new();
    let approved = reviews
        .iter()
        .filter(|review| review.state == ReviewState::Approved)
        .count();
    let have = u32::try_from(approved).unwrap_or(u32::MAX);
    let need = rule.and_then(|rule| rule.required_approving_review_count).unwrap_or(0);
    if need > 0 || decision.is_some() {
        // GitHub's decision counts the approvals that count (code owners, the latest commit).
        let met = match decision {
            Some("REVIEW_REQUIRED") => false,
            Some("APPROVED") => true,
            _ => have >= need,
        };
        requirements.push(MergeRequirement::new(MergeRule::Approvals { have, need }, state(met)));
    }
    let asking: Vec<String> = reviews
        .iter()
        .filter(|review| review.state == ReviewState::ChangesRequested)
        .map(|review| review.reviewer.clone())
        .collect();
    // GitHub may count a request for changes the reviews read do not show: unmet all the same.
    if !asking.is_empty() || decision == Some("CHANGES_REQUESTED") {
        requirements.push(MergeRequirement::new(
            MergeRule::NoChangesRequested { by: asking },
            RuleState::Unmet,
        ));
    }
    if let Some(required) = rule
        .map(|rule| &rule.required_status_check_contexts)
        .filter(|names| !names.is_empty())
    {
        let (mut failed, mut pending) = (Vec::new(), Vec::new());
        for name in required {
            let check = checks.iter().find(|check| &check.name == name);
            match check {
                Some(check) if check.status != CheckStatus::Completed => pending.push(name.clone()),
                None => pending.push(name.clone()),
                Some(check) => {
                    let passed = matches!(
                        check.conclusion,
                        Some(CheckConclusion::Success | CheckConclusion::Neutral | CheckConclusion::Skipped)
                    );
                    if !passed {
                        failed.push(name.clone());
                    }
                }
            }
        }
        let state = match (failed.is_empty(), pending.is_empty()) {
            (false, _) => RuleState::Unmet,
            (true, false) => RuleState::Pending,
            (true, true) => RuleState::Met,
        };
        let total = u32::try_from(required.len()).unwrap_or(u32::MAX);
        requirements.push(MergeRequirement::new(
            MergeRule::RequiredChecks { total, failed, pending },
            state,
        ));
    }
    if rule.is_some_and(|rule| rule.requires_conversation_resolution)
        && let Some(threads) = &graphql.review_threads
    {
        let unresolved = threads.nodes.iter().filter(|thread| !thread.is_resolved).count();
        let unresolved = u32::try_from(unresolved).unwrap_or(u32::MAX);
        requirements.push(MergeRequirement::new(
            MergeRule::ResolvedConversations { unresolved },
            state(unresolved == 0),
        ));
    }
    // Every commit must be signed. The latest 100 are read: one unsigned among them is unmet;
    // all signed is met only when they are all the pull request has, otherwise not said.
    if rule.is_some_and(|rule| rule.requires_signatures)
        && let Some(commits) = graphql.commits.as_ref().filter(|commits| !commits.nodes.is_empty())
    {
        let unsigned = commits.nodes.iter().any(|node| {
            !node
                .commit
                .signature
                .as_ref()
                .is_some_and(|signature| signature.is_valid)
        });
        let all_read = commits.total_count.is_none_or(|total| total <= commits.nodes.len());
        if unsigned || all_read {
            requirements.push(MergeRequirement::new(MergeRule::SignedCommits, state(!unsigned)));
        }
    }
    let base = pull.base.name.clone();
    match merge_state {
        // GitHub does not say whether a draft has conflicts.
        _ if pull.draft => {}
        Some("draft" | "unknown") | None => {}
        Some("dirty") => requirements.push(MergeRequirement::new(MergeRule::NoConflicts { base }, RuleState::Unmet)),
        Some("behind") => requirements.push(MergeRequirement::new(MergeRule::UpToDate { base }, RuleState::Unmet)),
        Some(_) => requirements.push(MergeRequirement::new(MergeRule::NoConflicts { base }, RuleState::Met)),
    }
    requirements
}

/// Why a merge is blocked, from the rules it breaks (changes asked for first: they need work);
/// GitHub's own words when it says no more.
fn blocked_reason(requirements: &[MergeRequirement]) -> String {
    let mut reasons: Vec<String> = Vec::new();
    let unmet = |wanted: fn(&MergeRule) -> bool| {
        requirements
            .iter()
            .filter(move |requirement| requirement.state != RuleState::Met && wanted(&requirement.rule))
    };
    for requirement in unmet(|rule| matches!(rule, MergeRule::NoChangesRequested { .. })) {
        if let MergeRule::NoChangesRequested { by } = &requirement.rule {
            reasons.push(match by.as_slice() {
                [] => "changes were requested".to_owned(),
                [one] => format!("{one} asked for changes"),
                many => format!("{} asked for changes", many.join(", ")),
            });
        }
    }
    for requirement in unmet(|rule| !matches!(rule, MergeRule::NoChangesRequested { .. })) {
        reasons.push(match &requirement.rule {
            MergeRule::Approvals { have, need } if need > have => match need - have {
                1 => "1 more approval needed".to_owned(),
                more => format!("{more} more approvals needed"),
            },
            MergeRule::Approvals { .. } => "a review is required".to_owned(),
            MergeRule::RequiredChecks { failed, .. } if !failed.is_empty() => match failed.as_slice() {
                [one] => format!("the required check {one} failed"),
                many => format!("{} required checks failed", many.len()),
            },
            MergeRule::ResolvedConversations { unresolved: 1 } => "1 conversation not resolved".to_owned(),
            MergeRule::ResolvedConversations { unresolved } => format!("{unresolved} conversations not resolved"),
            MergeRule::SignedCommits => "commits must be signed".to_owned(),
            _ => continue,
        });
    }
    if reasons.is_empty() {
        // Running required checks block too, but only until they pass.
        if unmet(|rule| matches!(rule, MergeRule::RequiredChecks { .. }))
            .next()
            .is_some()
        {
            return "required checks are not done".to_owned();
        }
        return "required reviews or checks are missing".to_owned();
    }
    reasons.join("; ")
}

/// Each reviewer's latest review, then who is still asked (users, then teams of `owner` as
/// `@team`). With `me`, the user's are marked: their reviews, a request to them, a request to a
/// team they may be in that they did not review for yet. A review given on an earlier head
/// commit, or asked again since, is out of date.
fn reviews_of(pull: &api::Pull, reviews: Vec<api::Review>, me: Option<&Me>, owner: &str) -> Vec<Review> {
    let is_me = |login: &str| me.is_some_and(|me| me.is(login));
    let mut latest: Vec<Review> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    for review in reviews {
        let Some(user) = review.user else { continue };
        let state = match review.state.as_str() {
            "APPROVED" => ReviewState::Approved,
            "CHANGES_REQUESTED" => ReviewState::ChangesRequested,
            "DISMISSED" => ReviewState::Dismissed,
            "COMMENTED" => ReviewState::Commented,
            _ => continue,
        };
        let review = Review {
            mine: is_me(&user.login),
            outdated: review.commit_id.is_some_and(|commit| commit != pull.head.sha),
            reviewer: user.login.clone(),
            state,
            body: review.body.filter(|body| !body.is_empty()),
            at: review.submitted_at.as_deref().and_then(Timestamp::parse),
            avatar: user.avatar_url.clone(),
        };
        match index.get(&user.login) {
            // A comment after an approval does not withdraw it.
            Some(&at) if state == ReviewState::Commented && latest[at].state != ReviewState::Commented => {}
            Some(&at) => latest[at] = review,
            None => {
                index.insert(user.login, latest.len());
                latest.push(review);
            }
        }
    }
    for user in &pull.requested_reviewers {
        ask(
            &mut latest,
            &index,
            (user.login.clone(), user.avatar_url.clone()),
            is_me(&user.login),
        );
    }
    // Reviewed already, on the head and standing (not asked again, dismissed or pushed past): the
    // user did their part for any team of theirs. On their own change, a team of theirs is not
    // asking them.
    let reviewed = latest.iter().any(|review| {
        review.mine && !review.outdated && !matches!(review.state, ReviewState::Requested | ReviewState::Dismissed)
    });
    let author = pull.user.as_ref().is_some_and(|user| is_me(&user.login));
    for team in &pull.requested_teams {
        let mine = !reviewed && !author && me.is_some_and(|me| me.may_be_in(owner, &team.slug));
        ask(&mut latest, &index, (format!("@{}", team.slug), None), mine);
    }
    latest
}

/// `reviewer` (with their picture) is asked: the request replaces their earlier review, which it
/// makes out of date.
fn ask(latest: &mut Vec<Review>, index: &HashMap<String, usize>, reviewer: (String, Option<String>), mine: bool) {
    let (reviewer, avatar) = reviewer;
    let review = Review {
        outdated: index.contains_key(&reviewer),
        reviewer,
        state: ReviewState::Requested,
        body: None,
        at: None,
        mine,
        avatar,
    };
    match index.get(&review.reviewer) {
        Some(&at) => latest[at] = review,
        None => latest.push(review),
    }
}

/// A commit status, as a check.
fn status_check(status: api::Status) -> Check {
    let (state, conclusion) = match status.state.as_str() {
        "success" => (CheckStatus::Completed, Some(CheckConclusion::Success)),
        "pending" => (CheckStatus::InProgress, None),
        _ => (CheckStatus::Completed, Some(CheckConclusion::Failure)),
    };
    Check {
        name: status.context,
        status: state,
        conclusion,
        url: status.target_url,
        run_id: None,
        job_id: None,
        started_at: status.created_at.as_deref().and_then(Timestamp::parse),
        completed_at: (state == CheckStatus::Completed)
            .then(|| status.updated_at.as_deref().and_then(Timestamp::parse))
            .flatten(),
        steps: Vec::new(),
    }
}

/// `checks` that are Actions jobs of a run still running (one of its jobs is not completed),
/// from the repository at `base`, as their jobs are: each such run's jobs read once
/// (`actions/runs/{id}/jobs`, every page), each job of it taking the job's whole state
/// ([`take_job`]: where it stands, when, its steps), as the live read takes it ([`live_checks`]):
/// a whole read never drops the steps it showed (#907), nor brings back a check run's state
/// lagging behind its job. The steps are not worth the details: a run whose jobs cannot be read
/// (a fine-grained token without the Actions permission, an Actions API answering 502) leaves
/// its checks as the check runs say, without steps, logged; only a spent quota fails the read
/// (the background reads pause for it).
async fn running_jobs(transport: &dyn Transport, base: &str, checks: &mut [Check]) -> Result<()> {
    let mut running: Vec<&str> = checks
        .iter()
        .filter(|check| check.status != CheckStatus::Completed && check.job_id.is_some())
        .filter_map(|check| check.run_id.as_deref())
        .filter(|run| gargouille_source::is_number(run))
        .collect();
    running.sort_unstable();
    running.dedup();
    let reads = futures::future::join_all(running.iter().map(|run| {
        pages::<api::Job, api::Jobs>(
            transport,
            Request::get(format!("{base}/actions/runs/{run}/jobs")).query("per_page", "100"),
            |page| page.jobs,
        )
    }))
    .await;
    let mut jobs: HashMap<String, api::Job> = HashMap::new();
    for (run, read) in running.iter().zip(reads) {
        match read {
            Ok(read) => jobs.extend(read.into_iter().map(|job| (job.id.to_string(), job))),
            Err(error @ Error::RateLimited { .. }) => return Err(error),
            Err(error) => tracing::warn!(run, "cannot read a run's jobs, its checks without steps: {error}"),
        }
    }
    for check in checks {
        if let Some(job) = check.job_id.as_ref().and_then(|job| jobs.remove(job)) {
            take_job(check, job);
        }
    }
    Ok(())
}

/// `check` as its Actions job `job` is: where it stands, when it started and ended, its steps.
fn take_job(check: &mut Check, job: api::Job) {
    check.status = check_status(&job.status);
    check.conclusion = job.conclusion.as_deref().map(conclusion_of);
    check.started_at = job
        .started_at
        .as_deref()
        .and_then(Timestamp::parse)
        .or(check.started_at);
    check.completed_at = job.completed_at.as_deref().and_then(Timestamp::parse);
    check.steps = job
        .steps
        .into_iter()
        .map(|step| CheckStep {
            name: step.name,
            status: check_status(&step.status),
            conclusion: step.conclusion.as_deref().map(conclusion_of),
        })
        .collect();
}

/// What `check` is, in short: a job's `ETag` stands for the check it was read as, and a 304 keeps
/// the check given only when it is that one. Kept in memory with the validator, never stored.
fn stamp(check: &Check) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::hash::DefaultHasher::new();
    serde_json::to_string(check).unwrap_or_default().hash(&mut hasher);
    hasher.finish()
}

/// The running Actions jobs among `checks` of `repository` read again, each conditionally on
/// its `ETag` in `cached` (`<job> <etag> <stamp>` lines), only while the check given is the one
/// that `ETag` was answered for (its [`stamp`]): another read may have stored it otherwise since
/// (the whole details), and a 304 then would keep that. Where each stands and its steps
/// ([`take_job`]); the other checks as they were. All unchanged (304s, which cost no quota) is
/// [`Fetched::Unchanged`].
pub(crate) async fn live_checks(
    transport: &dyn Transport,
    repository: &str,
    checks: &[Check],
    cached: Option<&Validator>,
) -> Result<Fetched<Vec<Check>>> {
    let etags: HashMap<&str, (&str, &str)> = cached.map_or_else(HashMap::new, |cached| {
        cached
            .0
            .lines()
            .filter_map(|line| {
                let mut fields = line.splitn(3, ' ');
                Some((fields.next()?, (fields.next()?, fields.next()?)))
            })
            .collect()
    });
    let running: Vec<(usize, &str, String)> = checks
        .iter()
        .enumerate()
        .filter(|(_, check)| check.status != CheckStatus::Completed)
        .filter_map(|(at, check)| check.job_id.as_deref().map(|job| (at, job, stamp(check).to_string())))
        .filter(|(_, job, _)| gargouille_source::is_number(job))
        .collect();
    // The ETag of each job whose check is the one it was answered for.
    let valid = |job: &str, stamp: &str| {
        etags
            .get(job)
            .filter(|(_, stamped)| *stamped == stamp)
            .map(|(etag, _)| (*etag).to_owned())
    };
    let answers = futures::future::try_join_all(running.iter().map(|(_, job, stamp)| {
        let request = Request::get(format!("/repos/{repository}/actions/jobs/{job}")).etag(valid(job, stamp));
        transport.send(request)
    }))
    .await?;
    let mut checks = checks.to_vec();
    let mut validator = Vec::new();
    let mut changed = false;
    for ((at, job, stamped), response) in running.into_iter().zip(answers) {
        if response.not_modified() {
            if let Some(etag) = valid(job, &stamped) {
                validator.push(format!("{job} {etag} {stamped}"));
            }
            continue;
        }
        let etag = response.etag().map(str::to_owned);
        let read: api::Job = response.json()?;
        let check = &mut checks[at];
        take_job(check, read);
        if let Some(etag) = etag {
            validator.push(format!("{job} {etag} {}", stamp(check)));
        }
        changed = true;
    }
    if !changed {
        return Ok(Fetched::Unchanged);
    }
    Ok(Fetched::Fresh {
        value: checks,
        validator: (!validator.is_empty()).then(|| Validator(validator.join("\n"))),
    })
}

/// A check run's or a job's status.
fn check_status(status: &str) -> CheckStatus {
    match status {
        "completed" => CheckStatus::Completed,
        "in_progress" => CheckStatus::InProgress,
        _ => CheckStatus::Queued,
    }
}

/// A check run's or a job's conclusion.
fn conclusion_of(conclusion: &str) -> CheckConclusion {
    match conclusion {
        "success" => CheckConclusion::Success,
        "skipped" => CheckConclusion::Skipped,
        "cancelled" => CheckConclusion::Cancelled,
        "neutral" => CheckConclusion::Neutral,
        "timed_out" => CheckConclusion::TimedOut,
        _ => CheckConclusion::Failure,
    }
}

fn check(run: api::CheckRun) -> Check {
    let status = check_status(&run.status);
    let conclusion = run.conclusion.as_deref().map(conclusion_of);
    // An Actions job links to …/actions/runs/<run>/job/<job>.
    let ids = run.html_url.as_deref().and_then(|url| {
        let (_, rest) = url.split_once("/actions/runs/")?;
        let mut parts = rest.split('/');
        let run = parts.next()?.to_owned();
        let job = (parts.next() == Some("job"))
            .then(|| parts.next())
            .flatten()
            .map(str::to_owned);
        Some((run, job))
    });
    Check {
        name: run.name,
        status,
        conclusion,
        url: run.html_url,
        run_id: ids.as_ref().map(|(run, _)| run.clone()),
        job_id: ids.and_then(|(_, job)| job),
        started_at: run.started_at.as_deref().and_then(Timestamp::parse),
        completed_at: run.completed_at.as_deref().and_then(Timestamp::parse),
        steps: Vec::new(),
    }
}
