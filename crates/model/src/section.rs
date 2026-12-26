use serde::{Deserialize, Serialize};

use crate::{ItemKey, ItemState, StackProgress, Timestamp};

/// One part of an item's details, as its panel shows it. A kind fills the sections it has; the
/// app renders every section the same way, whichever kind filled it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "section", content = "data", rename_all = "snake_case")]
pub enum Section {
    /// CI: check runs, statuses, pipeline jobs.
    Checks(Vec<Check>),
    /// Whether and how a change can be merged.
    Merge(Mergeability),
    /// Reviews, latest per reviewer, and the approval rules to meet.
    Reviews(Reviews),
    /// The conversation.
    Discussion(Discussion),
    /// Related items.
    Links(Vec<Link>),
    /// Short facts: branches, priority, fix version…
    Facts(Vec<Fact>),
    /// How much a change changes: lines added and removed, files touched.
    Changes(ChangeSize),
    /// What the author wrote to describe it (untrusted text).
    Description(String),
    /// Where a ticket may move next along its workflow, as the source offers it to the reader.
    Transitions(Vec<Transition>),
    /// What happened to it, as its source tells: a review asked, an approval, a push, a label
    /// added. The latest [`LATEST_EVENTS`] at most, oldest first; comments are the discussion's.
    Events(Vec<SourceEvent>),
    /// The changes of a stack: what a stack's own details say.
    Stack(Stack),
    /// The stack a change is in, and its place there.
    InStack(StackPlace),
}

/// A stack of changes, each made on the one before: the first goes into `base`, and they are
/// merged from there up.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stack {
    /// The branch the first change goes into.
    pub base: String,
    /// Whether it is still open: something of it is left to merge.
    pub open: bool,
    /// Its changes, in the order they are merged.
    pub changes: Vec<StackedChange>,
}

impl Stack {
    /// Its state: open, merged once every change of it is, else closed.
    #[must_use]
    pub fn state(&self) -> ItemState {
        let progress = self.progress();
        if self.open {
            ItemState::Open
        } else if progress.changes > 0 && progress.merged == progress.changes {
            ItemState::Merged
        } else {
            ItemState::Closed
        }
    }

    /// How far it is.
    #[must_use]
    pub fn progress(&self) -> StackProgress {
        let count = |changes: usize| u32::try_from(changes).unwrap_or(u32::MAX);
        let merged = self.changes.iter().filter(|change| change.state == ItemState::Merged);
        StackProgress {
            changes: count(self.changes.len()),
            merged: count(merged.count()),
        }
    }
}

/// One change of a [`Stack`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StackedChange {
    /// The change.
    pub key: ItemKey,
    /// Its title, as written by its author (untrusted).
    pub title: String,
    /// Its state.
    pub state: ItemState,
    /// Where its checks stand, all of them together; `None` when it has none, or when its source
    /// did not say.
    pub checks: Option<StackedChecks>,
}

/// Where the checks of a [`StackedChange`] stand, all of them together.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StackedChecks {
    /// None failed, some still run.
    Running,
    /// One at least failed.
    Failed,
    /// They all passed.
    Passed,
}

/// A change's place in its [`Stack`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StackPlace {
    /// The stack.
    pub stack: ItemKey,
    /// Its place among the stack's changes in the order they are merged, from 1.
    pub position: u32,
    /// How many changes the stack holds.
    pub size: u32,
}

/// Something that happened to an item, as its source tells.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceEvent {
    /// Who did it, as the source names them; empty when it does not say.
    pub actor: String,
    /// The user did it.
    #[serde(default)]
    pub by_me: bool,
    /// When.
    pub at: Timestamp,
    /// What happened.
    pub what: Happened,
}

