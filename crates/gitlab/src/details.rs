//! A merge request's or an issue's details, as sections.

use gargouille_model::{
    ApprovalRule, ApprovalRuleKind, Branch, Check, CheckConclusion, CheckStatus, CheckStep, Comment, Discussion, Fact,
    Happened, ItemKey, Link, MergeMethod, MergeRequirement, MergeRule, MergeStatus, Mergeability, Relation, Review,
    ReviewState, Reviews, RuleState, Section, SourceEvent, Timestamp,
};
use gargouille_source::http::{Request, Response, Transport, last_pages};
use gargouille_source::{Error, Fetched, Result, Validator};

use crate::{KIND, api, project_id};

/// The latest comments kept: the rows count them from the source's total.
const COMMENTS: usize = gargouille_model::LATEST_COMMENTS;
/// Pages of a pipeline's jobs read at most: 1 000 jobs.
const JOB_PAGES: usize = 10;
/// A page of resource events: the most GitLab gives.
const EVENTS_PAGE: usize = 100;

/// What identifies a version of a merge request's or an issue's details: the `ETag`s of the item
/// and of the first page of its notes, weak, kept as received. A change to the item (its title, its
/// state, its head pipeline) changes the first; a comment, a push, a review asked, an approval
/// (GitLab writes "approved this merge request" as a system note) change the second.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ItemVersion {
    item: String,
    notes: String,
}

impl ItemVersion {
    fn validator(&self) -> Validator {
        Validator(format!("{}\n{}", self.item, self.notes))
    }

    /// Exactly two `ETag`s, one per line: anything else is no version of this shape.
    fn parse(validator: &Validator) -> Option<Self> {
        let (item, notes) = validator.0.split_once('\n')?;
        (is_etag(item) && is_etag(notes)).then(|| Self {
            item: item.to_owned(),
            notes: notes.to_owned(),
        })
    }

    /// The version `item` and `notes` answered; `None` when either has no `ETag` to send back.
    fn of(item: &Response, notes: &Response) -> Option<Validator> {
        let version = Self {
            item: item.etag().filter(|etag| is_etag(etag))?.to_owned(),
            notes: notes.etag().filter(|etag| is_etag(etag))?.to_owned(),
        };
        Some(version.validator())
    }
}

/// Whether `etag` may be sent back in an `If-None-Match` header: not empty, no line break (a
/// header holding one fails the request, which would keep failing on the stored validator).
fn is_etag(etag: &str) -> bool {
    !etag.is_empty() && !etag.contains(['\r', '\n'])
}

/// What a conditional start of a read of the item at `base` already got: the item's body, or
/// its notes', to reuse; what it did not get is read with the rest.
pub(crate) struct Start {
    item: Option<Response>,
    notes: Option<Response>,
}

/// Asks for the merge request or issue at `base` conditionally on `cached` (see
/// [`ItemVersion`]): `If-None-Match` on the item, and on a 304 on its notes' first page; two 304s
/// are `None`, unchanged. A 304 costs quota as a 200 does. Without a validator of this shape,
/// nothing is asked: the whole is read.
pub(crate) async fn start(transport: &dyn Transport, base: &str, cached: Option<&Validator>) -> Result<Option<Start>> {
    let Some(cached) = cached.and_then(ItemVersion::parse) else {
        return Ok(Some(Start {
            item: None,
            notes: None,
        }));
    };
    let item = transport
        .send(Request::get(base.to_owned()).etag(Some(cached.item)))
        .await?;
    if !item.not_modified() {
        return Ok(Some(Start {
            item: Some(item),
            notes: None,
        }));
    }
    let notes = transport.send(notes_request(base).etag(Some(cached.notes))).await?;
    if notes.not_modified() {
        return Ok(None);
    }
    // The item is read again, whole: its 304 has no body.
    Ok(Some(Start {
        item: None,
        notes: Some(notes),
    }))
}

/// `already`, or `request` sent when there is none.
async fn reuse(transport: &dyn Transport, already: Option<Response>, request: Request) -> Result<Response> {
    match already {
        Some(response) => Ok(response),
        None => transport.send(request).await,
    }
}

/// The path of merge request `iid` in `project`.
pub(crate) fn merge_request_path(project: &str, iid: u64) -> String {
    format!("/projects/{}/merge_requests/{iid}", project_id(project))
}

/// The path of issue `iid` in `project`.
pub(crate) fn issue_path(project: &str, iid: u64) -> String {
    format!("/projects/{}/issues/{iid}", project_id(project))
}

