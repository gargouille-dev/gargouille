//! The parts of GitHub's REST responses we read.

use std::collections::HashMap;

use gargouille_model::ItemState;
use serde::{Deserialize, Deserializer};

/// A field GitHub may send as `null` as well as leave out: both mean its default.
pub(crate) fn null_as_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

#[derive(Debug, Deserialize)]
pub(crate) struct User {
    pub login: String,
    #[serde(default, rename = "type")]
    pub kind: String,
    /// Their picture.
    #[serde(default)]
    pub avatar_url: Option<String>,
}

impl User {
    pub fn is_bot(&self) -> bool {
        self.kind == "Bot"
    }
}

#[derive(Debug, Deserialize)]
pub(crate) struct Notification {
    pub id: String,
    pub unread: bool,
    pub reason: String,
    pub updated_at: String,
    pub subject: Subject,
    pub repository: Repository,
}

#[derive(Debug, Deserialize)]
pub(crate) struct Subject {
    pub title: String,
    pub url: Option<String>,
    #[serde(rename = "type")]
    pub kind: String,
}

#[derive(Debug, Deserialize)]
pub(crate) struct Repository {
    pub full_name: String,
    pub html_url: String,
}

/// A pull request or an issue, as `GET /repos/{r}/pulls/{n}` and `…/issues/{n}` return them.
#[derive(Debug, Deserialize)]
pub(crate) struct Issue {
    pub title: String,
    pub state: String,
    /// Why an issue was closed ([`closed`](crate::notifications::closed)); a pull request has none.
    pub state_reason: Option<String>,
    pub html_url: String,
    pub user: Option<User>,
    pub created_at: Option<String>,
    pub updated_at: String,
    #[serde(default, deserialize_with = "null_as_default")]
    pub labels: Vec<Label>,
    #[serde(default, deserialize_with = "null_as_default")]
    pub draft: bool,
    pub merged_at: Option<String>,
    #[serde(default, deserialize_with = "null_as_default")]
    pub body: String,
    /// How many comments it has.
    pub comments: u32,
    /// Set when an issue's endpoint answers with a pull request: GitHub numbers both alike.
    #[serde(default)]
    pub pull_request: Option<serde::de::IgnoredAny>,
}