/// What happened to an item. Names and words in it are the source's (untrusted).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Happened {
    /// A review was asked of `reviewer` (a person or a team); `of_me` when it is the user.
    ReviewRequested {
        /// Who is asked.
        reviewer: String,
        /// The user is.
        of_me: bool,
    },
    /// A review asked of `reviewer` was withdrawn.
    ReviewRequestRemoved {
        /// Who was asked.
        reviewer: String,
        /// The user was.
        of_me: bool,
    },
    /// A review was given, with its verdict.
    Reviewed {
        /// The verdict: approved, changes requested, commented, dismissed since.
        verdict: ReviewState,
    },
    /// Commits were added to the change.
    Pushed {
        /// How many.
        commits: u32,
    },
    /// The change's branch was force-pushed.
    ForcePushed,
    /// A label was added.
    Labelled {
        /// Its name.
        label: String,
    },
    /// A label was removed.
    Unlabelled {
        /// Its name.
        label: String,
    },
    /// Someone was assigned.
    Assigned {
        /// Who.
        assignee: String,
        /// The user was.
        to_me: bool,
    },
    /// Someone was unassigned.
    Unassigned {
        /// Who.
        assignee: String,
        /// The user was.
        to_me: bool,
    },
    /// Closed.
    Closed,
    /// Opened again.
    Reopened,
    /// Merged.
    Merged,
    /// A draft marked ready for review.
    MarkedReady,
    /// Made a draft.
    MarkedDraft,
    /// Its title changed.
    Renamed {
        /// The title it had.
        from: String,
        /// The title it has.
        to: String,
    },
    /// It moved along its workflow.
    Moved {
        /// The status it left; empty when the source does not say.
        from: String,
        /// The status it reached.
        to: String,
    },
    /// Another of its fields, one holding a single value, changed.
    Changed {
        /// The field, named as the item's facts name it: `priority`, `type`.
        field: String,
        /// Its new value; empty when cleared.
        to: String,
    },
    /// A value was added to a field holding several: a fix version, a component.
    Added {
        /// The field, named as the item's facts name it: `fix versions`.
        field: String,
        /// The value added.
        value: String,
    },
    /// A value was removed from a field holding several.
    Removed {
        /// The field, named as the item's facts name it.
        field: String,
        /// The value removed.
        value: String,
    },
}

impl Happened {
    /// Whether it is what the user did in Gargouille as `action` says it: the same act, as its
    /// source tells it once read again (an approval, a merge, a move to the same status).
    #[must_use]
    pub fn is_act(&self, action: &crate::UserAction) -> bool {
        use crate::UserAction;
        match (self, action) {
            (
                Self::Reviewed {
                    verdict: ReviewState::Approved,
                },
                UserAction::Approved,
            )
            | (
                Self::Reviewed {
                    verdict: ReviewState::ChangesRequested,
                },
                UserAction::RequestedChanges,
            )
            | (
                Self::Reviewed {
                    verdict: ReviewState::Commented,
                },
                UserAction::Reviewed,
            )
            | (Self::Merged, UserAction::Merged { .. })
            | (Self::MarkedReady, UserAction::MarkedReady)
            | (Self::Closed, UserAction::Closed) => true,
            (Self::Moved { to, .. }, UserAction::Moved { to: moved }) => to == moved,
            _ => false,
        }
    }
}

/// A move a ticket's workflow offers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Transition {
    /// The source's id for it.
    pub id: String,
    /// The status it leads to.
    pub to: String,
}

/// One check of a change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Check {
    /// Its name.
    pub name: String,
    /// Where it stands.
    pub status: CheckStatus,
    /// How it ended, once completed.
    pub conclusion: Option<CheckConclusion>,
    /// Its page.
    pub url: Option<String>,
    /// The run it belongs to, for reruns.
    pub run_id: Option<String>,
    /// Its job, for live progress and logs.
    pub job_id: Option<String>,
    /// When it started.
    pub started_at: Option<Timestamp>,
    /// When it ended.
    pub completed_at: Option<Timestamp>,
    /// Its steps, in order, when the source says them (read while it runs: with the details, and
    /// again while it is shown).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<CheckStep>,
}

/// One step of a check: an Actions job's step, a pipeline's job.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckStep {
    /// Its name.
    pub name: String,
    /// Where it stands.
    pub status: CheckStatus,
    /// How it ended, once completed.
    pub conclusion: Option<CheckConclusion>,
}

/// Where a check stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckStatus {
    /// Waiting to start.
    Queued,
    /// Running.
    InProgress,
    /// Finished.
    Completed,
}

/// How a completed check ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckConclusion {
    /// Passed.
    Success,
    /// Failed.
    Failure,
    /// Did not run, by design.
    Skipped,
    /// Stopped.
    Cancelled,
    /// Passed with a warning, or not required.
    Neutral,
    /// Gave up.
    TimedOut,
}