/// Description, facts, merge box (while open), reviewers and the approval rules needing approvals,
/// the head pipeline and the latest comments of merge request `iid` in `project`, with their
/// version ([`ItemVersion`]), reusing what `start` already read. With `me` (the user's username),
/// the user's reviews are marked: theirs, or asked of them as a reviewer or an approver. With
/// `write` (a write token apart from the read one), whether the user may run its pipelines is that
/// token's account's, read with it.
pub(crate) async fn merge_request(
    transport: &dyn Transport,
    write: Option<&dyn Transport>,
    project: &str,
    iid: u64,
    me: Option<&str>,
    start: Start,
) -> Result<(Vec<Section>, Option<Validator>)> {
    let base = merge_request_path(project, iid);
    let project = format!("/projects/{}", project_id(project));
    let (request, reviewers, rules, settings, notes, resource) = futures::try_join!(
        reuse(transport, start.item, Request::get(base.clone())),
        get::<Vec<api::Reviewer>>(transport, Request::get(format!("{base}/reviewers"))),
        approval_rules(transport, &base),
        get::<api::ProjectSettings>(transport, Request::get(project.clone())),
        reuse(transport, start.notes, notes_request(&base)),
        resource_events(transport, &base, me),
    )?;
    let version = ItemVersion::of(&request, &notes);
    let mut request: api::MergeRequest = request.json()?;
    let notes: Vec<api::Note> = notes.json()?;
    let events = events(&notes, resource, me);

    let mut facts = vec![
        branch_fact("target", &request.target_branch, Branch::Base),
        branch_fact("source", &request.source_branch, Branch::Head),
    ];
    if !request.changes_count.is_empty() {
        // A count of files ("1000+" past that), not of lines.
        facts.push(fact("files", &request.changes_count));
    }
    let mut sections = vec![Section::Description(request.description.clone()), Section::Facts(facts)];
    let by_me = request
        .author
        .as_ref()
        .is_some_and(|author| me.is_some_and(|me| me.eq_ignore_ascii_case(&author.username)));
    let shown_reviews = reviews(reviewers, rules, &notes, me, by_me);
    let mut checks: Vec<Check> = request.head_pipeline.take().into_iter().map(pipeline).collect();
    // The merge box and the running pipeline's steps (#907), together.
    let (merge, ()) = futures::try_join!(
        async {
            if request.state != "opened" {
                return Ok(None);
            }
            let (approvals, in_train, can_push) = futures::try_join!(
                approvals(transport, &base, &request),
                in_train(transport, &project, iid, &settings),
                async { Ok(can_push(transport, write, &project, &settings, &request).await) },
            )?;
            Ok(Some(mergeability(
                &request,
                &settings,
                approvals.as_ref(),
                in_train,
                &shown_reviews.reviewers,
                can_push,
            )))
        },
        running_steps(transport, &project, &mut checks),
    )?;
    if let Some(merge) = merge {
        sections.push(Section::Merge(merge));
    }
    sections.push(Section::Reviews(shown_reviews));
    sections.push(Section::Checks(checks));
    sections.push(Section::Discussion(Discussion {
        comments: comments(notes),
        total: Some(request.user_notes_count),
    }));
    sections.push(Section::Events(events));
    Ok((sections, version))
}

/// The least role that may retry jobs and run pipelines on a branch it may push to.
const DEVELOPER: u32 = 30;

/// The least role that pushes to a protected branch as GitLab protects it by default.
const MAINTAINER: u32 = 40;

/// Whether the user may run merge request `request`'s pipelines again: its project's `settings`
/// read through `read`, asked again through `write` when the write token is apart (its account is
/// the one that writes).
///
/// A Maintainer or more of the project or its group may. Below, the source branch says whether
/// its pipelines are the account's to run: a protected branch's are for who may push or merge to
/// it, and the account's access through a group the project is shared with counts there only.
/// Unknown when nothing positively says so: no account, the branch unread.
async fn can_push(
    read: &dyn Transport,
    write: Option<&dyn Transport>,
    project: &str,
    settings: &api::ProjectSettings,
    request: &api::MergeRequest,
) -> Option<bool> {
    let asker = write.unwrap_or(read);
    let own;
    let permissions = match write {
        None => settings.permissions.as_ref()?,
        Some(write) => match get::<api::ProjectSettings>(write, Request::get(project.to_owned())).await {
            Ok(settings) => {
                own = settings.permissions?;
                &own
            }
            Err(error) => {
                tracing::debug!("the write token's access to a project is not read: {error}");
                return None;
            }
        },
    };
    let level = [&permissions.project_access, &permissions.group_access]
        .into_iter()
        .flatten()
        .map(|access| access.access_level)
        .max();
    if level.is_some_and(|level| level >= MAINTAINER) {
        return Some(true);
    }
    let developer = level.is_some_and(|level| level >= DEVELOPER);
    // A fork's branch is not the target project's to say.
    let fork = matches!(
        (request.source_project_id, request.target_project_id),
        (Some(source), Some(target)) if source != target
    );
    let branch = if fork {
        None
    } else {
        let path = format!("{project}/repository/branches/{}", segment(&request.source_branch));
        get::<api::Branch>(asker, Request::get(path))
            .await
            .inspect_err(|error| tracing::debug!("a merge request's source branch is not read: {error}"))
            .ok()
    };
    match branch {
        Some(branch) => Some(branch.can_push || (branch.protected && branch.developers_can_merge && developer)),
        None => developer.then_some(true),
    }
}

