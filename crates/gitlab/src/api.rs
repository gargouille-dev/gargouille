//! The parts of GitLab's REST responses (API v4) we read.

use gargouille_model::Side;
use serde::{Deserialize, Deserializer};

/// A field GitLab may send as `null` as well as leave out: both mean its default.
pub(crate) fn null_as_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

#[derive(Debug, Deserialize)]
pub(crate) struct User {
    pub username: String,
    #[serde(default, deserialize_with = "null_as_default")]
    pub bot: bool,
    /// Their picture: on the instance, or elsewhere (Gravatar).
    #[serde(default)]
    pub avatar_url: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct Todo {
    pub id: u64,
    pub action_name: String,
    pub target_type: String,
    pub project: Option<Project>,
    pub target: Option<Target>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct Project {
    pub path_with_namespace: String,
}

/// A merge request or an issue, as lists and their own endpoints return them.
#[derive(Debug, Deserialize)]
pub(crate) struct Target {
    pub iid: u64,
    pub title: String,
    pub state: String,
    pub web_url: String,
    pub author: Option<User>,
    pub created_at: Option<String>,
    pub updated_at: String,
    #[serde(default, deserialize_with = "null_as_default")]
    pub draft: bool,
    #[serde(default, deserialize_with = "null_as_default")]
    pub labels: Vec<String>,
    /// `group/project!12`: where a merge request lives, in lists across projects.
    pub references: Option<References>,
}

/// An issue's own page: what its details need.
#[derive(Debug, Deserialize)]
pub(crate) struct Issue {
    #[serde(default, deserialize_with = "null_as_default")]
    pub description: String,
    /// How many comments it has: notes the users wrote, not GitLab's own.
    pub user_notes_count: u32,
}

#[derive(Debug, Deserialize)]
pub(crate) struct References {
    pub full: String,
}

/// A merge request's own page: what the merge box needs.
#[derive(Debug, Deserialize)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "the merge request's flags, as GitLab has them"
)]
pub(crate) struct MergeRequest {
    pub state: String,
    pub author: Option<User>,
    #[serde(default, deserialize_with = "null_as_default")]
    pub draft: bool,
    #[serde(default, deserialize_with = "null_as_default")]
    pub description: String,
    pub source_branch: String,
    pub target_branch: String,
    #[serde(default, deserialize_with = "null_as_default")]
    pub detailed_merge_status: String,
    #[serde(default, deserialize_with = "null_as_default")]
    pub sha: String,
    #[serde(default, deserialize_with = "null_as_default")]
    pub squash: bool,
    /// Whether it squashes when merged, the project's setting applied (GitLab 16.4+).
    pub squash_on_merge: Option<bool>,
    #[serde(default, deserialize_with = "null_as_default")]
    pub has_conflicts: bool,
    /// The merge request's own "delete the source branch" choice; `null` leaves the project's.
    pub force_remove_source_branch: Option<bool>,
    #[serde(default, deserialize_with = "null_as_default")]
    pub merge_when_pipeline_succeeds: bool,
    #[serde(default, deserialize_with = "null_as_default")]
    pub auto_merge_enabled: bool,
    pub head_pipeline: Option<Pipeline>,
    pub user: Option<Permissions>,
    #[serde(default, deserialize_with = "null_as_default")]
    pub changes_count: String,
    /// How many comments it has: notes the users wrote, not GitLab's own.
    pub user_notes_count: u32,
    /// The project of the source branch: another one for a fork's merge request.
    pub source_project_id: Option<u64>,
    pub target_project_id: Option<u64>,
}

/// A branch, as `GET /projects/:id/repository/branches/:branch` says it to the token's account.
#[derive(Debug, Deserialize)]
pub(crate) struct Branch {
    #[serde(default, deserialize_with = "null_as_default")]
    pub protected: bool,
    #[serde(default, deserialize_with = "null_as_default")]
    pub developers_can_merge: bool,
    /// Whether the account may push to it: its role, the groups the project is shared with, the
    /// branch's protection all counted.
    #[serde(default, deserialize_with = "null_as_default")]
    pub can_push: bool,
}

#[derive(Debug, Deserialize)]
pub(crate) struct Permissions {
    #[serde(default, deserialize_with = "null_as_default")]
    pub can_merge: bool,
}

#[derive(Debug, Deserialize)]
pub(crate) struct Pipeline {
    pub id: u64,
    pub status: String,
    pub web_url: Option<String>,
    pub created_at: Option<String>,
    pub finished_at: Option<String>,
}

/// A pipeline's job, as `GET /projects/{p}/pipelines/{id}/jobs` lists it.
#[derive(Debug, Deserialize)]
pub(crate) struct Job {
    pub id: u64,
    pub name: String,
    pub status: String,
}

#[derive(Debug, Deserialize)]
pub(crate) struct ProjectSettings {
    #[serde(default, deserialize_with = "null_as_default")]
    pub squash_option: String,
    /// Whether new merge requests delete their source branch once merged.
    pub remove_source_branch_after_merge: Option<bool>,
    /// Said only where merge trains exist (Premium).
    #[serde(default, deserialize_with = "null_as_default")]
    pub merge_trains_enabled: bool,
    /// The token's account's access to the project; not said without an account.
    pub permissions: Option<ProjectPermissions>,
}

/// An account's access to a project: as a member of it, as a member of its group.
#[derive(Debug, Deserialize)]
pub(crate) struct ProjectPermissions {
    pub project_access: Option<Access>,
    pub group_access: Option<Access>,
}