/// Whether and how a change can be merged, with the ids a merge needs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "independent capabilities the source reports"
)]
pub struct Mergeability {
    /// Where it stands.
    pub status: MergeStatus,
    /// Whether the user may merge.
    pub can_merge: bool,
    /// Whether the user may merge despite the rules.
    pub can_bypass: bool,
    /// Whether the user may update the branch.
    pub can_update_branch: bool,
    /// The methods the repository allows, in its order of preference.
    pub methods: Vec<crate::MergeMethod>,
    /// The head commit a merge must be for (merging another one is refused).
    pub head_sha: String,
    /// Whether merging when the checks pass is on.
    pub auto_merge: bool,
    /// Whether the repository has a merge queue, and whether the change is in it.
    pub queue: Option<bool>,
    /// Whether the repository lets a change merge once its checks pass (details read before
    /// the source said so had it allowed).
    #[serde(default = "allowed")]
    pub auto_merge_allowed: bool,
    /// The rules the base branch sets for merging, and where the change stands on each (none
    /// when the source cannot say).
    #[serde(default)]
    pub requirements: Vec<MergeRequirement>,
    /// The commit message the source proposes for each method that writes one.
    #[serde(default)]
    pub messages: Vec<MergeMessage>,
    /// Whether merging deletes the source branch by default, when the user may choose.
    #[serde(default)]
    pub delete_branch: Option<bool>,
    /// Whether the user may push to its repository (run its checks again); `None` when the
    /// source does not say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub can_push: Option<bool>,
}

fn allowed() -> bool {
    true
}

/// A rule the base branch sets for merging, and where the change stands on it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MergeRequirement {
    /// The rule.
    pub rule: MergeRule,
    /// Where the change stands on it.
    pub state: RuleState,
}

impl MergeRequirement {
    /// `rule`, in `state`.
    #[must_use]
    pub fn new(rule: MergeRule, state: RuleState) -> Self {
        Self { rule, state }
    }
}

/// A rule a change must follow to merge.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "rule", rename_all = "snake_case")]
pub enum MergeRule {
    /// Approving reviews: how many it has, how many it needs (0: some, the source does not
    /// say how many).
    Approvals {
        /// Approvals given.
        have: u32,
        /// Approvals needed.
        need: u32,
    },
    /// No reviewer asks for changes; who does.
    NoChangesRequested {
        /// Who asks for changes.
        by: Vec<String>,
    },
    /// The checks the branch requires, by name: those that failed, those not done yet.
    RequiredChecks {
        /// How many are required.
        total: u32,
        /// Those that failed.
        failed: Vec<String>,
        /// Those running, queued or not reported yet.
        pending: Vec<String>,
    },
    /// The pipeline must succeed.
    Pipeline,
    /// Every conversation resolved; how many are not.
    ResolvedConversations {
        /// Conversations not resolved.
        unresolved: u32,
    },
    /// Signed commits.
    SignedCommits,
    /// No conflicts with the base branch.
    NoConflicts {
        /// The base branch.
        base: String,
    },
    /// Up to date with the base branch.
    UpToDate {
        /// The base branch.
        base: String,
    },
    /// Another rule, as the source words it.
    Other {
        /// What the source says.
        reason: String,
    },
}

/// Where a change stands on a rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleState {
    /// It follows it.
    Met,
    /// Not yet: something it waits on is running.
    Pending,
    /// It does not.
    Unmet,
}

/// The commit message a source proposes for merging with a method.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MergeMessage {
    /// The method.
    pub method: crate::MergeMethod,
    /// The message: its title, a blank line, its body.
    pub message: String,
}

/// Where a change stands for merging.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", content = "reason", rename_all = "snake_case")]
pub enum MergeStatus {
    /// Ready.
    Clean,
    /// Ready, with failing checks that are not required.
    Unstable,
    /// Blocked, with the reason the source gives.
    Blocked(String),
    /// Behind its base.
    Behind,
    /// In conflict with its base.
    Conflicts,
    /// Still a draft.
    Draft,
    /// The source is still working it out.
    Checking,
}