/// `text` as one segment of a path: what is not a letter, a digit or `-._~` percent-encoded.
fn segment(text: &str) -> String {
    use std::fmt::Write as _;
    let mut encoded = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            encoded.push(char::from(byte));
        } else {
            let _ = write!(encoded, "%{byte:02X}");
        }
    }
    encoded
}

/// The approval rules of a merge request; none where GitLab has none to say (an edition
/// without them, a token that may not see them).
async fn approval_rules(transport: &dyn Transport, base: &str) -> Result<Vec<api::ApprovalRule>> {
    match get::<api::ApprovalState>(transport, Request::get(format!("{base}/approval_state"))).await {
        Ok(state) => Ok(state.rules),
        Err(Error::NotFound | Error::Unauthorized(_)) => Ok(Vec::new()),
        Err(error) => Err(error),
    }
}

/// The reviewers, and each approval rule that needs approvals, met or not. With `me` (and
/// `by_me` when the change is the user's), the user's are marked: their own review, asked of
/// them as a reviewer, or a rule they may approve for and did not yet. A request for changes
/// followed by a push (GitLab's "added a commit" event) is out of date.
fn reviews(
    reviewers: Vec<api::Reviewer>,
    rules: Vec<api::ApprovalRule>,
    notes: &[api::Note],
    me: Option<&str>,
    by_me: bool,
) -> Reviews {
    let is_me = |username: &str| me.is_some_and(|me| me.eq_ignore_ascii_case(username));
    let reviewers = reviewers
        .into_iter()
        .filter_map(review)
        .map(|mut review| {
            review.mine = is_me(&review.reviewer);
            review.outdated =
                review.state == ReviewState::ChangesRequested && pushed_since_changes(notes, &review.reviewer);
            review
        })
        .collect();
    // A rule needing no approval (an optional code owners' section, the optional "All eligible
    // users") asks nothing.
    let rules = rules
        .into_iter()
        .filter(|rule| rule.approvals_required > 0)
        .map(|rule| {
            let eligible = rule.eligible_approvers.iter().any(|user| is_me(&user.username));
            let approved = rule.approved_by.iter().any(|user| is_me(&user.username));
            ApprovalRule {
                required: rule.approvals_required,
                approved: u32::try_from(rule.approved_by.len()).unwrap_or(u32::MAX),
                met: rule.approved,
                // The author may be eligible: never asked to approve their own change.
                asked_of_me: !rule.approved && eligible && !approved && !by_me,
                kind: rule_kind(rule.rule_type.as_str(), rule.name, rule.section),
            }
        })
        .collect();
    Reviews { reviewers, rules }
}

/// Who may approve for a rule of `rule_type` named `name`: GitLab names a code owners' rule
/// after the paths it covers, in the code owners file's `section` (`codeowners` when the file
/// has none).
fn rule_kind(rule_type: &str, name: String, section: String) -> ApprovalRuleKind {
    match rule_type {
        "any_approver" => ApprovalRuleKind::AnyApprover,
        "code_owner" => ApprovalRuleKind::CodeOwners {
            paths: name,
            section: (!section.is_empty() && section != "codeowners").then_some(section),
        },
        _ => ApprovalRuleKind::Named { name },
    }
}

/// Whether a commit was added after `reviewer` last asked for changes, by GitLab's own events
/// among the latest `notes` (newest first).
fn pushed_since_changes(notes: &[api::Note], reviewer: &str) -> bool {
    let event = |note: &&api::Note, starts: &str| note.system && note.body.starts_with(starts);
    let Some(asked) = notes
        .iter()
        .find(|note| event(note, "requested changes") && note.author.username.eq_ignore_ascii_case(reviewer))
        .and_then(|note| Timestamp::parse(&note.created_at))
    else {
        return false;
    };
    notes.iter().any(|note| {
        event(&note, "added ")
            && note.body.contains(" commit")
            && Timestamp::parse(&note.created_at).is_some_and(|at| at > asked)
    })
}