/// A membership's role: 10 Guest, 20 Reporter, 30 Developer, 40 Maintainer, 50 Owner.
#[derive(Debug, Deserialize)]
pub(crate) struct Access {
    #[serde(default, deserialize_with = "null_as_default")]
    pub access_level: u32,
}

/// A merge request's approvals.
#[derive(Debug, Deserialize)]
pub(crate) struct MergeApprovals {
    #[serde(default, deserialize_with = "null_as_default")]
    pub approvals_required: u32,
    #[serde(default, deserialize_with = "null_as_default")]
    pub approvals_left: u32,
}

/// A reviewer and where their review stands.
#[derive(Debug, Deserialize)]
pub(crate) struct Reviewer {
    pub user: User,
    #[serde(default, deserialize_with = "null_as_default")]
    pub state: String,
}

/// A merge request's approval rules and where each stands (`GET …/approval_state`).
#[derive(Debug, Deserialize)]
pub(crate) struct ApprovalState {
    #[serde(default, deserialize_with = "null_as_default")]
    pub rules: Vec<ApprovalRule>,
}

/// An approval rule: who may approve (its groups' members listed), how many approvals it needs,
/// whether it is met. A code owners' rule is named after the paths it covers.
#[derive(Debug, Deserialize)]
pub(crate) struct ApprovalRule {
    pub name: String,
    /// `regular`, `code_owner`, `any_approver` (any eligible user), `report_approver`.
    #[serde(default, deserialize_with = "null_as_default")]
    pub rule_type: String,
    #[serde(default, deserialize_with = "null_as_default")]
    pub approvals_required: u32,
    /// A code owners' rule's section of the code owners file.
    #[serde(default, deserialize_with = "null_as_default")]
    pub section: String,
    #[serde(default, deserialize_with = "null_as_default")]
    pub approved: bool,
    #[serde(default, deserialize_with = "null_as_default")]
    pub eligible_approvers: Vec<User>,
    #[serde(default, deserialize_with = "null_as_default")]
    pub approved_by: Vec<User>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct Note {
    pub id: u64,
    pub author: User,
    #[serde(default, deserialize_with = "null_as_default")]
    pub body: String,
    pub created_at: String,
    #[serde(default, deserialize_with = "null_as_default")]
    pub system: bool,
    /// `DiffNote` on the code; none for a plain one.
    #[serde(rename = "type")]
    pub kind: Option<String>,
    /// Where on the code.
    pub position: Option<Position>,
}

/// Where a note on the code is.
#[derive(Debug, Deserialize)]
pub(crate) struct Position {
    pub old_path: Option<String>,
    pub new_path: Option<String>,
    pub old_line: Option<u32>,
    pub new_line: Option<u32>,
    pub head_sha: Option<String>,
    pub line_range: Option<LineRange>,
}

impl Position {
    /// The line a note of `kind` starts a thread on: its file, as the changes name it (its new
    /// path, a renamed file's too, on either side), its side, its number there. `None` for a note
    /// that is on no line (on a whole file, on an image).
    pub fn line(&self, kind: Option<&str>) -> Option<(&str, Side, u32)> {
        if kind != Some("DiffNote") {
            return None;
        }
        let (side, line) = match self.new_line {
            Some(line) => (Side::New, line),
            None => (Side::Old, self.old_line?),
        };
        let path = self.new_path.as_deref().or(self.old_path.as_deref())?;
        Some((path, side, line))
    }
}

/// The lines a note is on, when several.
#[derive(Debug, Deserialize)]
pub(crate) struct LineRange {
    pub start: Option<LinePoint>,
}

/// A line, by its number on each side.
#[derive(Debug, Deserialize)]
pub(crate) struct LinePoint {
    pub old_line: Option<u32>,
    pub new_line: Option<u32>,
}

/// A change of an item's state (`resource_state_events`).
#[derive(Debug, Deserialize)]
pub(crate) struct StateEvent {
    pub user: Option<User>,
    pub created_at: String,
    /// `closed`, `reopened`, `merged`…
    #[serde(default, deserialize_with = "null_as_default")]
    pub state: String,
}

/// A label added or removed (`resource_label_events`).
#[derive(Debug, Deserialize)]
pub(crate) struct LabelEvent {
    pub user: Option<User>,
    pub created_at: String,
    /// `None` when the label was deleted since.
    pub label: Option<NamedLabel>,
    /// `add` or `remove`.
    #[serde(default, deserialize_with = "null_as_default")]
    pub action: String,
}

/// A label, by name.
#[derive(Debug, Deserialize)]
pub(crate) struct NamedLabel {
    #[serde(default, deserialize_with = "null_as_default")]
    pub name: String,
}

/// What `GET /personal_access_tokens/self` says of the token.
#[derive(Debug, Deserialize)]
pub(crate) struct Token {
    #[serde(default, deserialize_with = "null_as_default")]
    pub scopes: Vec<String>,
}

/// A project in `GET /projects?simple=true`.
#[derive(Debug, Deserialize)]
pub(crate) struct MemberProject {
    pub path_with_namespace: String,
    pub http_url_to_repo: String,
    #[serde(default)]
    pub default_branch: Option<String>,
}

/// A merge request closing an issue (`GET …/issues/:iid/closed_by`).
#[derive(Debug, Deserialize)]
pub(crate) struct Closing {
    pub iid: u64,
    pub references: References,
}