/// A reviewer's latest review.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Review {
    /// Who reviewed (or is asked to).
    pub reviewer: String,
    /// Their verdict.
    pub state: ReviewState,
    /// Their summary, as written (untrusted).
    pub body: Option<String>,
    /// When.
    pub at: Option<Timestamp>,
    /// The user's: their own review, or a review asked of them, directly or through a team of
    /// theirs.
    #[serde(default)]
    pub mine: bool,
    /// Out of date: given on an earlier head commit (pushed since), or asked again since.
    #[serde(default)]
    pub outdated: bool,
    /// The reviewer's picture, where the source keeps it (a URL); `None` for a team, or when the
    /// source has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar: Option<String>,
}

/// Who reviews a change: the people, each with their latest review, and the approval rules it
/// has to meet where the source has them. A rule is no person: it is never one's review.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reviews {
    /// Each reviewer's latest review.
    pub reviewers: Vec<Review>,
    /// The approval rules that need approvals, met or not.
    #[serde(default)]
    pub rules: Vec<ApprovalRule>,
}

impl Reviews {
    /// Neither a reviewer nor a rule.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.reviewers.is_empty() && self.rules.is_empty()
    }

    /// A review is asked of the user and not given yet: as a reviewer, or as an approver of a
    /// rule not met.
    #[must_use]
    pub fn pending_on_me(&self) -> bool {
        self.reviewers
            .iter()
            .any(|review| review.mine && review.state == ReviewState::Requested)
            || self.rules.iter().any(|rule| rule.asked_of_me && !rule.met)
    }
}

/// The reviewers, no rule.
impl From<Vec<Review>> for Reviews {
    fn from(reviewers: Vec<Review>) -> Self {
        Self {
            reviewers,
            rules: Vec::new(),
        }
    }
}

/// An approval rule a change has to meet: who may approve for it, how far it is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalRule {
    /// Who may approve for it.
    pub kind: ApprovalRuleKind,
    /// How many approvals it needs.
    pub required: u32,
    /// How many it has.
    pub approved: u32,
    /// Met, as the source says (it may be met otherwise than by its count).
    pub met: bool,
    /// The user may approve for it and has not, on a change not theirs.
    #[serde(default)]
    pub asked_of_me: bool,
}

/// Who may approve for an [`ApprovalRule`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ApprovalRuleKind {
    /// Anyone eligible to approve.
    AnyApprover,
    /// The code owners of `paths` (a pattern, as the source's code owners file writes it), of
    /// the file's `section` when it has one.
    CodeOwners {
        /// The paths it covers.
        paths: String,
        /// The code owners file's section, untrusted.
        section: Option<String>,
    },
    /// The approvers the project named the rule for.
    Named {
        /// The rule's name, untrusted.
        name: String,
    },
}

/// A reviewer's verdict.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewState {
    /// Asked, not reviewed yet.
    Requested,
    /// Commented only.
    Commented,
    /// Approved.
    Approved,
    /// Asked for changes.
    ChangesRequested,
    /// Withdrawn.
    Dismissed,
}

/// An item's conversation: its latest comments, and how many there are in all.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Discussion {
    /// The latest comments, oldest first: [`LATEST_COMMENTS`] at most.
    pub comments: Vec<Comment>,
    /// How many comments it has in all, as its source counts them; `None` when the source did not
    /// say.
    pub total: Option<u32>,
}

/// One comment of the conversation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Comment {
    /// Its source's id for it, unique within its item (opaque): what names it, whoever wrote it
    /// and whenever.
    #[serde(default)]
    pub id: String,
    /// Who wrote it.
    pub author: String,
    /// Whether that is a bot.
    pub author_is_bot: bool,
    /// What it says, as written (untrusted).
    pub body: String,
    /// When.
    pub at: Timestamp,
    /// Its author's picture, where the source keeps it (a URL).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar: Option<String>,
    /// A review of a change rather than a comment: its verdict and how many comments on the code
    /// it holds (its body is the review's own words, maybe none).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<CommentReview>,
    /// It is on a line of the code: one of a review's threads has it, by this id. A conversation
    /// has some where its source keeps them there too (GitLab).
    #[serde(default)]
    pub on_code: bool,
}

/// A review as an entry of a change's conversation ([`Comment::review`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommentReview {
    /// What the reviewer said of the change.
    pub state: ReviewState,
    /// How many comments on the code it holds, read on the review.
    pub on_code: u32,
}