/// The description, the merge requests closing it, the latest comments and events of issue `iid`
/// in `project` on `host`, with their version ([`ItemVersion`]), reusing what `start` already
/// read; with `me` (the user's username), the user's events said so.
pub(crate) async fn issue(
    transport: &dyn Transport,
    host: &str,
    project: &str,
    iid: u64,
    me: Option<&str>,
    start: Start,
) -> Result<(Vec<Section>, Option<Validator>)> {
    let base = issue_path(project, iid);
    let (issue, notes, closing, resource) = futures::try_join!(
        reuse(transport, start.item, Request::get(base.clone())),
        reuse(transport, start.notes, notes_request(&base)),
        async {
            // The issue reads without them (merge requests turned off, a Guest): they only add a
            // way to close it.
            let closing = get::<Vec<api::Closing>>(transport, Request::get(format!("{base}/closed_by"))).await;
            Ok(closing.unwrap_or_else(|error| {
                tracing::debug!("the merge requests closing an issue are not read: {error}");
                Vec::new()
            }))
        },
        resource_events(transport, &base, me),
    )?;
    let version = ItemVersion::of(&issue, &notes);
    let issue: api::Issue = issue.json()?;
    let notes: Vec<api::Note> = notes.json()?;
    let events = events(&notes, resource, me);
    let closing: Vec<Link> = closing
        .into_iter()
        .filter_map(|change| {
            // `acme/tools/cli!12`: the project is before the last `!`.
            let (path, _) = change.references.full.rsplit_once('!')?;
            Some(Link {
                relation: Relation::ClosedBy,
                key: ItemKey::change(KIND, host, path, change.iid),
            })
        })
        .collect();
    let mut sections = vec![Section::Description(issue.description)];
    if !closing.is_empty() {
        sections.push(Section::Links(closing));
    }
    sections.push(Section::Discussion(Discussion {
        comments: comments(notes),
        total: Some(issue.user_notes_count),
    }));
    sections.push(Section::Events(events));
    Ok((sections, version))
}

/// The approvals of a merge request waiting on them; `None` otherwise, or when GitLab does not
/// say (the merge box then says only that it needs approval).
async fn approvals(
    transport: &dyn Transport,
    base: &str,
    request: &api::MergeRequest,
) -> Result<Option<api::MergeApprovals>> {
    if request.detailed_merge_status != "not_approved" {
        return Ok(None);
    }
    match get::<api::MergeApprovals>(transport, Request::get(format!("{base}/approvals"))).await {
        Ok(approvals) => Ok(Some(approvals)),
        Err(error @ (Error::RateLimited { .. } | Error::Unreachable(_))) => Err(error),
        Err(error) => {
            tracing::debug!("a merge request's approvals are not read: {error}");
            Ok(None)
        }
    }
}

/// Whether merge request `iid` is on its project's merge train; `None` where the project has
/// none.
async fn in_train(
    transport: &dyn Transport,
    project: &str,
    iid: u64,
    settings: &api::ProjectSettings,
) -> Result<Option<bool>> {
    if !settings.merge_trains_enabled {
        return Ok(None);
    }
    match transport
        .send(Request::get(format!("{project}/merge_trains/merge_requests/{iid}")))
        .await
    {
        Ok(_) => Ok(Some(true)),
        Err(Error::NotFound) => Ok(Some(false)),
        Err(error @ (Error::RateLimited { .. } | Error::Unreachable(_))) => Err(error),
        Err(error) => {
            tracing::debug!("whether a merge request is on its merge train is not read: {error}");
            Ok(Some(false))
        }
    }
}

async fn get<T: serde::de::DeserializeOwned>(transport: &dyn Transport, request: Request) -> Result<T> {
    transport.send(request).await?.json()
}

/// The latest notes of the item at `base`, newest first: comments and GitLab's own events.
fn notes_request(base: &str) -> Request {
    Request::get(format!("{base}/notes"))
        .query("sort", "desc")
        .query("order_by", "created_at")
        .query("per_page", "100")
}

/// The latest [`COMMENTS`] comments of `notes`, oldest first; GitLab's own events (pushes,
/// label changes) are left out.
fn comments(notes: Vec<api::Note>) -> Vec<Comment> {
    let mut comments: Vec<Comment> = notes
        .into_iter()
        .filter(|note| !note.system)
        .take(COMMENTS)
        .map(|note| Comment {
            id: note.id.to_string(),
            author_is_bot: note.author.bot,
            author: note.author.username,
            avatar: note.author.avatar_url,
            body: note.body,
            at: Timestamp::parse(&note.created_at).unwrap_or(Timestamp(0)),
            review: None,
            on_code: note
                .position
                .as_ref()
                .is_some_and(|position| position.line(note.kind.as_deref()).is_some()),
        })
        .collect();
    comments.reverse();
    comments
}