/// A pull request in a list (`GET /repos/{r}/pulls`), or as `POST /repos/{r}/pulls` created it.
#[derive(Debug, Deserialize)]
pub(crate) struct PullSummary {
    pub number: u64,
    pub title: String,
    pub state: String,
    pub html_url: String,
    pub user: Option<User>,
    pub created_at: Option<String>,
    pub updated_at: String,
    #[serde(default, deserialize_with = "null_as_default")]
    pub labels: Vec<Label>,
    #[serde(default, deserialize_with = "null_as_default")]
    pub draft: bool,
    pub merged_at: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct Label {
    pub name: String,
    pub color: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct Pull {
    pub state: String,
    pub user: Option<User>,
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub merged: bool,
    pub mergeable_state: Option<String>,
    pub auto_merge: Option<serde_json::Value>,
    pub head: Branch,
    pub base: Branch,
    #[serde(default)]
    pub additions: u64,
    #[serde(default)]
    pub deletions: u64,
    #[serde(default)]
    pub changed_files: u64,
    /// How many comments its conversation has.
    pub comments: u32,
    /// How many comments its code has.
    pub review_comments: u32,
    #[serde(default, deserialize_with = "null_as_default")]
    pub requested_reviewers: Vec<User>,
    #[serde(default, deserialize_with = "null_as_default")]
    pub requested_teams: Vec<Team>,
    #[serde(default, deserialize_with = "null_as_default")]
    pub body: String,
    /// The stack it is in.
    pub stack: Option<PullStack>,
}

/// The stack a pull request is in, as the pull request says it.
#[derive(Debug, Deserialize)]
pub(crate) struct PullStack {
    pub number: u64,
    /// From 1, the bottom.
    pub position: u32,
    pub size: u32,
}

/// A stack of pull requests.
#[derive(Debug, Deserialize)]
pub(crate) struct Stack {
    pub number: u64,
    pub base: StackBase,
    pub open: bool,
    pub created_at: Option<String>,
    /// From the bottom up.
    pub pull_requests: Vec<StackedPull>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct StackBase {
    #[serde(rename = "ref")]
    pub name: String,
}

#[derive(Debug, Deserialize)]
pub(crate) struct StackedPull {
    pub number: u64,
    pub title: String,
    pub state: String,
    #[serde(default, deserialize_with = "null_as_default")]
    pub draft: bool,
    pub merged_at: Option<String>,
}

impl StackedPull {
    pub fn state(&self) -> ItemState {
        pull_state(&self.state, self.draft, self.merged_at.is_some())
    }
}

/// The state of a pull request, as REST says it in three fields.
pub(crate) fn pull_state(state: &str, draft: bool, merged: bool) -> ItemState {
    if merged {
        ItemState::Merged
    } else if state == "closed" {
        ItemState::Closed
    } else if draft {
        ItemState::Draft
    } else {
        ItemState::Open
    }
}

/// The answer to the query of where the checks of a stack's pull requests stand: each under an
/// alias of its own.
#[derive(Debug, Deserialize)]
pub(crate) struct StackChecks {
    pub data: Option<StackChecksData>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct StackChecksData {
    pub repository: Option<HashMap<String, Option<StackChecksPull>>>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct StackChecksPull {
    pub number: u64,
    pub commits: Nodes<StackCommitNode>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct StackCommitNode {
    pub commit: StackCommit,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StackCommit {
    pub status_check_rollup: Option<StackRollup>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct StackRollup {
    pub state: String,
}

#[derive(Debug, Deserialize)]
pub(crate) struct Branch {
    #[serde(rename = "ref")]
    pub name: String,
    pub sha: String,
    /// Its repository, with what the user may do in it.
    #[serde(default)]
    pub repo: Option<BranchRepo>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct BranchRepo {
    /// Said to an account that reads it.
    #[serde(default)]
    pub permissions: Option<RepoPermissions>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct RepoPermissions {
    #[serde(default)]
    pub push: bool,
}

#[derive(Debug, Deserialize)]
pub(crate) struct Team {
    pub slug: String,
}

#[derive(Debug, Deserialize)]
pub(crate) struct Review {
    /// GitHub's id for it: what its comments on the code name.
    pub id: u64,
    pub user: Option<User>,
    pub state: String,
    pub body: Option<String>,
    pub submitted_at: Option<String>,
    /// The head commit it was given on.
    pub commit_id: Option<String>,
}

/// A team the user is in (`GET /user/teams`).
#[derive(Debug, Deserialize)]
pub(crate) struct MyTeam {
    pub slug: String,
    pub organization: Organization,
}

#[derive(Debug, Deserialize)]
pub(crate) struct Organization {
    pub login: String,
}

#[derive(Debug, Deserialize)]
pub(crate) struct CombinedStatus {
    #[serde(default, deserialize_with = "null_as_default")]
    pub statuses: Vec<Status>,
}

/// A commit status (the API before check runs; still used by many CI services).
#[derive(Debug, Deserialize)]
pub(crate) struct Status {
    pub context: String,
    pub state: String,
    pub target_url: Option<String>,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct CheckRuns {
    #[serde(default, deserialize_with = "null_as_default")]
    pub check_runs: Vec<CheckRun>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct CheckRun {
    pub name: String,
    pub status: String,
    pub conclusion: Option<String>,
    pub html_url: Option<String>,
    pub started_at: Option<String>,
    pub completed_at: Option<String>,
}

/// A workflow run's jobs, as `GET /repos/{r}/actions/runs/{id}/jobs` lists them.
#[derive(Debug, Deserialize)]
pub(crate) struct Jobs {
    #[serde(default, deserialize_with = "null_as_default")]
    pub jobs: Vec<Job>,
}

/// An Actions job, as `GET /repos/{r}/actions/jobs/{id}` returns it, and as its run lists it.
#[derive(Debug, Deserialize)]
pub(crate) struct Job {
    pub id: u64,
    pub status: String,
    pub conclusion: Option<String>,
    pub started_at: Option<String>,
    pub completed_at: Option<String>,
    #[serde(default, deserialize_with = "null_as_default")]
    pub steps: Vec<JobStep>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct JobStep {
    pub name: String,
    pub status: String,
    pub conclusion: Option<String>,
}

/// An entry of an issue's or a pull request's timeline: each kind fills its own fields.
#[derive(Debug, Deserialize)]
pub(crate) struct TimelineEvent {
    /// Its kind: `labeled`, `reviewed`, `committed`…
    #[serde(default, deserialize_with = "null_as_default")]
    pub event: String,
    /// Who did it (most kinds).
    pub actor: Option<User>,
    /// Who reviewed (`reviewed`).
    pub user: Option<User>,
    /// When (most kinds).
    pub created_at: Option<String>,
    /// When a review was given (`reviewed`).
    pub submitted_at: Option<String>,
    /// The review's verdict, in lower case (`reviewed`).
    pub state: Option<String>,
    /// Who is asked (`review_requested`, `review_request_removed`).
    pub requested_reviewer: Option<User>,
    /// Which team is asked.
    pub requested_team: Option<Team>,
    /// The label (`labeled`, `unlabeled`).
    pub label: Option<NamedLabel>,
    /// Who is assigned (`assigned`, `unassigned`).
    pub assignee: Option<User>,
    /// The title change (`renamed`).
    pub rename: Option<Rename>,
    /// The commit's author (`committed`): a name in git, no account.
    pub author: Option<GitPerson>,
    /// The commit's committer (`committed`).
    pub committer: Option<GitPerson>,
}

/// A label, by name.
#[derive(Debug, Deserialize)]
pub(crate) struct NamedLabel {
    #[serde(default, deserialize_with = "null_as_default")]
    pub name: String,
}

/// A title change.
#[derive(Debug, Deserialize)]
pub(crate) struct Rename {
    #[serde(default, deserialize_with = "null_as_default")]
    pub from: String,
    #[serde(default, deserialize_with = "null_as_default")]
    pub to: String,
}

/// Who wrote or committed a commit, as git has them.
#[derive(Debug, Deserialize)]
pub(crate) struct GitPerson {
    #[serde(default, deserialize_with = "null_as_default")]
    pub name: String,
    pub date: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct Comment {
    pub id: u64,
    pub user: Option<User>,
    #[serde(default, deserialize_with = "null_as_default")]
    pub body: String,
    pub created_at: String,
}

/// A comment on a pull request's code (`GET /pulls/{n}/comments`): only the review it belongs to
/// is read.
#[derive(Debug, Deserialize)]
pub(crate) struct CodeComment {
    pub pull_request_review_id: Option<u64>,
    /// The comment it answers, in a thread on the code: a reply, not a review's own comment.
    #[serde(default)]
    pub in_reply_to_id: Option<u64>,
}

#[derive(Debug, Deserialize)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "the repository's merge settings, as GitHub has them"
)]
pub(crate) struct RepositorySettings {
    #[serde(default = "yes")]
    pub allow_merge_commit: bool,
    #[serde(default = "yes")]
    pub allow_squash_merge: bool,
    #[serde(default = "yes")]
    pub allow_rebase_merge: bool,
    /// Said only to those who may push: unknown, it is offered and the forge decides.
    #[serde(default = "yes")]
    pub allow_auto_merge: bool,
}

fn yes() -> bool {
    true
}

/// A repository in `GET /user/repos`.
#[derive(Debug, Deserialize)]
pub(crate) struct OwnRepository {
    pub full_name: String,
    pub clone_url: String,
    #[serde(default)]
    pub default_branch: Option<String>,
}

/// The answer to the query of the changes closing an issue.
#[derive(Debug, Deserialize)]
pub(crate) struct Closing {
    pub data: Option<ClosingData>,
    #[serde(default)]
    pub errors: Vec<serde_json::Value>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct ClosingData {
    pub repository: Option<ClosingRepository>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct ClosingRepository {
    pub issue: Option<ClosingIssue>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ClosingIssue {
    pub closed_by_pull_requests_references: ClosingNodes,
}

#[derive(Debug, Deserialize)]
pub(crate) struct ClosingNodes {
    pub nodes: Vec<ClosingChange>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct ClosingChange {
    pub number: u64,
    pub repository: ClosingChangeRepository,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ClosingChangeRepository {
    pub name_with_owner: String,
}

/// The answer to the query of what a pull request's merge box needs that REST does not say.
#[derive(Debug, Deserialize)]
pub(crate) struct MergeAnswer {
    pub data: Option<MergeData>,
    #[serde(default)]
    pub errors: Vec<serde_json::Value>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct MergeData {
    pub repository: Option<MergeRepository>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MergeRepository {
    pub viewer_default_merge_method: Option<String>,
    pub pull_request: Option<MergePull>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MergePull {
    pub merge_state_status: Option<String>,
    pub review_decision: Option<String>,
    #[serde(default, deserialize_with = "null_as_default")]
    pub is_in_merge_queue: bool,
    #[serde(default, deserialize_with = "null_as_default")]
    pub is_merge_queue_enabled: bool,
    #[serde(default, deserialize_with = "null_as_default")]
    pub viewer_can_merge_as_admin: bool,
    pub squash_headline: Option<String>,
    pub squash_body: Option<String>,
    pub merge_headline: Option<String>,
    pub merge_body: Option<String>,
    pub review_threads: Option<Nodes<Thread>>,
    pub commits: Option<Nodes<CommitNode>>,
    pub base_ref: Option<BaseRef>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct Nodes<T> {
    pub nodes: Vec<T>,
    /// How many there are, when asked: more than `nodes` when not all were read.
    #[serde(default, rename = "totalCount")]
    pub total_count: Option<usize>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Thread {
    pub is_resolved: bool,
}

#[derive(Debug, Deserialize)]
pub(crate) struct CommitNode {
    pub commit: SignedCommit,
}

#[derive(Debug, Deserialize)]
pub(crate) struct SignedCommit {
    pub signature: Option<Signature>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Signature {
    pub is_valid: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BaseRef {
    pub ref_update_rule: Option<RefUpdateRule>,
}

/// The base branch's rules, as anyone who can read the repository sees them.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RefUpdateRule {
    pub required_approving_review_count: Option<u32>,
    #[serde(default, deserialize_with = "null_as_default")]
    pub required_status_check_contexts: Vec<String>,
    #[serde(default, deserialize_with = "null_as_default")]
    pub requires_conversation_resolution: bool,
    #[serde(default, deserialize_with = "null_as_default")]
    pub requires_signatures: bool,
}