/// A related item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Link {
    /// How it relates.
    pub relation: Relation,
    /// Which item.
    pub key: ItemKey,
}

/// How two items relate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Relation {
    /// This change fixes it.
    Fixes,
    /// Merging this change closes it.
    Closes,
    /// Merging it closes this item.
    ClosedBy,
    /// This item blocks it.
    Blocks,
    /// This item is blocked by it.
    BlockedBy,
    /// It is this item's parent.
    Parent,
    /// It is a child of this item.
    Child,
    /// Related.
    Related,
    /// This item follows it up.
    FollowUp,
    /// This item is part of it.
    PartOf,
    /// This change backports it.
    BackportOf,
}

/// How much a change changes, as its source counts it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangeSize {
    /// Lines added.
    pub added: u64,
    /// Lines removed.
    pub removed: u64,
    /// Files touched.
    pub files: u64,
}

/// A short fact about an item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fact {
    /// What it is about, in its source's words: `base`, `priority`, `fix version`.
    pub label: String,
    /// Its value.
    pub value: String,
    /// The branch of a change it names, whatever its label: what Gargouille reads it for
    /// ([`change_branches`]). Left out when it names none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<Branch>,
}

/// A branch of a change a [`Fact`] names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Branch {
    /// The branch the change comes from.
    Head,
    /// The branch it goes into.
    Base,
}

impl Check {
    /// Whether it ended failing: failed, timed out or cancelled.
    #[must_use]
    pub fn failed(&self) -> bool {
        self.status == CheckStatus::Completed
            && matches!(
                self.conclusion,
                Some(CheckConclusion::Failure | CheckConclusion::TimedOut | CheckConclusion::Cancelled)
            )
    }

    /// Running it again: its job, else its whole run; `None` without a run (a commit status).
    #[must_use]
    pub fn rerun(&self) -> Option<crate::Action> {
        Some(crate::Action::Rerun {
            run_id: self.run_id.clone()?,
            job_id: self.job_id.clone(),
        })
    }

    /// Running its run's failed jobs again; `None` without a run.
    #[must_use]
    pub fn rerun_failed(&self) -> Option<crate::Action> {
        Some(crate::Action::RerunFailed {
            run_id: self.run_id.clone()?,
        })
    }
}

/// How many comments a source's details keep at most: the latest. A [`Discussion`]'s total says
/// how many it has.
pub const LATEST_COMMENTS: usize = 50;

/// How many events a source's details keep at most ([`Section::Events`]): the latest.
pub const LATEST_EVENTS: usize = 20;

/// The latest [`LATEST_EVENTS`] of `events`, oldest first, whatever order the source gave them
/// in (events at the same time keep theirs).
#[must_use]
pub fn latest_events(mut events: Vec<SourceEvent>) -> Vec<SourceEvent> {
    events.sort_by_key(|event| event.at);
    let skip = events.len().saturating_sub(LATEST_EVENTS);
    events.drain(..skip);
    events
}

/// Whether every check of `checks` in run `run` has ended: a run's jobs run again once it has.
#[must_use]
pub fn run_ended(checks: &[Check], run: &str) -> bool {
    checks
        .iter()
        .filter(|check| check.run_id.as_deref() == Some(run))
        .all(|check| check.status == CheckStatus::Completed)
}

/// The branches a change's facts name ([`Fact::branch`]): its head and its base, each when known
/// (untrusted). Their labels are the source's words, never read.
#[must_use]
pub fn change_branches(sections: &[Section]) -> (Option<&str>, Option<&str>) {
    let fact = |branch: Branch| {
        sections.iter().find_map(|section| match section {
            Section::Facts(facts) => facts
                .iter()
                .find(|fact| fact.branch == Some(branch))
                .map(|fact| fact.value.as_str()),
            _ => None,
        })
    };
    (fact(Branch::Head), fact(Branch::Base))
}