/// The latest events of an item, oldest first: GitLab's own among its `notes` (newest first), and
/// its `resource` events; the user's (`me`) said so.
fn events(notes: &[api::Note], resource: Vec<SourceEvent>, me: Option<&str>) -> Vec<SourceEvent> {
    let mut events: Vec<SourceEvent> = notes
        .iter()
        .rev()
        .filter(|note| note.system)
        .flat_map(|note| {
            let actor = note.author.username.clone();
            let at = Timestamp::parse(&note.created_at);
            note_events(&note.body, me).into_iter().filter_map(move |what| {
                Some(SourceEvent {
                    by_me: is(me, &actor),
                    actor: actor.clone(),
                    at: at?,
                    what,
                })
            })
        })
        .collect();
    events.extend(resource);
    gargouille_model::latest_events(events)
}

/// Whether `username` is the user's (`me`).
fn is(me: Option<&str>, username: &str) -> bool {
    me.is_some_and(|me| me.eq_ignore_ascii_case(username))
}

/// What a system note's `body` says happened, as GitLab words it (in English, whatever the
/// user's language): a push, a review, a review asked, someone assigned, a new title. Anything else (labels
/// and states are resource events) is nothing.
fn note_events(body: &str, me: Option<&str>) -> Vec<Happened> {
    let line = body.lines().next().unwrap_or_default().trim();
    // `@alice`, `@alice, @bob and @carol`.
    let people = |text: &str| -> Vec<String> {
        text.split(|c: char| c.is_whitespace() || c == ',')
            .filter_map(|word| word.strip_prefix('@'))
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
            .collect()
    };
    if line == "approved this merge request" {
        return vec![Happened::Reviewed {
            verdict: ReviewState::Approved,
        }];
    }
    if line.starts_with("requested changes") {
        return vec![Happened::Reviewed {
            verdict: ReviewState::ChangesRequested,
        }];
    }
    if let Some(rest) = line.strip_prefix("added ") {
        let mut words = rest.split_whitespace();
        if let (Some(Ok(commits)), Some(word)) = (words.next().map(str::parse::<u32>), words.next())
            && word.starts_with("commit")
        {
            return vec![Happened::Pushed { commits }];
        }
        return Vec::new();
    }
    // `changed title from **Fix{- the-} crash** to **Fix{+ a+} crash**`: each side marks what it
    // lost or gained.
    if let Some((from, to)) = line
        .strip_prefix("changed title from **")
        .and_then(|rest| rest.strip_suffix("**"))
        .and_then(|rest| rest.split_once("** to **"))
    {
        return vec![Happened::Renamed {
            from: unmarked(from, "{-", "-}"),
            to: unmarked(to, "{+", "+}"),
        }];
    }
    match line {
        "marked this merge request as **ready**" => return vec![Happened::MarkedReady],
        "marked this merge request as **draft**" => return vec![Happened::MarkedDraft],
        _ => {}
    }
    if let Some(rest) = line.strip_prefix("requested review from ") {
        return people(rest)
            .into_iter()
            .map(|reviewer| Happened::ReviewRequested {
                of_me: is(me, &reviewer),
                reviewer,
            })
            .collect();
    }
    if let Some(rest) = line.strip_prefix("removed review request for ") {
        return people(rest)
            .into_iter()
            .map(|reviewer| Happened::ReviewRequestRemoved {
                of_me: is(me, &reviewer),
                reviewer,
            })
            .collect();
    }
    // `assigned to @a`, `unassigned @b`, `assigned to @a and unassigned @b`.
    let (assigned, unassigned) = match (line.strip_prefix("assigned to "), line.strip_prefix("unassigned ")) {
        (Some(rest), _) => match rest.split_once(" and unassigned ") {
            Some((assigned, unassigned)) => (assigned, unassigned),
            None => (rest, ""),
        },
        (None, Some(rest)) => ("", rest),
        (None, None) => return Vec::new(),
    };
    let assigned = people(assigned).into_iter().map(|assignee| Happened::Assigned {
        to_me: is(me, &assignee),
        assignee,
    });
    let unassigned = people(unassigned).into_iter().map(|assignee| Happened::Unassigned {
        to_me: is(me, &assignee),
        assignee,
    });
    assigned.chain(unassigned).collect()
}

/// `title` without the marks `open` and `close` put around what changed: what it says.
fn unmarked(title: &str, open: &str, close: &str) -> String {
    title.replace(open, "").replace(close, "")
}