/// What a source may offer to run again among `sections`' checks, once each, nothing of a run
/// still running: each failed run's failed jobs, then each check (its job, else its run).
#[must_use]
pub fn reruns(sections: &[Section]) -> (Vec<crate::Action>, Vec<crate::Action>) {
    let (mut failed, mut each) = (Vec::new(), Vec::new());
    for section in sections {
        let Section::Checks(checks) = section else { continue };
        let ended = |check: &&Check| check.run_id.as_deref().is_some_and(|run| run_ended(checks, run));
        for check in checks.iter().filter(ended) {
            if let Some(action) = check
                .rerun_failed()
                .filter(|action| check.failed() && !failed.contains(action))
            {
                failed.push(action);
            }
            if let Some(action) = check.rerun().filter(|action| !each.contains(action)) {
                each.push(action);
            }
        }
    }
    (failed, each)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(at: i64, what: Happened) -> SourceEvent {
        SourceEvent {
            actor: "ada".into(),
            by_me: false,
            at: Timestamp(at),
            what,
        }
    }

    #[test]
    fn the_latest_events_are_kept_oldest_first() {
        let events: Vec<SourceEvent> = (0..30)
            .rev()
            .map(|at| event(at, Happened::Pushed { commits: 1 }))
            .collect();
        let kept = latest_events(events);
        assert_eq!(kept.len(), LATEST_EVENTS);
        assert_eq!(kept.first().map(|event| event.at), Some(Timestamp(10)));
        assert_eq!(kept.last().map(|event| event.at), Some(Timestamp(29)));
    }

    #[test]
    fn an_event_is_the_act_the_user_did_in_gargouille_when_it_is_the_same() {
        use crate::UserAction;
        let approved = Happened::Reviewed {
            verdict: ReviewState::Approved,
        };
        assert!(approved.is_act(&UserAction::Approved));
        assert!(!approved.is_act(&UserAction::RequestedChanges));
        assert!(Happened::Merged.is_act(&UserAction::Merged {
            into: Some("main".into())
        }));
        assert!(Happened::MarkedReady.is_act(&UserAction::MarkedReady));
        assert!(Happened::Closed.is_act(&UserAction::Closed));
        let moved = Happened::Moved {
            from: "To Do".into(),
            to: "In Progress".into(),
        };
        assert!(moved.is_act(&UserAction::Moved {
            to: "In Progress".into()
        }));
        assert!(!moved.is_act(&UserAction::Moved { to: "Done".into() }));
        assert!(!Happened::Pushed { commits: 1 }.is_act(&UserAction::UpdatedBranch));
    }

    #[test]
    fn events_read_back_as_written() {
        let section = Section::Events(vec![
            event(
                1,
                Happened::ReviewRequested {
                    reviewer: "me".into(),
                    of_me: true,
                },
            ),
            event(
                2,
                Happened::Reviewed {
                    verdict: ReviewState::Approved,
                },
            ),
            event(
                3,
                Happened::Moved {
                    from: "To Do".into(),
                    to: "In Progress".into(),
                },
            ),
        ]);
        let json = serde_json::to_value(&section).unwrap();
        assert_eq!(json["section"], "events");
        assert_eq!(json["data"][0]["what"]["event"], "review_requested");
        let read: Section = serde_json::from_value(json).unwrap();
        assert_eq!(read, section);
    }

    #[test]
    fn people_stored_before_avatars_still_read_without_one() {
        let review: Review =
            serde_json::from_str(r#"{"reviewer":"octocat","state":"approved","body":null,"at":null}"#).unwrap();
        assert_eq!(review.avatar, None);
        let comment: Comment =
            serde_json::from_str(r#"{"author":"octocat","author_is_bot":false,"body":"hi","at":1}"#).unwrap();
        assert_eq!(comment.avatar, None);
        let with = Comment {
            avatar: Some("https://avatars.example/u/1".into()),
            ..comment
        };
        let read: Comment = serde_json::from_value(serde_json::to_value(&with).unwrap()).unwrap();
        assert_eq!(read, with);
    }

    #[test]
    fn a_run_is_run_again_once_it_ended_each_once() {
        let check = |run: Option<&str>, job: Option<&str>, status, conclusion| Check {
            name: "c".into(),
            status,
            conclusion,
            url: None,
            run_id: run.map(Into::into),
            job_id: job.map(Into::into),
            started_at: None,
            completed_at: None,
            steps: Vec::new(),
        };
        let done = CheckStatus::Completed;
        let sections = [Section::Checks(vec![
            check(Some("1"), Some("11"), done, Some(CheckConclusion::Failure)),
            check(Some("1"), Some("12"), CheckStatus::InProgress, None),
            check(Some("2"), None, done, Some(CheckConclusion::TimedOut)),
            check(Some("2"), None, done, Some(CheckConclusion::Failure)),
            check(Some("3"), Some("31"), done, Some(CheckConclusion::Success)),
            check(None, None, done, Some(CheckConclusion::Failure)),
        ])];
        let (failed, each) = reruns(&sections);
        assert_eq!(failed, [crate::Action::RerunFailed { run_id: "2".into() }]);
        assert_eq!(
            each,
            [
                crate::Action::Rerun {
                    run_id: "2".into(),
                    job_id: None
                },
                crate::Action::Rerun {
                    run_id: "3".into(),
                    job_id: Some("31".into())
                },
            ],
            "run 1 still runs; a commit status has no run"
        );
    }

    #[test]
    fn a_discussion_serializes_its_latest_comments_and_its_total() {
        let section = Section::Discussion(Discussion {
            comments: Vec::new(),
            total: Some(7),
        });
        let json = serde_json::to_value(&section).unwrap();
        assert_eq!(
            json,
            serde_json::json!({"section": "discussion", "data": {"comments": [], "total": 7}})
        );
        assert_eq!(serde_json::from_value::<Section>(json).unwrap(), section);
    }

    #[test]
    fn a_changes_branches_are_the_facts_naming_them_whatever_their_labels() {
        let fact = |label: &str, value: &str, branch| Fact {
            label: label.into(),
            value: value.into(),
            branch,
        };
        let sections = [Section::Facts(vec![
            // A label alone names no branch.
            fact("base", "release", None),
            fact("Source branch", "cache", Some(Branch::Head)),
            fact("Target branch", "main", Some(Branch::Base)),
        ])];
        assert_eq!(change_branches(&sections), (Some("cache"), Some("main")));
        assert_eq!(change_branches(&[]), (None, None));
        // Cached before branches were said: none, the label not read.
        let old: Fact = serde_json::from_str(r#"{"label":"base","value":"main"}"#).unwrap();
        assert_eq!(old.branch, None);
        assert!(serde_json::to_value(&old).unwrap().get("branch").is_none());
    }

    #[test]
    fn sections_serialize_with_their_name() {
        let section = Section::Facts(vec![Fact {
            label: "base".into(),
            value: "main".into(),
            branch: None,
        }]);
        let json = serde_json::to_value(&section).unwrap();
        assert_eq!(json["section"], "facts");
        assert_eq!(serde_json::from_value::<Section>(json).unwrap(), section);
    }

    #[test]
    fn a_changes_size_serializes_as_numbers() {
        let section = Section::Changes(ChangeSize {
            added: 145,
            removed: 26,
            files: 5,
        });
        let json = serde_json::to_value(&section).unwrap();
        assert_eq!(
            json,
            serde_json::json!({"section": "changes", "data": {"added": 145, "removed": 26, "files": 5}})
        );
        assert_eq!(serde_json::from_value::<Section>(json).unwrap(), section);
    }

    #[test]
    fn details_cached_before_the_merge_rules_were_read_still_read() {
        let json = serde_json::json!({
            "status": {"status": "clean"}, "can_merge": true, "can_bypass": false,
            "can_update_branch": false, "methods": ["squash"], "head_sha": "abc",
            "auto_merge": false, "queue": null
        });
        let merge: Mergeability = serde_json::from_value(json).unwrap();
        assert!(merge.requirements.is_empty() && merge.messages.is_empty());
        assert_eq!(merge.delete_branch, None);
    }

    #[test]
    fn a_requirement_serializes_with_its_rule() {
        let requirement = MergeRequirement::new(MergeRule::Approvals { have: 1, need: 2 }, RuleState::Unmet);
        let json = serde_json::to_value(&requirement).unwrap();
        assert_eq!(
            json,
            serde_json::json!({"rule": {"rule": "approvals", "have": 1, "need": 2}, "state": "unmet"})
        );
        assert_eq!(serde_json::from_value::<MergeRequirement>(json).unwrap(), requirement);
    }

    #[test]
    fn a_blocked_merge_keeps_its_reason() {
        let json = serde_json::to_value(MergeStatus::Blocked("review required".into())).unwrap();
        assert_eq!(
            json,
            serde_json::json!({"status": "blocked", "reason": "review required"})
        );
    }
}