/// The latest changes of state and labels of the item at `base`, as events; none where GitLab
/// does not keep them or does not let the user read them.
async fn resource_events(transport: &dyn Transport, base: &str, me: Option<&str>) -> Result<Vec<SourceEvent>> {
    let (states, labels) = futures::try_join!(
        resource::<api::StateEvent>(transport, format!("{base}/resource_state_events")),
        resource::<api::LabelEvent>(transport, format!("{base}/resource_label_events")),
    )?;
    let event = |user: Option<api::User>, at: &str, what: Happened| {
        let actor = user.map_or_else(String::new, |user| user.username);
        Some(SourceEvent {
            by_me: is(me, &actor),
            actor,
            at: Timestamp::parse(at)?,
            what,
        })
    };
    let states = states.into_iter().filter_map(|state| {
        let what = match state.state.as_str() {
            "closed" => Happened::Closed,
            "reopened" => Happened::Reopened,
            "merged" => Happened::Merged,
            _ => return None,
        };
        event(state.user, &state.created_at, what)
    });
    let labels = labels.into_iter().filter_map(|change| {
        let label = change.label?.name;
        let what = match change.action.as_str() {
            "add" => Happened::Labelled { label },
            "remove" => Happened::Unlabelled { label },
            _ => return None,
        };
        event(change.user, &change.created_at, what)
    });
    Ok(states.chain(labels).collect())
}

/// The latest pages of a list of resource events at `path`; none when GitLab does not offer it (an
/// older GitLab, a project that hides them).
async fn resource<T: serde::de::DeserializeOwned>(transport: &dyn Transport, path: String) -> Result<Vec<T>> {
    let first = Request::get(path).query("per_page", EVENTS_PAGE.to_string());
    match last_pages(transport, first, EVENTS_PAGE).await {
        Ok(events) => Ok(events),
        // Not offered here: an older GitLab, a project that hides them.
        Err(error @ (Error::NotFound | Error::Unauthorized(_))) => {
            tracing::debug!("an item's resource events are not read: {error}");
            Ok(Vec::new())
        }
        // Anything else fails the read: what was read before stays.
        Err(error) => Err(error),
    }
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

/// Where merge request `request` stands, from its `detailed_merge_status`, and the rule it
/// breaks: how many approvals it lacks, who asks for changes.
fn status_and_rules(
    request: &api::MergeRequest,
    approvals: Option<&api::MergeApprovals>,
    reviews: &[Review],
    base: &str,
) -> (MergeStatus, Vec<MergeRequirement>) {
    let base = base.to_owned();
    let mut requirements = Vec::new();
    let mut unmet = |rule: MergeRule, state: RuleState| requirements.push(MergeRequirement::new(rule, state));
    let blocked = |reason: &str| MergeStatus::Blocked(reason.to_owned());
    let status = match request.detailed_merge_status.as_str() {
        _ if request.draft => MergeStatus::Draft,
        "mergeable" => MergeStatus::Clean,
        "conflict" | "broken_status" => {
            unmet(MergeRule::NoConflicts { base: base.clone() }, RuleState::Unmet);
            MergeStatus::Conflicts
        }
        "draft_status" => MergeStatus::Draft,
        "need_rebase" => {
            unmet(MergeRule::UpToDate { base: base.clone() }, RuleState::Unmet);
            MergeStatus::Behind
        }
        "checking" | "unchecked" | "preparing" | "approvals_syncing" | "" => MergeStatus::Checking,
        "not_approved" => {
            // What the rules still need: an approver who counts for no rule left counts for none.
            let (have, need, left) = approvals.map_or((0, 0, 0), |approvals| {
                let have = approvals.approvals_required.saturating_sub(approvals.approvals_left);
                (have, approvals.approvals_required, approvals.approvals_left)
            });
            unmet(MergeRule::Approvals { have, need }, RuleState::Unmet);
            match left {
                0 => blocked("it needs approval"),
                1 => blocked("1 more approval needed"),
                more => MergeStatus::Blocked(format!("{more} more approvals needed")),
            }
        }
        "requested_changes" => {
            let by: Vec<String> = reviews
                .iter()
                .filter(|review| review.state == ReviewState::ChangesRequested)
                .map(|review| review.reviewer.clone())
                .collect();
            let reason = match by.as_slice() {
                [] => "changes were requested".to_owned(),
                by => format!("{} asked for changes", by.join(", ")),
            };
            unmet(MergeRule::NoChangesRequested { by }, RuleState::Unmet);
            MergeStatus::Blocked(reason)
        }
        "discussions_not_resolved" => {
            // GitLab says that some are not, not how many.
            unmet(MergeRule::ResolvedConversations { unresolved: 0 }, RuleState::Unmet);
            blocked("threads are not resolved")
        }
        "ci_must_pass" => {
            unmet(MergeRule::Pipeline, RuleState::Unmet);
            blocked("the pipeline must succeed")
        }
        "ci_still_running" => {
            unmet(MergeRule::Pipeline, RuleState::Pending);
            blocked("the pipeline is still running")
        }
        other => {
            let reason = match other {
                "merge_request_blocked" => "another merge request must merge first",
                "jira_association_missing" => "its title or description must name a Jira issue",
                "external_status_checks" => "external status checks must pass",
                "security_policy_violations" => "security policies are not met",
                "locked_paths" | "locked_lfs_files" => "it changes locked files",
                "title_regex" => "its title does not follow the project's pattern",
                "merge_time" => "it cannot merge before its set time",
                "commits_status" => "its source branch has no commits",
                "not_open" => "it is not open",
                _ => "the project's rules are not met",
            };
            unmet(
                MergeRule::Other {
                    reason: reason.to_owned(),
                },
                RuleState::Unmet,
            );
            blocked(reason)
        }
    };
    (status, requirements)
}

/// GitLab's merge widget as a merge box: what blocks it (the rule it breaks, how many approvals
/// it lacks), the methods the project's squash option allows (a checkbox there, a method here,
/// the merge request's own choice first), auto-merge, the merge train, and whether the source
/// branch goes once merged.
fn mergeability(
    request: &api::MergeRequest,
    settings: &api::ProjectSettings,
    approvals: Option<&api::MergeApprovals>,
    in_train: Option<bool>,
    reviews: &[Review],
    can_push: Option<bool>,
) -> Mergeability {
    let base = request.target_branch.clone();
    let (status, mut requirements) = status_and_rules(request, approvals, reviews, &base);
    if !request.has_conflicts
        && !matches!(
            status,
            MergeStatus::Conflicts | MergeStatus::Draft | MergeStatus::Checking
        )
    {
        requirements.push(MergeRequirement::new(MergeRule::NoConflicts { base }, RuleState::Met));
    }
    let squash = request.squash_on_merge.unwrap_or(request.squash);
    let methods = match settings.squash_option.as_str() {
        "never" => vec![MergeMethod::Merge],
        "always" => vec![MergeMethod::Squash],
        _ if squash => vec![MergeMethod::Squash, MergeMethod::Merge],
        _ => vec![MergeMethod::Merge, MergeMethod::Squash],
    };
    let can_merge = request.user.as_ref().is_some_and(|user| user.can_merge);
    let delete_branch = request
        .force_remove_source_branch
        .or(settings.remove_source_branch_after_merge)
        .unwrap_or(false);
    Mergeability {
        can_merge: can_merge && status == MergeStatus::Clean,
        can_bypass: false,
        can_update_branch: can_merge && status == MergeStatus::Behind,
        status,
        methods,
        head_sha: request.sha.clone(),
        auto_merge: request.merge_when_pipeline_succeeds || request.auto_merge_enabled,
        // Merging when ready on a train project waits for the train: queued, and cancelled
        // as the train is left.
        queue: in_train.map(|on_train| on_train || request.merge_when_pipeline_succeeds || request.auto_merge_enabled),
        auto_merge_allowed: true,
        requirements,
        // GitLab writes its template's message when none is given; the API does not show it.
        messages: Vec::new(),
        delete_branch: Some(delete_branch),
        // Not `user.can_merge`: that is the target branch's merge right, not running the
        // pipelines; a developer who may not merge into a protected branch still runs them.
        can_push,
    }
}

/// A reviewer's state; `None` for someone listed who is not a reviewer in any sense.
fn review(reviewer: api::Reviewer) -> Option<Review> {
    let state = match reviewer.state.as_str() {
        "approved" => ReviewState::Approved,
        "requested_changes" => ReviewState::ChangesRequested,
        "reviewed" => ReviewState::Commented,
        "unreviewed" | "review_started" | "" => ReviewState::Requested,
        _ => return None,
    };
    Some(Review {
        reviewer: reviewer.user.username,
        avatar: reviewer.user.avatar_url,
        state,
        body: None,
        at: None,
        mine: false,
        outdated: false,
    })
}

/// The running pipelines among `checks`, of the project at `project`, given their jobs as their
/// steps ([`pipeline_jobs`]), as the live read gives them: a whole read never drops what it
/// showed (#907). The steps are not worth the details: a pipeline whose jobs cannot be read (a
/// guest, an answer that fails) keeps its state without steps, logged; only a spent quota fails
/// the read (the background reads pause for it).
async fn running_steps(transport: &dyn Transport, project: &str, checks: &mut [Check]) -> Result<()> {
    for check in checks.iter_mut().filter(|check| check.status != CheckStatus::Completed) {
        match pipeline_jobs(transport, project, check).await {
            Ok(_) => {}
            Err(error @ Error::RateLimited { .. }) => return Err(error),
            Err(error) => tracing::warn!("cannot read a pipeline's jobs, its check without steps: {error}"),
        }
    }
    Ok(())
}

/// The running pipelines among `checks` of `project`, their jobs read again as their steps
/// ([`pipeline_jobs`]). The other checks as they were; nothing running is
/// [`Fetched::Unchanged`], nothing read.
pub(crate) async fn live_checks(
    transport: &dyn Transport,
    project: &str,
    checks: &[Check],
) -> Result<Fetched<Vec<Check>>> {
    let project = format!("/projects/{}", project_id(project));
    let mut checks = checks.to_vec();
    let mut read = false;
    for check in &mut checks {
        if check.status == CheckStatus::Completed {
            continue;
        }
        read |= pipeline_jobs(transport, &project, check).await?;
    }
    Ok(if read {
        Fetched::Fresh {
            value: checks,
            validator: None,
        }
    } else {
        Fetched::Unchanged
    })
}

/// Pipeline `check`'s jobs, of the project at `project`, read as its steps (in the order they
/// run, every page up to [`JOB_PAGES`]); a pipeline whose jobs all ended ends with them (failed
/// when one did). Whether it was read: a check that is no pipeline is not. The details and the live read both give the steps
/// this way, so neither drops what the other showed (#907).
async fn pipeline_jobs(transport: &dyn Transport, project: &str, check: &mut Check) -> Result<bool> {
    let Some(id) = check.run_id.as_deref().filter(|id| gargouille_source::is_number(id)) else {
        return Ok(false);
    };
    let (mut jobs, _) = crate::review::pages::<api::Job>(
        transport,
        Request::get(format!("{project}/pipelines/{id}/jobs")).query("per_page", "100"),
        JOB_PAGES,
    )
    .await?;
    jobs.sort_by_key(|job| job.id);
    check.steps = jobs.iter().map(job_step).collect();
    if !jobs.is_empty() && check.steps.iter().all(|step| step.status == CheckStatus::Completed) {
        check.status = CheckStatus::Completed;
        let failed = check
            .steps
            .iter()
            .any(|step| step.conclusion == Some(CheckConclusion::Failure));
        check.conclusion = Some(if failed {
            CheckConclusion::Failure
        } else {
            CheckConclusion::Success
        });
    } else if check.steps.iter().any(|step| step.status == CheckStatus::InProgress) {
        check.status = CheckStatus::InProgress;
    }
    Ok(true)
}

/// A pipeline's job, as a step of its check.
fn job_step(job: &api::Job) -> CheckStep {
    let (status, conclusion) = match job.status.as_str() {
        "success" => (CheckStatus::Completed, Some(CheckConclusion::Success)),
        "failed" => (CheckStatus::Completed, Some(CheckConclusion::Failure)),
        "canceled" => (CheckStatus::Completed, Some(CheckConclusion::Cancelled)),
        "skipped" | "manual" => (CheckStatus::Completed, Some(CheckConclusion::Skipped)),
        "running" => (CheckStatus::InProgress, None),
        _ => (CheckStatus::Queued, None),
    };
    CheckStep {
        name: job.name.clone(),
        status,
        conclusion,
    }
}

/// The head pipeline as a check.
fn pipeline(pipeline: api::Pipeline) -> Check {
    let (status, conclusion) = match pipeline.status.as_str() {
        "success" => (CheckStatus::Completed, Some(CheckConclusion::Success)),
        "failed" => (CheckStatus::Completed, Some(CheckConclusion::Failure)),
        "canceled" => (CheckStatus::Completed, Some(CheckConclusion::Cancelled)),
        "skipped" | "manual" => (CheckStatus::Completed, Some(CheckConclusion::Skipped)),
        "running" => (CheckStatus::InProgress, None),
        _ => (CheckStatus::Queued, None),
    };
    Check {
        name: "pipeline".to_owned(),
        status,
        conclusion,
        url: pipeline.web_url,
        run_id: Some(pipeline.id.to_string()),
        job_id: None,
        started_at: pipeline.created_at.as_deref().and_then(Timestamp::parse),
        completed_at: pipeline.finished_at.as_deref().and_then(Timestamp::parse),
        steps: Vec::new(),
    }
}
