//! An item's sections as the design system draws them: each [`Section`] mapped once to the
//! words and states its components take ([`Part`]), then drawn with them.
//!
//! What the source wrote (descriptions, comments) is untrusted: anyone may write it. It shows as
//! the design system's safe [`Markdown`]: a link opens only on the web, an image is its words and
//! is never fetched, HTML is the text written, an item it names is a live chip. Nothing in it is
//! followed or run.

use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;

use gargouille_engine::{CommentFold, Engine};
use gargouille_model::{
    ApprovalRule, ApprovalRuleKind, ChangeSize, Check, CheckConclusion, CheckStatus, Comment, Fact, ItemKey, ItemState,
    ItemType, Link, MergeRequirement, MergeRule, MergeStatus, Mergeability, Relation, Review, Reviews, RuleState,
    Section, Timestamp,
};
use gargouille_ui::theme::ActiveColors as _;
use gargouille_ui::tokens::{ControlSize, Space, Typography, TypographyExt as _};
use gargouille_ui::{
    Button, ButtonVariant, CheckRow, CheckState, Collapsible, DescriptionList, IconName, ImageLoader, Item, ItemGroup,
    ItemIcon, ItemSize, Label, Markdown, Menu, MenuItem, MergeBox, RelativeTime, ReviewState, Reviewer, Segment,
    TextLink,
};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, ElementId, Role, SharedString, TestSupportExt as _, div};

use super::actions::{ActionShown, CheckMenu, Entry};
use super::pointed::Mark;
use crate::common::links::web_url;
use crate::common::words::{full_time, short_time, text};
use crate::config::app_settings::DiscussionOrder;
use crate::parts::images::preview::{Gallery, Shows};

/// The description lines shown (blank ones aside); the rest is in the browser.
const DESCRIPTION_LINES: usize = 40;

/// The lines of a comment shown (blank ones aside): the whole discussion is laid out at once, and
/// anyone may write anything in it. One a link points at shows whole; the rest of the others is in
/// the browser.
const COMMENT_LINES: usize = 20;

/// The local files of the pictures kept, by the URL their source names
/// ([`ItemView::avatars`](gargouille_engine::ItemView::avatars)).
pub(crate) type Avatars = std::collections::HashMap<String, std::path::PathBuf>;

/// The local file of the picture at `url`, once kept: what an avatar takes.
pub(crate) fn avatar(url: Option<&str>, avatars: &Avatars) -> Option<Arc<Path>> {
    avatars.get(url?).map(|path| Arc::from(path.as_path()))
}

/// A section, in the words and states its components take.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Part {
    /// Its checks, in the source's order.
    Checks(Vec<CheckShown>),
    /// Whether it can merge.
    Merge(MergeShown),
    /// Its reviewers.
    Reviews(Vec<ReviewShown>),
    /// The approval rules it has to meet.
    Rules(Vec<ReviewShown>),
    /// Its conversation, oldest first as its source gives it (drawn newest first).
    Discussion(Vec<CommentShown>),
    /// The items it names.
    Links(Vec<LinkShown>),
    /// Names and values.
    Facts(Vec<(SharedString, FactValue)>),
    /// Its description, in Markdown as written, and the item its references are read against.
    Description(SharedString, ItemKey),
}

impl Part {
    /// Where it goes in the margin, as a forge's page reads: what it is, whether it can merge
    /// and why, who reviews it and the rules it has to meet, its facts, then what was said.
    fn rank(&self) -> u8 {
        match self {
            Self::Description(..) => 0,
            Self::Merge(_) => 1,
            Self::Checks(_) => 2,
            Self::Reviews(_) => 3,
            Self::Rules(_) => 4,
            Self::Facts(_) => 5,
            Self::Discussion(_) => 6,
            Self::Links(_) => 7,
        }
    }

    /// Whether it holds nothing: an empty section is not shown at all.
    pub(crate) fn is_empty(&self) -> bool {
        match self {
            Self::Checks(checks) => checks.is_empty(),
            Self::Merge(_) => false,
            Self::Reviews(reviews) | Self::Rules(reviews) => reviews.is_empty(),
            Self::Discussion(comments) => comments.is_empty(),
            Self::Links(links) => links.is_empty(),
            Self::Facts(facts) => facts.is_empty(),
            Self::Description(text, _) => text.is_empty(),
        }
    }
}

/// A fact's value, as the details show it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum FactValue {
    /// Words.
    Text(SharedString),
    /// How much a change changes: lines added (green), removed (red), in how many files.
    Changes(ChangeSize),
}

/// A check, as a [`CheckRow`] takes it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct CheckShown {
    pub(crate) name: SharedString,
    pub(crate) state: CheckState,
    /// Its state in words: "failed".
    pub(crate) word: SharedString,
    /// How long it ran, or its state while it has not ended.
    pub(crate) detail: SharedString,
    pub(crate) url: Option<SharedString>,
    /// Its steps, when its source said them.
    pub(crate) steps: Vec<Segment>,
    /// Whether its row moves with time: it says how long it has run.
    pub(crate) ticks: bool,
    /// What its menu offers to do with it, once its source's actions are known.
    pub(crate) menu: Option<CheckMenu>,
}

/// A merge box: its state, title and why, and what it waits on.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct MergeShown {
    pub(crate) state: CheckState,
    pub(crate) title: SharedString,
    pub(crate) description: Option<SharedString>,
    pub(crate) requirements: Vec<(CheckState, SharedString)>,
}

/// A reviewer, as a [`Reviewer`] takes them.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ReviewShown {
    pub(crate) name: SharedString,
    /// Their picture's local file, once kept; their initials until then (none for a rule).
    pub(crate) avatar: Option<Arc<Path>>,
    /// Said after the name, quieter: how many approvals a rule needs.
    pub(crate) note: Option<SharedString>,
    pub(crate) state: ReviewState,
    pub(crate) word: SharedString,
}

/// A comment, as a [`gargouille_ui::Comment`] takes it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct CommentShown {
    /// Its source's id: what folding or opening it names.
    pub(crate) id: String,
    pub(crate) author: SharedString,
    /// Its author's picture's local file, once kept; their initials until then.
    pub(crate) avatar: Option<Arc<Path>>,
    pub(crate) bot: bool,
    /// Drawn folded to one line: as the user left it, else a bot's.
    pub(crate) folded: bool,
    /// Its first line, as plain text: what it shows folded.
    pub(crate) excerpt: SharedString,
    pub(crate) time: TimeShown,
    /// Its words, in Markdown as written.
    pub(crate) body: SharedString,
    /// The item it is on: its references are read against it.
    pub(crate) home: ItemKey,
    /// When it was said: the ones said after what the user saw wait.
    pub(crate) at: Timestamp,
    /// A review rather than a comment: its verdict and its comments on the code.
    pub(crate) review: Option<ReviewNote>,
}

/// What a review in the Discussion says besides its words.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ReviewNote {
    /// Its verdict, in words ("approved these changes"), when it is more than a comment.
    pub(crate) verdict: Option<SharedString>,
    /// How many comments on the code it holds: the review shows them.
    pub(crate) on_code: u32,
}

/// A linked item: its kind, its reference, how it relates.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct LinkShown {
    pub(crate) item_type: ItemType,
    pub(crate) reference: SharedString,
    pub(crate) relation: SharedString,
}

/// A time, short and in full, as a [`RelativeTime`] takes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TimeShown {
    pub(crate) short: SharedString,
    pub(crate) full: SharedString,
}

impl TimeShown {
    /// `at`, seen at `now`.
    pub(crate) fn new(at: Timestamp, now: Timestamp) -> Self {
        Self {
            short: short_time(at, now),
            full: full_time(at),
        }
    }

    pub(crate) fn element(&self, id: impl Into<ElementId>) -> RelativeTime {
        RelativeTime::new(id, self.short.clone(), self.full.clone())
    }
}

/// `sections` of the item `home` in the words their components take, seen at `now`, its
/// comments folded or open as `folds` says; the empty ones left out.
pub(crate) fn parts(
    sections: &[Section],
    home: &ItemKey,
    folds: Folds<'_>,
    engine: &Engine,
    avatars: &Avatars,
    now: Timestamp,
) -> Vec<Part> {
    let checks = sections.iter().find_map(|section| match section {
        Section::Checks(checks) => Some(checks.as_slice()),
        _ => None,
    });
    let reviews = sections.iter().find_map(|section| match section {
        Section::Reviews(reviews) => Some(reviews),
        _ => None,
    });
    let mut parts: Vec<Part> = sections
        .iter()
        .flat_map(|section| match section {
            Section::Checks(checks) => vec![Part::Checks(
                checks.iter().map(|check| check_shown(check, now)).collect(),
            )],
            Section::Merge(merge) => vec![Part::Merge(merge_shown(merge, checks, reviews))],
            Section::Reviews(reviews) => reviews_parts(reviews, avatars).into(),
            Section::Discussion(discussion) => vec![Part::Discussion(
                discussion
                    .comments
                    .iter()
                    .map(|comment| comment_shown(comment, home, folds, now, avatars))
                    .collect(),
            )],
            Section::Links(links) => vec![Part::Links(links.iter().map(|link| link_shown(link, engine)).collect())],
            Section::Facts(facts) => vec![Part::Facts(facts.iter().map(fact_shown).collect())],
            Section::Description(text) => vec![Part::Description(cut(text, DESCRIPTION_LINES).into(), home.clone())],
            // Where it may move is offered by its actions, not shown as a section; how much a
            // change changes is among its facts, below; what happened to it leads its timeline.
            Section::Transitions(_)
            | Section::Changes(_)
            | Section::Events(_)
            | Section::Stack(_)
            | Section::InStack(_) => Vec::new(),
        })
        .filter(|part| !part.is_empty())
        .collect();
    let changes = sections.iter().find_map(|section| match section {
        Section::Changes(size) => Some((text("item.changes"), FactValue::Changes(*size))),
        _ => None,
    });
    if let Some(changes) = changes {
        match parts.iter_mut().find_map(|part| match part {
            Part::Facts(facts) => Some(facts),
            _ => None,
        }) {
            // The first fact, as the mockup has it.
            Some(facts) => facts.insert(0, changes),
            None => parts.push(Part::Facts(vec![changes])),
        }
    }
    // Stable: two sections of a kind keep the source's order.
    parts.sort_by_key(Part::rank);
    parts
}

/// A check's state: queued and running are pending; cancelled and neutral read as skipped;
/// failed, timed out, or ended without saying how, as failed.
pub(crate) fn check_state(status: CheckStatus, conclusion: Option<CheckConclusion>) -> CheckState {
    match (status, conclusion) {
        (CheckStatus::Queued | CheckStatus::InProgress, _) => CheckState::Pending,
        (CheckStatus::Completed, Some(CheckConclusion::Success)) => CheckState::Success,
        (
            CheckStatus::Completed,
            Some(CheckConclusion::Skipped | CheckConclusion::Neutral | CheckConclusion::Cancelled),
        ) => CheckState::Skipped,
        (CheckStatus::Completed, Some(CheckConclusion::Failure | CheckConclusion::TimedOut) | None) => {
            CheckState::Failure
        }
    }
}

/// A check's state in a word.
fn check_word(status: CheckStatus, conclusion: Option<CheckConclusion>) -> SharedString {
    text(match (status, conclusion) {
        (CheckStatus::Queued, _) => "check.queued",
        (CheckStatus::InProgress, _) => "check.running",
        (CheckStatus::Completed, Some(CheckConclusion::Success)) => "check.success",
        (CheckStatus::Completed, Some(CheckConclusion::Skipped | CheckConclusion::Neutral)) => "check.skipped",
        (CheckStatus::Completed, Some(CheckConclusion::Cancelled)) => "check.cancelled",
        (CheckStatus::Completed, _) => "check.failure",
    })
}

/// A check as its row shows it at `now`: how long it ran; while it runs, the step it is at (or
/// that it runs) and for how long, and its steps as a bar when the source said them.
fn check_shown(check: &Check, now: Timestamp) -> CheckShown {
    let word = check_word(check.status, check.conclusion);
    let ran = check
        .started_at
        .zip(check.completed_at)
        .map(|(started, completed)| duration(completed.0 - started.0));
    let running = (check.status == CheckStatus::InProgress)
        .then_some(check.started_at)
        .flatten()
        .map(|started| {
            let at = check
                .steps
                .iter()
                .find(|step| step.status == CheckStatus::InProgress)
                .map_or_else(|| word.to_string(), |step| step.name.clone());
            SharedString::from(format!("{at} · {}", duration(now.0 - started.0)))
        });
    let ticks = running.is_some();
    CheckShown {
        name: check.name.clone().into(),
        state: check_state(check.status, check.conclusion),
        detail: running.or(ran).unwrap_or_else(|| word.clone()),
        word,
        url: check.url.as_deref().and_then(web_url),
        steps: check.steps.iter().map(segment).collect(),
        ticks,
        menu: None,
    }
}

/// Whether something `parts` show moves with time: a check saying how long it has run.
pub(crate) fn ticks(parts: &[Part]) -> bool {
    parts
        .iter()
        .any(|part| matches!(part, Part::Checks(checks) if checks.iter().any(|check| check.ticks)))
}

/// A step as a segment of its check's bar. How long a step usually takes is not known: one
/// running fills its segment.
fn segment(step: &gargouille_model::CheckStep) -> Segment {
    match (step.status, step.conclusion) {
        (CheckStatus::Queued, _) => Segment::Waiting,
        (CheckStatus::InProgress, _) => Segment::Running(1.0),
        (CheckStatus::Completed, Some(CheckConclusion::Success | CheckConclusion::Neutral)) => Segment::Passed,
        (CheckStatus::Completed, Some(CheckConclusion::Skipped | CheckConclusion::Cancelled)) => Segment::Skipped,
        (CheckStatus::Completed, _) => Segment::Failed,
    }
}

/// How long something ran: "45s", "6m 03s", "1h 05m".
pub(crate) fn duration(millis: i64) -> SharedString {
    let seconds = millis.max(0) / 1000;
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}h {minutes:02}m").into()
    } else if minutes > 0 {
        format!("{minutes}m {seconds:02}s").into()
    } else {
        format!("{seconds}s").into()
    }
}

/// A review's verdict, as a reviewer's state.
pub(crate) fn review_state(state: gargouille_model::ReviewState) -> ReviewState {
    use gargouille_model::ReviewState as Verdict;
    match state {
        Verdict::Requested => ReviewState::Pending,
        Verdict::Commented => ReviewState::Commented,
        Verdict::Approved => ReviewState::Approved,
        Verdict::ChangesRequested => ReviewState::ChangesRequested,
        Verdict::Dismissed => ReviewState::Dismissed,
    }
}

fn review_word(state: gargouille_model::ReviewState) -> SharedString {
    use gargouille_model::ReviewState as Verdict;
    text(match state {
        Verdict::Requested => "review.requested",
        Verdict::Commented => "review.commented",
        Verdict::Approved => "review.approved",
        Verdict::ChangesRequested => "review.changes_requested",
        Verdict::Dismissed => "review.dismissed",
    })
}

fn review_shown(review: &Review, avatars: &Avatars) -> ReviewShown {
    ReviewShown {
        name: review.reviewer.clone().into(),
        avatar: avatar(review.avatar.as_deref(), avatars),
        note: None,
        state: review_state(review.state),
        word: review_word(review.state),
    }
}

/// `reviews` as two sections: the people, then the approval rules.
fn reviews_parts(reviews: &Reviews, avatars: &Avatars) -> [Part; 2] {
    [
        Part::Reviews(
            reviews
                .reviewers
                .iter()
                .map(|review| review_shown(review, avatars))
                .collect(),
        ),
        Part::Rules(reviews.rules.iter().map(rule_shown).collect()),
    ]
}

/// An approval rule as a reviewer row: who may approve for it, how many approvals it has of
/// those it needs, met or waiting.
fn rule_shown(rule: &ApprovalRule) -> ReviewShown {
    let name: SharedString = match &rule.kind {
        ApprovalRuleKind::AnyApprover => text("review.rule.any_approver"),
        ApprovalRuleKind::CodeOwners { paths, section: None } => {
            rust_i18n::t!("review.rule.code_owners", paths = paths.as_str())
                .into_owned()
                .into()
        }
        ApprovalRuleKind::CodeOwners {
            paths,
            section: Some(section),
        } => rust_i18n::t!(
            "review.rule.code_owners_of_section",
            paths = paths.as_str(),
            section = section.as_str()
        )
        .into_owned()
        .into(),
        ApprovalRuleKind::Named { name } => name.clone().into(),
    };
    let note = rust_i18n::t!(
        "review.rule.approvals",
        approved = rule.approved,
        required = rule.required
    );
    let (state, word) = if rule.met {
        (ReviewState::Approved, text("review.approved"))
    } else {
        (ReviewState::Pending, text("review.rule.waiting"))
    };
    ReviewShown {
        name,
        avatar: None,
        note: Some(note.into_owned().into()),
        state,
        word,
    }
}

/// Where a merge stands, as a merge box's state and title: ready (even with failing checks
/// that are not required) is success; a draft is skipped; checking is pending; blocked,
/// behind and in conflict are failures.
pub(crate) fn merge_state(status: &MergeStatus) -> (CheckState, SharedString) {
    match status {
        MergeStatus::Clean => (CheckState::Success, text("merge.clean")),
        MergeStatus::Unstable => (CheckState::Success, text("merge.unstable")),
        MergeStatus::Blocked(_) => (CheckState::Failure, text("merge.blocked")),
        MergeStatus::Behind => (CheckState::Failure, text("merge.behind")),
        MergeStatus::Conflicts => (CheckState::Failure, text("merge.conflicts")),
        MergeStatus::Draft => (CheckState::Skipped, text("merge.draft")),
        MergeStatus::Checking => (CheckState::Pending, text("merge.checking")),
    }
}

/// The merge box: its state, the source's reason, and what it waits on (the checks, the
/// reviews) when the item has them.
pub(crate) fn merge_shown(merge: &Mergeability, checks: Option<&[Check]>, reviews: Option<&Reviews>) -> MergeShown {
    let (state, title) = merge_state(&merge.status);
    let description = match &merge.status {
        _ if merge.queue == Some(true) => Some(text("merge.in_queue")),
        MergeStatus::Blocked(reason) if !reason.trim().is_empty() => Some(reason.clone().into()),
        _ => None,
    };
    let mut requirements = Vec::new();
    if merge.requirements.is_empty() {
        // The source says no rules: what the item has stands for them.
        if let Some(checks) = checks.filter(|checks| !checks.is_empty()) {
            requirements.push(checks_requirement(checks));
        }
        requirements.extend(reviews.and_then(reviews_requirement));
    } else {
        requirements.extend(merge.requirements.iter().map(requirement_shown));
    }
    MergeShown {
        state,
        title,
        description,
        requirements,
    }
}

/// A rule of the base branch as a line of the merge box: what it asks, in the state the change
/// is in on it.
fn requirement_shown(requirement: &MergeRequirement) -> (CheckState, SharedString) {
    let state = match requirement.state {
        RuleState::Met => CheckState::Success,
        RuleState::Pending => CheckState::Pending,
        RuleState::Unmet => CheckState::Failure,
    };
    let met = requirement.state == RuleState::Met;
    let line = match &requirement.rule {
        MergeRule::Approvals { have, need: 0 } if met => {
            rust_i18n::t!("merge.requirement.approved", count = have).into_owned()
        }
        MergeRule::Approvals { need: 0, .. } => rust_i18n::t!("merge.rule.review_required").into_owned(),
        MergeRule::Approvals { have, need } => {
            rust_i18n::t!("merge.rule.approvals", have = have, need = need).into_owned()
        }
        MergeRule::NoChangesRequested { by } if by.is_empty() || met => rust_i18n::t!(if met {
            "merge.rule.no_changes_requested"
        } else {
            "merge.requirement.changes_requested"
        })
        .into_owned(),
        MergeRule::NoChangesRequested { by } => {
            rust_i18n::t!("merge.rule.changes_requested_by", who = by.join(", ")).into_owned()
        }
        MergeRule::RequiredChecks { failed, pending, .. } => required_checks_line(failed, pending),
        MergeRule::Pipeline => rust_i18n::t!(match requirement.state {
            RuleState::Met => "merge.rule.pipeline_passed",
            RuleState::Pending => "merge.rule.pipeline_running",
            RuleState::Unmet => "merge.rule.pipeline_must_pass",
        })
        .into_owned(),
        MergeRule::ResolvedConversations { .. } if met => {
            rust_i18n::t!("merge.rule.conversations_resolved").into_owned()
        }
        MergeRule::ResolvedConversations { unresolved: 0 } => {
            rust_i18n::t!("merge.rule.conversations_some").into_owned()
        }
        MergeRule::ResolvedConversations { unresolved } => {
            rust_i18n::t!("merge.rule.conversations", count = unresolved).into_owned()
        }
        MergeRule::SignedCommits => rust_i18n::t!(if met {
            "merge.rule.signed"
        } else {
            "merge.rule.must_be_signed"
        })
        .into_owned(),
        MergeRule::NoConflicts { base } => rust_i18n::t!(
            if met {
                "merge.rule.no_conflicts"
            } else {
                "merge.rule.conflicts"
            },
            base = base
        )
        .into_owned(),
        MergeRule::UpToDate { base } => rust_i18n::t!(
            if met {
                "merge.rule.up_to_date"
            } else {
                "merge.rule.behind"
            },
            base = base
        )
        .into_owned(),
        MergeRule::Other { reason } => reason.clone(),
    };
    (state, line.into())
}

/// The required checks: those that failed by name, and how many are not done yet.
fn required_checks_line(failed: &[String], pending: &[String]) -> String {
    match (failed.is_empty(), pending.is_empty()) {
        (true, true) => rust_i18n::t!("merge.rule.required_checks_passed").into_owned(),
        (true, false) => rust_i18n::t!("merge.rule.required_checks_running", count = pending.len()).into_owned(),
        (false, true) => rust_i18n::t!("merge.rule.required_checks_failed", names = failed.join(", ")).into_owned(),
        (false, false) => rust_i18n::t!(
            "merge.rule.required_checks_failed_running",
            names = failed.join(", "),
            count = pending.len()
        )
        .into_owned(),
    }
}

fn checks_requirement(checks: &[Check]) -> (CheckState, SharedString) {
    let count = |wanted: CheckState| {
        checks
            .iter()
            .filter(|check| check_state(check.status, check.conclusion) == wanted)
            .count()
    };
    let (failed, running) = (count(CheckState::Failure), count(CheckState::Pending));
    if failed > 0 {
        let line = rust_i18n::t!("merge.requirement.checks_failed", count = failed);
        (CheckState::Failure, line.into_owned().into())
    } else if running > 0 {
        let line = rust_i18n::t!("merge.requirement.checks_running", count = running);
        (CheckState::Pending, line.into_owned().into())
    } else {
        (CheckState::Success, text("merge.requirement.checks_passed"))
    }
}

/// What the reviews ask of a merge: changes, else approvals, else a review asked for; nothing
/// when they are only comments or dismissed.
fn reviews_requirement(reviews: &Reviews) -> Option<(CheckState, SharedString)> {
    use gargouille_model::ReviewState as Verdict;
    let count = |wanted: Verdict| reviews.reviewers.iter().filter(|review| review.state == wanted).count();
    let (changes, approved) = (count(Verdict::ChangesRequested), count(Verdict::Approved));
    // A rule not met waits for a review as a reviewer asked does; a rule met is no one's
    // approval.
    let waiting = count(Verdict::Requested) > 0 || reviews.rules.iter().any(|rule| !rule.met);
    if changes > 0 {
        Some((CheckState::Failure, text("merge.requirement.changes_requested")))
    } else if approved > 0 {
        let line = rust_i18n::t!("merge.requirement.approved", count = approved);
        Some((CheckState::Success, line.into_owned().into()))
    } else if waiting {
        Some((CheckState::Pending, text("merge.requirement.review_pending")))
    } else {
        None
    }
}

/// Which comments are folded and which open.
#[derive(Clone, Copy)]
pub(crate) struct Folds<'a> {
    /// Those the user folded or opened, as kept.
    pub(crate) kept: &'a [CommentFold],
    /// Those links opened here, by id: open whatever is kept.
    pub(crate) opened: &'a HashSet<String>,
    /// The one shown whole, by id: the last a link pointed at.
    pub(crate) whole: Option<&'a str>,
}

/// `comment` as drawn: open when a link opened it, else folded or open as the user left it, a bot's
/// folded otherwise; cut, but the one shown whole.
fn comment_shown(
    comment: &Comment,
    home: &ItemKey,
    folds: Folds<'_>,
    now: Timestamp,
    avatars: &Avatars,
) -> CommentShown {
    let folded = !folds.opened.contains(&comment.id)
        && folds
            .kept
            .iter()
            .find(|fold| fold.comment == comment.id)
            .map_or(comment.author_is_bot, |fold| fold.folded);
    let lines = if folds.whole == Some(comment.id.as_str()) {
        usize::MAX
    } else {
        COMMENT_LINES
    };
    let review = comment.review.map(|review| ReviewNote {
        verdict: match review.state {
            gargouille_model::ReviewState::Approved => Some(text("comment.review.approved")),
            gargouille_model::ReviewState::ChangesRequested => Some(text("comment.review.changes_requested")),
            gargouille_model::ReviewState::Dismissed => Some(text("comment.review.dismissed")),
            gargouille_model::ReviewState::Commented | gargouille_model::ReviewState::Requested => None,
        },
        on_code: review.on_code,
    });
    let excerpt = gargouille_ui::Markdown::excerpt(&comment.body);
    // Folded, a review without words says what it is.
    let excerpt = match &review {
        Some(note) if excerpt.trim().is_empty() => note
            .verdict
            .iter()
            .map(SharedString::to_string)
            .chain((note.on_code > 0).then(|| on_code_said(note.on_code)))
            .collect::<Vec<_>>()
            .join(" · ")
            .into(),
        _ => excerpt,
    };
    CommentShown {
        id: comment.id.clone(),
        author: comment.author.clone().into(),
        avatar: avatar(comment.avatar.as_deref(), avatars),
        bot: comment.author_is_bot,
        folded,
        excerpt,
        time: TimeShown::new(comment.at, now),
        body: cut(&comment.body, lines).into(),
        home: home.clone(),
        at: comment.at,
        review,
    }
}

fn link_shown(link: &Link, engine: &Engine) -> LinkShown {
    LinkShown {
        item_type: link.key.item_type(),
        reference: engine.reference(&link.key).into(),
        relation: relation_word(link.relation),
    }
}

/// How the linked item relates to the item shown, as its row reads after its reference:
/// worded from the linked item's side ("#12 closes this" for an issue a change closes), as a
/// [`Relation`] is said from the shown item's side ([`Relation::ClosedBy`]).
pub(crate) fn relation_word(relation: Relation) -> SharedString {
    text(match relation {
        Relation::Fixes => "relation.fixes",
        Relation::Closes => "relation.closes",
        Relation::ClosedBy => "relation.closed_by",
        Relation::Blocks => "relation.blocks",
        Relation::BlockedBy => "relation.blocked_by",
        Relation::Parent => "relation.parent",
        Relation::Child => "relation.child",
        Relation::Related => "relation.related",
        Relation::FollowUp => "relation.follow_up",
        Relation::PartOf => "relation.part_of",
        Relation::BackportOf => "relation.backport_of",
    })
}

/// A fact, its name starting with a capital: "base" is "Base".
fn fact_shown(fact: &Fact) -> (SharedString, FactValue) {
    let mut chars = fact.label.chars();
    let name: String = chars
        .next()
        .map_or_else(String::new, |first| first.to_uppercase().chain(chars).collect());
    (name.into(), FactValue::Text(fact.value.clone().into()))
}

/// `text` as written, up to its `most`th line that is not blank: the blank lines around it are
/// left out (only blank, it is empty), a run of them between two lines is one, a paragraph's
/// break, as Markdown reads it. In a fenced code block, a blank line is the code's: kept, and
/// counted as a line. Untrusted: thousands of blank lines cost nothing, shown or quoted.
fn cut(text: &str, most: usize) -> String {
    let blank = |line: &str| line.trim().is_empty();
    let mut lines: Vec<&str> = Vec::new();
    let (mut written, mut fenced) = (0, false);
    for line in text.lines() {
        let empty = blank(line);
        if empty && !fenced && lines.last().is_none_or(|last| blank(last)) {
            // Before the first line, or after a blank one: nothing more to say.
            continue;
        }
        if !empty || fenced {
            written += 1;
            if written > most {
                break;
            }
        }
        // A line opening or closing a fence: three backticks or tildes (approximate, and cheap).
        let marker = line.trim_start();
        if marker.starts_with("```") || marker.starts_with("~~~") {
            fenced = !fenced;
        }
        // A paragraph's break is an empty line, whatever spaces it was written with.
        lines.push(if empty && !fenced { "" } else { line });
    }
    // Blank lines at the end are left out, but for a fence cut open: they are its code.
    while !fenced && lines.last().is_some_and(|last| blank(last)) {
        lines.pop();
    }
    lines.join("\n")
}

/// What a comment's Reply does, given its author and its words.
pub(crate) type ReplyHandler = std::rc::Rc<dyn Fn(&str, &str, &mut gpui_kit::Window, &mut gpui_kit::App)>;

/// What folding or opening a section does, given how it is now.
pub(crate) type SectionHandler = std::rc::Rc<dyn Fn(bool, &mut gpui_kit::Window, &mut gpui_kit::App)>;

/// What folding or opening a comment does, given which and how it is now.
pub(crate) type FoldHandler = std::rc::Rc<dyn Fn(CommentFold, &mut gpui_kit::Window, &mut gpui_kit::App)>;

/// What the item's actions add to its sections, each taken by the first section of its kind.
#[derive(Default)]
pub(crate) struct Extras {
    /// The merge box's buttons.
    pub(crate) merge: Vec<AnyElement>,
    /// A tool at the end of the checks' title.
    pub(crate) checks: Option<AnyElement>,
    /// A tool at the end of the reviews' title.
    pub(crate) reviews: Option<AnyElement>,
    /// The comment editor, on the side of the discussion's newest comment.
    pub(crate) editor: Option<AnyElement>,
    /// The order the discussion reads in.
    pub(crate) order: DiscussionOrder,
    /// The newest comment the user saw: the ones said after it came while the discussion was
    /// read, and are not drawn yet. `None`: all are drawn.
    pub(crate) seen: Option<Timestamp>,
    /// Shows the comments said after [`seen`](Self::seen), at the end of the discussion's title.
    pub(crate) show_held: Option<AnyElement>,
    /// What each comment's Reply does, where a comment can be posted.
    pub(crate) reply: Option<ReplyHandler>,
    /// What folding or opening a comment does.
    pub(crate) fold: Option<FoldHandler>,
    /// The comment a link points at.
    pub(crate) mark: Option<Mark>,
    /// Whether the discussion is open, and what folding or opening it does: its panel's state.
    pub(crate) discussion: Option<(bool, SectionHandler)>,
    /// Opens the change's review, where it can be reviewed: its files count is a link to it.
    pub(crate) review: Option<ReviewHandler>,
    /// What choosing an entry of a check's menu does, where the item can be acted on.
    pub(crate) check_act: Option<ActHandler>,
    /// Whether a write is in flight: one at a time, the menus' writes wait.
    pub(crate) writing: bool,
    /// The images of its texts, opened together.
    pub(crate) images: ItemImages,
}

/// The images an item shows, opened together: its description's, then its comments', in the
/// order the page has them; those of the comments not drawn yet left out.
pub(crate) struct ItemImages {
    /// Which texts they are in, in that order.
    texts: Vec<Shown>,
    gallery: Gallery,
}

impl Default for ItemImages {
    fn default() -> Self {
        Self::of(&[], DiscussionOrder::default(), None)
    }
}

/// A text of an item's page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shown {
    /// The description, the section so many.
    Description(usize),
    /// The comment so many from the oldest.
    Comment(usize),
}

impl ItemImages {
    /// Those of `parts`, its discussion in `order`, the comments after `seen` not drawn.
    pub(crate) fn of(parts: &[Part], order: DiscussionOrder, seen: Option<Timestamp>) -> Self {
        let mut texts = Vec::new();
        let mut shows = Vec::new();
        let mut push = |shown, text: &SharedString, home: &ItemKey| {
            texts.push(shown);
            shows.push(Shows::Text {
                text: text.clone(),
                home: Some(home.clone()),
                files: None,
            });
        };
        for (index, part) in parts.iter().enumerate() {
            if let Part::Description(text, home) = part {
                push(Shown::Description(index), text, home);
            }
        }
        for part in parts {
            if let Part::Discussion(comments) = part {
                for (index, comment) in drawn(comments, order, seen) {
                    push(Shown::Comment(index), &comment.body, &comment.home);
                }
            }
        }
        Self {
            texts,
            gallery: Gallery::new(shows),
        }
    }

    /// The loader of the images of the text `shown`.
    fn loader(&self, shown: Shown, cx: &App) -> Option<Arc<dyn ImageLoader>> {
        let at = self.texts.iter().position(|text| *text == shown)?;
        self.gallery.loader(at, cx)
    }
}

/// `comments` (given oldest first) as drawn in `order`, each with its place from the oldest, but
/// those said after `seen`.
fn drawn(comments: &[CommentShown], order: DiscussionOrder, seen: Option<Timestamp>) -> Vec<(usize, &CommentShown)> {
    let mut drawn: Vec<(usize, &CommentShown)> = comments
        .iter()
        .enumerate()
        .filter(|(_, comment)| seen.is_none_or(|seen| comment.at <= seen))
        .collect();
    if order == DiscussionOrder::NewestFirst {
        drawn.reverse();
    }
    drawn
}

/// Performs an action as the panel offers it.
pub(crate) type ActHandler = std::rc::Rc<dyn Fn(&ActionShown, &mut gpui_kit::Window, &mut App)>;

/// Opens the item's review.
pub(crate) type ReviewHandler = std::rc::Rc<dyn Fn(&mut gpui_kit::Window, &mut App)>;

/// `part`, the `index`th section, drawn with its component and what `extras` it takes.
pub(crate) fn render(index: usize, part: &Part, extras: &mut Extras, cx: &App) -> AnyElement {
    match part {
        Part::Checks(checks) => render_checks(checks, extras.checks.take(), extras.check_act.as_ref(), extras.writing),
        Part::Merge(merge) => render_merge(merge, std::mem::take(&mut extras.merge)),
        Part::Reviews(reviews) => render_reviews(reviews, extras.reviews.take()),
        Part::Rules(rules) => render_rules(rules),
        Part::Discussion(comments) => render_discussion(
            comments,
            extras.order,
            extras.seen,
            extras.editor.take(),
            DiscussionActions {
                reply: extras.reply.as_ref(),
                fold: extras.fold.as_ref(),
                review: extras.review.as_ref(),
                mark: extras.mark.as_ref(),
                section: extras.discussion.as_ref(),
            },
            extras.show_held.take(),
            |comment| extras.images.loader(Shown::Comment(comment), cx),
        ),
        Part::Links(links) => render_links(index, links),
        Part::Facts(facts) => render_facts(index, facts, extras.review.as_ref(), cx),
        Part::Description(text, home) => {
            render_description(index, text, home, extras.images.loader(Shown::Description(index), cx))
        }
    }
}

/// A section that folds, open, titled `title` and holding `content`.
fn section(id: impl Into<ElementId>, title: &str, count: Option<usize>, content: impl IntoElement) -> Collapsible {
    let section = Collapsible::new(id, text(title)).open(true).content(content);
    match count {
        Some(count) => section.count(count),
        None => section,
    }
}

/// What a Discussion and its entries can do, and the entry pointed at; none when the item cannot
/// (a preview).
#[derive(Clone, Copy, Default)]
pub(crate) struct DiscussionActions<'a> {
    /// Quotes a comment in the editor.
    pub(crate) reply: Option<&'a ReplyHandler>,
    /// Folds or unfolds a comment.
    pub(crate) fold: Option<&'a FoldHandler>,
    /// Opens the item's review: where a review's comments on the code are.
    pub(crate) review: Option<&'a ReviewHandler>,
    /// The entry a link points at.
    pub(crate) mark: Option<&'a Mark>,
    /// Whether the section is open, and folds or opens it.
    pub(crate) section: Option<&'a (bool, SectionHandler)>,
}

/// Under a review's words: its verdict, then the way to its comments on the code (the review),
/// when it has some and the review can be opened.
/// Nothing when the review says no more than its words (a comment, none on the code). The way to
/// the review is a link inside the app where the item can open it, the same words as text where
/// it cannot (a merged change).
fn review_footer(id: &str, note: &ReviewNote, review: Option<&ReviewHandler>) -> Option<AnyElement> {
    if note.verdict.is_none() && note.on_code == 0 {
        return None;
    }
    let on_code = (note.on_code > 0).then(|| {
        let link = TextLink::new(
            ElementId::Name(format!("{id}-on-code").into()),
            on_code_said(note.on_code),
        );
        match review.cloned() {
            Some(open) => link.on_click(move |_, window, cx| open(window, cx)),
            None => link,
        }
    });
    Some(
        div()
            .flex()
            .flex_wrap()
            .min_w_0()
            .items_center()
            .gap_x(Space::Sm)
            .children(note.verdict.clone().map(Label::secondary))
            .children(on_code)
            .into_any_element(),
    )
}

/// "N comments on the code".
fn on_code_said(count: u32) -> String {
    if count == 1 {
        rust_i18n::t!("comment.review.on_code.one", count = count)
    } else {
        rust_i18n::t!("comment.review.on_code.other", count = count)
    }
    .into_owned()
}

/// One under the other, the step between them `gap`.
fn column(gap: Space) -> gpui_kit::Div {
    div().flex().flex_col().gap(gap)
}

/// The entry of a check's menu saying `entry`, with `icon`; choosing it does `act`, unless a
/// write is in flight (`writing`).
fn menu_entry(entry: &Entry, icon: IconName, act: &ActHandler, writing: bool) -> MenuItem {
    match entry {
        Entry::Offered(action) => {
            let (act, action) = (std::rc::Rc::clone(act), action.clone());
            MenuItem::new(action.label.clone())
                .icon(icon)
                .disabled(writing)
                .on_click(move |_, window, cx| act(&action, window, cx))
        }
        Entry::Unavailable(label) => MenuItem::new(label.clone()).icon(icon).disabled(true),
    }
}

/// The menu of `check`: running it again, its run's failed jobs (where `act` can do them), then
/// opening its page.
fn check_menu(check: &CheckShown, act: Option<&ActHandler>, writing: bool) -> Option<Menu> {
    let mut menu = Menu::new();
    if let (Some(entries), Some(act)) = (&check.menu, act) {
        menu = menu.item(menu_entry(&entries.rerun, IconName::RefreshCw, act, writing));
        if let Some(failed) = &entries.rerun_failed {
            menu = menu.item(menu_entry(failed, IconName::Repeat, act, writing));
        }
    }
    if let Some(url) = check.url.clone() {
        if !menu.is_empty() {
            menu = menu.separator();
        }
        menu = menu.item(
            MenuItem::new(text("item.open"))
                .icon(IconName::ExternalLink)
                .on_click(move |_, _, cx| cx.open_url(&url)),
        );
    }
    (!menu.is_empty()).then_some(menu)
}

fn check_row(index: usize, check: &CheckShown, act: Option<&ActHandler>, writing: bool) -> CheckRow {
    let row = CheckRow::new(
        ElementId::Name(format!("check-{index}").into()),
        check.state,
        check.name.clone(),
    )
    .state_label(check.word.clone())
    .detail(check.detail.clone());
    let row = if check.steps.is_empty() {
        row
    } else {
        row.steps(check.steps.clone())
    };
    // Built when it opens, not on every frame (a running check redraws every second).
    let row = if check.url.is_some() || (check.menu.is_some() && act.is_some()) {
        let (check, act) = (std::rc::Rc::new(check.clone()), act.cloned());
        row.context_menu(move |_, _| check_menu(&check, act.as_ref(), writing).unwrap_or_default())
    } else {
        row
    };
    match check.url.clone() {
        Some(url) => row.on_click(move |_, _, cx| cx.open_url(&url)),
        None => row,
    }
}

/// The checks: the ones to look at first, the passed ones folded under them; `tool` at the end
/// of their title. Each one's menu does its writes with `act`, waiting while one is `writing`.
fn render_checks(
    checks: &[CheckShown],
    tool: Option<AnyElement>,
    act: Option<&ActHandler>,
    writing: bool,
) -> AnyElement {
    let count = |state: CheckState| checks.iter().filter(|check| check.state == state).count();
    let summary: Vec<String> = [
        (CheckState::Failure, "checks.failed"),
        (CheckState::Pending, "checks.running"),
        (CheckState::Success, "checks.passed"),
        (CheckState::Skipped, "checks.skipped"),
    ]
    .into_iter()
    .filter_map(|(state, key)| {
        let count = count(state);
        (count > 0).then(|| rust_i18n::t!(key, count = count).into_owned())
    })
    .collect();
    let rows = |passed: bool| {
        checks
            .iter()
            .enumerate()
            .filter(move |(_, check)| (check.state == CheckState::Success) == passed)
            .map(|(index, check)| check_row(index, check, act, writing))
            .collect::<Vec<_>>()
    };
    let passed = rows(true);
    let folded = (!passed.is_empty()).then(|| {
        Collapsible::new("item-checks-passed", text("checks.passed_title"))
            .count(passed.len())
            .content(column(Space::Xxs).children(passed))
    });
    let mut checks_section = section(
        "item-checks",
        "section.checks",
        Some(checks.len()),
        column(Space::Xxs).children(rows(false)).children(folded),
    );
    if !summary.is_empty() {
        checks_section = checks_section.description(summary.join(", "));
    }
    if let Some(tool) = tool {
        checks_section = checks_section.trailing(tool);
    }
    checks_section.into_any_element()
}

fn render_merge(merge: &MergeShown, actions: Vec<AnyElement>) -> AnyElement {
    let mut merge_box = MergeBox::new("item-merge", merge.state, merge.title.clone());
    if let Some(description) = &merge.description {
        merge_box = merge_box.description(description.clone());
    }
    let merge_box = merge.requirements.iter().fold(merge_box, |merge_box, (state, line)| {
        merge_box.requirement(*state, line.clone())
    });
    actions.into_iter().fold(merge_box, MergeBox::action).into_any_element()
}

fn render_reviews(reviews: &[ReviewShown], tool: Option<AnyElement>) -> AnyElement {
    let group = reviewer_group("item-reviewers", "item.reviewers", "reviewer", reviews);
    let reviews_section = section("item-reviews", "section.reviews", Some(reviews.len()), group);
    match tool {
        Some(tool) => reviews_section.trailing(tool),
        None => reviews_section,
    }
    .into_any_element()
}

/// The approval rules, as reviewer rows of their own section.
fn render_rules(rules: &[ReviewShown]) -> AnyElement {
    let group = reviewer_group("item-rule-list", "item.rules", "rule", rules);
    section("item-rules", "section.rules", Some(rules.len()), group).into_any_element()
}

/// `rows` as a group labelled `label`, each row's id `prefix-<index>`.
fn reviewer_group(id: &'static str, label: &str, prefix: &str, rows: &[ReviewShown]) -> ItemGroup {
    ItemGroup::new(id, text(label)).items(rows.iter().enumerate().map(|(index, row)| {
        let reviewer = Reviewer::new(
            ElementId::Name(format!("{prefix}-{index}").into()),
            row.name.clone(),
            row.state,
            row.word.clone(),
        );
        let reviewer = match &row.avatar {
            Some(avatar) => reviewer.avatar(avatar.clone()),
            None => reviewer,
        };
        match &row.note {
            Some(note) => reviewer.note(note.clone()),
            None => reviewer,
        }
    }))
}

/// The conversation: `comments` (given oldest first) in `order`, `editor` on the side of the
/// newest (on top newest first, as a forge's timeline reads now; under them oldest first), each
/// replied to with `reply`. The ones said after `seen` are not drawn: `show_held` draws them, where
/// they will come (at the end of the title newest first, above the editor oldest first). Its title
/// counts them all. The order is chosen in Settings › Appearance. A comment's id is its place
/// from the oldest, so one that comes later moves no other's (one taken away does). Each folds and
/// opens with `fold`, a folded one drawn on one line. Drawn for the editor alone when nobody said
/// anything yet. A comment's images are drawn through what `images` gives for its place from the
/// oldest.
pub(crate) fn render_discussion(
    comments: &[CommentShown],
    order: DiscussionOrder,
    seen: Option<Timestamp>,
    editor: Option<AnyElement>,
    actions: DiscussionActions<'_>,
    show_held: Option<AnyElement>,
    images: impl Fn(usize) -> Option<Arc<dyn ImageLoader>>,
) -> AnyElement {
    let DiscussionActions {
        reply,
        fold,
        review,
        mark,
        section: folding,
    } = actions;
    let count = comments.len();
    let comments = drawn(comments, order, seen).into_iter().map(|(index, comment)| {
        let id = format!("comment-{index}");
        let mut view = gargouille_ui::Comment::new(ElementId::Name(id.clone().into()), comment.author.clone())
            .size(ControlSize::Sm)
            .folded(comment.folded)
            .excerpt(comment.excerpt.clone());
        if let Some(fold) = fold.cloned() {
            let (author, id) = (comment.author.to_string(), comment.id.clone());
            view = view.on_fold(
                rust_i18n::t!("comment.show", author = author.as_str()).into_owned(),
                rust_i18n::t!("comment.fold", author = author.as_str()).into_owned(),
                move |folded, window, cx| {
                    let fold_now = CommentFold {
                        comment: id.clone(),
                        folded: *folded,
                    };
                    fold(fold_now, window, cx);
                },
            );
            if let Some(avatar) = &comment.avatar {
                view = view.avatar(avatar.clone());
            }
        }
        if let Some(reply) = reply.cloned() {
            let (author, body) = (comment.author.clone(), comment.body.clone());
            view = view.action(
                Button::icon(
                    ElementId::Name(format!("{id}-reply").into()),
                    IconName::Reply,
                    rust_i18n::t!("action.reply", author = author.as_ref()).into_owned(),
                )
                .variant(ButtonVariant::Ghost)
                .size(ControlSize::Sm)
                .on_click(move |_, window, cx| reply(&author, &body, window, cx)),
            );
        }
        let view = view.time(comment.time.element(ElementId::Name(format!("{id}-time").into())));
        // A review without words has no body: its verdict follows who and when.
        let view = if comment.body.trim().is_empty() && comment.review.is_some() {
            view
        } else {
            view.body(
                Markdown::new(ElementId::Name(format!("{id}-body").into()), comment.body.clone())
                    .home(comment.home.clone())
                    .when_some(images(index), Markdown::images),
            )
        };
        let view = match comment
            .review
            .as_ref()
            .and_then(|note| review_footer(&id, note, review))
        {
            Some(footer) => view.footer(footer),
            None => view,
        };
        let view = if comment.bot {
            view.role(text("comment.bot"))
        } else {
            view
        };
        match mark.filter(|mark| mark.id == comment.id) {
            Some(mark) => mark.on(view),
            None => view.into_any_element(),
        }
    });
    // The editor on the side of the newest comment, what came waiting between them: above it
    // newest first (the button in the title, right above), under it oldest first.
    let (content, show_in_title) = match order {
        DiscussionOrder::NewestFirst => (column(Space::Md).children(editor).children(comments), show_held),
        DiscussionOrder::OldestFirst => (
            column(Space::Md)
                .children(comments)
                .children(show_held.map(|show| div().flex().child(show)))
                .children(editor),
            None,
        ),
    };
    let section = section(
        "item-discussion",
        "section.discussion",
        (count > 0).then_some(count),
        content,
    );
    let section = match folding.cloned() {
        Some((open, toggle)) => section
            .open(open)
            .on_toggle(move |open, window, cx| toggle(*open, window, cx)),
        None => section,
    };
    match show_in_title {
        Some(show) => section.trailing(show),
        None => section,
    }
    .into_any_element()
}

fn render_links(index: usize, links: &[LinkShown]) -> AnyElement {
    let group = ItemGroup::new(("item-links-list", index), text("item.links")).items(links.iter().enumerate().map(
        |(at, link)| {
            Item::new(ElementId::Name(format!("link-{at}").into()))
                .size(ItemSize::Xs)
                .label(format!("{}, {}", link.reference, link.relation))
                .media(ItemIcon::new(link.item_type, ItemState::Unknown))
                .title(link.reference.clone())
                .description(link.relation.clone())
        },
    ));
    section(("item-links", index), "section.links", Some(links.len()), group).into_any_element()
}

fn render_facts(
    index: usize,
    facts: &[(SharedString, FactValue)],
    review: Option<&ReviewHandler>,
    cx: &App,
) -> AnyElement {
    let list = facts.iter().fold(
        DescriptionList::new(("item-facts", index), text("section.facts")),
        |list, (name, value)| match value {
            FactValue::Text(value) => list.item(name.clone(), value.clone()),
            FactValue::Changes(size) => list.entry(name.clone(), changes(*size, review, cx)),
        },
    );
    section(("item-details", index), "section.details", None, list).into_any_element()
}

/// A change's size as the mockup has it: "+145" green, "−26" red, then "in 5 files", a link to
/// its review when it has one.
fn changes(size: ChangeSize, review: Option<&ReviewHandler>, cx: &App) -> impl IntoElement {
    let colors = cx.colors();
    let files: SharedString = if size.files == 1 {
        text("item.changes.files.one")
    } else {
        rust_i18n::t!("item.changes.files.other", count = size.files)
            .into_owned()
            .into()
    };
    let (added, removed) = (format!("+{}", size.added), format!("−{}", size.removed));
    let said = rust_i18n::t!(
        if size.added == 1 {
            "item.changes.said.one"
        } else {
            "item.changes.said.other"
        },
        added = size.added,
        removed = size.removed,
        files = files
    )
    .into_owned();
    let files: AnyElement = match review.cloned() {
        Some(review) => TextLink::new("item-changes-files", files)
            .label(if size.files == 1 {
                text("item.changes.review.one")
            } else {
                rust_i18n::t!("item.changes.review.other", count = size.files)
                    .into_owned()
                    .into()
            })
            .typography(Typography::Sm)
            .on_click(move |_, window, cx| review(window, cx))
            .into_any_element(),
        None => Label::secondary(files)
            .id("item-changes-files")
            .typography(Typography::Sm)
            .into_any_element(),
    };
    div()
        .id("item-changes")
        .test_support()
        .role(Role::Group)
        .aria_label(said)
        .flex()
        .items_center()
        .gap(Space::Xs)
        .child(
            Label::new(added)
                .id("item-changes-added")
                .typography(Typography::Sm)
                .text_color(colors.success),
        )
        .child(
            Label::new(removed)
                .id("item-changes-removed")
                .typography(Typography::Sm)
                .text_color(colors.danger),
        )
        .child(files)
}

fn render_description(
    index: usize,
    text: &SharedString,
    home: &ItemKey,
    images: Option<Arc<dyn ImageLoader>>,
) -> AnyElement {
    section(
        ("item-description", index),
        "section.description",
        None,
        Markdown::new(("item-description-text", index), text.clone())
            .home(home.clone())
            .when_some(images, Markdown::images),
    )
    .into_any_element()
}

#[cfg(test)]
mod tests {
    use gargouille_model::ReviewState as Verdict;

    use super::*;

    fn check(status: CheckStatus, conclusion: Option<CheckConclusion>) -> Check {
        Check {
            name: "test".into(),
            status,
            conclusion,
            url: None,
            run_id: None,
            job_id: None,
            started_at: Some(Timestamp(0)),
            completed_at: conclusion.map(|_| Timestamp(363_000)),
            steps: Vec::new(),
        }
    }

    fn review(state: Verdict) -> Review {
        Review {
            reviewer: "grace".into(),
            state,
            body: None,
            at: None,
            mine: false,
            outdated: false,
            avatar: None,
        }
    }

    fn mergeability(status: MergeStatus) -> Mergeability {
        Mergeability {
            status,
            can_merge: false,
            can_bypass: false,
            can_update_branch: false,
            methods: Vec::new(),
            head_sha: "abc".into(),
            auto_merge: false,
            queue: None,
            auto_merge_allowed: true,
            requirements: Vec::new(),
            messages: Vec::new(),
            delete_branch: None,
            can_push: None,
        }
    }

    #[test]
    fn a_check_reads_as_its_state() {
        use CheckConclusion as C;
        use CheckStatus as S;
        let cases = [
            (S::Queued, None, CheckState::Pending),
            (S::InProgress, None, CheckState::Pending),
            (S::Completed, Some(C::Success), CheckState::Success),
            (S::Completed, Some(C::Failure), CheckState::Failure),
            (S::Completed, Some(C::TimedOut), CheckState::Failure),
            (S::Completed, None, CheckState::Failure),
            (S::Completed, Some(C::Skipped), CheckState::Skipped),
            (S::Completed, Some(C::Cancelled), CheckState::Skipped),
            (S::Completed, Some(C::Neutral), CheckState::Skipped),
        ];
        for (status, conclusion, state) in cases {
            assert_eq!(check_state(status, conclusion), state, "{status:?} {conclusion:?}");
        }
    }

    #[test]
    fn a_check_says_how_long_it_ran_or_where_it_stands() {
        let now = Timestamp(100_000);
        let ended = check_shown(&check(CheckStatus::Completed, Some(CheckConclusion::Failure)), now);
        assert_eq!(ended.detail, "6m 03s");
        assert_eq!(ended.word, "failed");
        let running = check_shown(&check(CheckStatus::InProgress, None), now);
        assert_eq!(running.detail, "running · 1m 40s", "how long it has run");
        let mut queued = check(CheckStatus::Queued, None);
        queued.started_at = None;
        assert_eq!(check_shown(&queued, now).detail, "queued");
        assert!(
            !check_shown(&queued, now).ticks && !ended.ticks,
            "nothing on its row moves with time"
        );
        assert!(running.ticks, "how long it has run moves");
        let queued = Part::Checks(vec![check_shown(&queued, now)]);
        assert!(!ticks(&[queued]), "a queued check alone: nothing to redraw");
        assert!(ticks(&[Part::Checks(vec![running])]));
        assert_eq!(duration(45_000), "45s");
        assert_eq!(duration(3_900_000), "1h 05m");
    }

    #[test]
    fn a_running_checks_steps_are_its_progress_and_the_one_running_is_named() {
        use gargouille_model::CheckStep;
        let step = |name: &str, status, conclusion| CheckStep {
            name: name.into(),
            status,
            conclusion,
        };
        let mut running = check(CheckStatus::InProgress, None);
        running.steps = vec![
            step("Set up", CheckStatus::Completed, Some(CheckConclusion::Success)),
            step("Lint", CheckStatus::Completed, Some(CheckConclusion::Skipped)),
            step("Run tests", CheckStatus::InProgress, None),
            step("Post", CheckStatus::Queued, None),
        ];
        let shown = check_shown(&running, Timestamp(100_000));
        assert_eq!(
            shown.steps,
            [
                Segment::Passed,
                Segment::Skipped,
                Segment::Running(1.0),
                Segment::Waiting
            ]
        );
        assert_eq!(shown.detail, "Run tests · 1m 40s");
        let mut failed = check(CheckStatus::Completed, Some(CheckConclusion::Failure));
        failed.steps = vec![
            step("Set up", CheckStatus::Completed, Some(CheckConclusion::Success)),
            step("Run tests", CheckStatus::Completed, Some(CheckConclusion::Failure)),
        ];
        assert_eq!(
            check_shown(&failed, Timestamp(100_000)).steps,
            [Segment::Passed, Segment::Failed]
        );
        assert!(
            check_shown(&check(CheckStatus::InProgress, None), Timestamp(0))
                .steps
                .is_empty(),
            "no steps known, no bar"
        );
    }

    #[test]
    fn a_review_reads_as_a_reviewers_state() {
        let cases = [
            (Verdict::Requested, ReviewState::Pending),
            (Verdict::Commented, ReviewState::Commented),
            (Verdict::Approved, ReviewState::Approved),
            (Verdict::ChangesRequested, ReviewState::ChangesRequested),
            (Verdict::Dismissed, ReviewState::Dismissed),
        ];
        for (verdict, state) in cases {
            assert_eq!(review_state(verdict), state, "{verdict:?}");
        }
    }

    #[test]
    fn a_merge_status_reads_as_a_merge_box() {
        let cases = [
            (MergeStatus::Clean, CheckState::Success, "Ready to merge"),
            (
                MergeStatus::Unstable,
                CheckState::Success,
                "Can merge; some checks failed",
            ),
            (
                MergeStatus::Blocked("review required".into()),
                CheckState::Failure,
                "Blocked",
            ),
            (MergeStatus::Behind, CheckState::Failure, "Behind its base branch"),
            (MergeStatus::Conflicts, CheckState::Failure, "Has conflicts"),
            (MergeStatus::Draft, CheckState::Skipped, "Draft"),
            (MergeStatus::Checking, CheckState::Pending, "Checking…"),
        ];
        for (status, state, title) in cases {
            assert_eq!(merge_state(&status), (state, title.into()), "{status:?}");
        }
    }

    #[test]
    fn a_merge_box_says_why_and_what_it_waits_on() {
        let blocked = mergeability(MergeStatus::Blocked("review required".into()));
        let checks = [
            check(CheckStatus::Completed, Some(CheckConclusion::Failure)),
            check(CheckStatus::InProgress, None),
        ];
        let reviews: Reviews = vec![review(Verdict::Approved), review(Verdict::Requested)].into();
        let shown = merge_shown(&blocked, Some(&checks), Some(&reviews));
        assert_eq!(shown.description.as_deref(), Some("review required"));
        assert_eq!(
            shown.requirements,
            [
                (CheckState::Failure, "Checks: 1 failed".into()),
                (CheckState::Success, "Approved by 1".into()),
            ]
        );

        let running = [check(CheckStatus::InProgress, None)];
        let changes: Reviews = vec![review(Verdict::ChangesRequested), review(Verdict::Approved)].into();
        let shown = merge_shown(&mergeability(MergeStatus::Clean), Some(&running), Some(&changes));
        assert_eq!(shown.description, None, "only a block has a reason");
        assert_eq!(
            shown.requirements,
            [
                (CheckState::Pending, "Checks: 1 running".into()),
                (CheckState::Failure, "Changes requested".into()),
            ]
        );

        let passed = [check(CheckStatus::Completed, Some(CheckConclusion::Success))];
        let asked: Reviews = vec![review(Verdict::Requested)].into();
        let shown = merge_shown(&mergeability(MergeStatus::Clean), Some(&passed), Some(&asked));
        assert_eq!(
            shown.requirements,
            [
                (CheckState::Success, "Checks passed".into()),
                (CheckState::Pending, "Review requested".into()),
            ]
        );
        let alone = merge_shown(&mergeability(MergeStatus::Clean), None, Some(&Reviews::default()));
        assert!(
            alone.requirements.is_empty(),
            "nothing to wait on without checks or reviews"
        );
    }

    /// A person whose picture is kept is drawn with its local file; the others with their
    /// initials (#521).
    #[test]
    fn a_reviewer_and_a_comment_author_get_their_pictures_local_file() {
        let kept = std::path::PathBuf::from("/cache/avatars/1.picture");
        let avatars = std::collections::HashMap::from([("https://avatars.example/u/1".to_owned(), kept.clone())]);
        let with = Review {
            avatar: Some("https://avatars.example/u/1".into()),
            ..review(Verdict::Approved)
        };
        let shown = review_shown(&with, &avatars);
        assert_eq!(shown.avatar.as_deref(), Some(kept.as_path()));
        let not_kept = Review {
            avatar: Some("https://avatars.example/u/2".into()),
            ..review(Verdict::Approved)
        };
        assert_eq!(
            review_shown(&not_kept, &avatars).avatar,
            None,
            "initials until it is kept"
        );
        assert_eq!(review_shown(&review(Verdict::Approved), &avatars).avatar, None);

        let home = ItemKey::issue("fake", "example.com", "acme/widget", 1);
        let comment = Comment {
            id: "1".into(),
            author: "grace".into(),
            author_is_bot: false,
            body: "Looks good.".into(),
            at: Timestamp(0),
            avatar: Some("https://avatars.example/u/1".into()),
            review: None,
            on_code: false,
        };
        let shown = comment_shown(&comment, &home, folded_by_user(&[]), Timestamp(0), &avatars);
        assert_eq!(shown.avatar.as_deref(), Some(kept.as_path()));
    }

    /// The folds the user kept, none opened by a link.
    fn folded_by_user(folds: &[CommentFold]) -> Folds<'_> {
        static NONE: std::sync::LazyLock<HashSet<String>> = std::sync::LazyLock::new(HashSet::new);
        Folds {
            kept: folds,
            opened: &NONE,
            whole: None,
        }
    }

    #[test]
    fn the_comment_a_link_points_at_is_open_and_whole_whatever_is_kept() {
        let home = ItemKey::issue("fake", "example.com", "acme/widget", 1);
        let long = (0..60).fold(String::new(), |long, line| long + &format!("line {line}\n\n"));
        let said = |id: &str| Comment {
            id: id.into(),
            author: "ci-bot".into(),
            author_is_bot: true,
            body: format!("{}{long}", "\n".repeat(5_000)),
            at: Timestamp(1),
            avatar: None,
            review: None,
            on_code: false,
        };
        let folds = Folds {
            kept: &[CommentFold {
                comment: "11".into(),
                folded: true,
            }],
            opened: &HashSet::from(["11".to_owned(), "13".to_owned()]),
            whole: Some("11"),
        };
        let shown = |id: &str| comment_shown(&said(id), &home, folds, Timestamp(9), &Avatars::new());
        let (opened, before, other) = (shown("11"), shown("13"), shown("12"));
        assert!(!opened.folded);
        assert_eq!(
            opened.body,
            long.trim_end(),
            "whole, thousands of blank lines still nothing"
        );
        let lines = |shown: &CommentShown| shown.body.lines().filter(|line| !line.is_empty()).count();
        assert!(!before.folded, "one pointed at before stays open");
        assert_eq!(lines(&before), COMMENT_LINES, "and is cut: one whole at most");
        assert!(other.folded, "the others as they were");
        assert_eq!(lines(&other), COMMENT_LINES);
    }

    #[test]
    fn a_bots_comment_starts_folded_until_the_user_says_otherwise() {
        let home = ItemKey::issue("fake", "example.com", "acme/widget", 1);
        let no_avatars = Avatars::new();
        // Two of the same bot in the same second (two workflows after one push): told apart by
        // their ids.
        let said = |id: &str, author: &str, bot: bool| Comment {
            id: id.into(),
            author: author.into(),
            author_is_bot: bot,
            body: "**Coverage**: 87%\n\nMore below.".into(),
            at: Timestamp(1),
            avatar: None,
            review: None,
            on_code: false,
        };
        let fold = |comment: &str, folded: bool| CommentFold {
            comment: comment.into(),
            folded,
        };
        let folded = |comment: &Comment, folds: &[CommentFold]| {
            comment_shown(comment, &home, folded_by_user(folds), Timestamp(9), &no_avatars).folded
        };
        let (bot, other_bot, person) = (
            said("11", "codecov[bot]", true),
            said("12", "codecov[bot]", true),
            said("13", "ada", false),
        );
        assert!(folded(&bot, &[]), "a bot's starts folded");
        assert!(!folded(&person, &[]), "a person's starts open");
        let folds = [fold("11", false), fold("13", true)];
        assert!(!folded(&bot, &folds), "opened by the user");
        assert!(folded(&person, &folds), "folded by the user");
        assert!(
            folded(&other_bot, &folds),
            "the same author's at the same time is another comment"
        );
        assert_eq!(
            comment_shown(&bot, &home, folded_by_user(&[]), Timestamp(9), &no_avatars).id,
            "11",
            "what a fold names"
        );
        assert_eq!(
            comment_shown(&bot, &home, folded_by_user(&[]), Timestamp(9), &no_avatars).excerpt,
            "Coverage: 87%",
            "folded, its first line as plain text"
        );
    }

    #[test]
    fn comments_and_descriptions_stay_as_written_and_are_cut() {
        let long = (0..60).fold(String::new(), |long, line| long + &format!("line {line}\n\n"));
        let home = ItemKey::issue("fake", "example.com", "acme/widget", 1);
        let comment = comment_shown(
            &Comment {
                id: "1".into(),
                author: "ci-bot".into(),
                author_is_bot: true,
                body: format!("\n \n**bold** [link](https://example.com)\n{long}"),
                at: Timestamp(0),
                avatar: None,
                review: None,
                on_code: false,
            },
            &home,
            folded_by_user(&[]),
            Timestamp(2 * 3_600_000),
            &std::collections::HashMap::new(),
        );
        assert!(comment.bot);
        assert_eq!(comment.time.short, "2h");
        assert_eq!(comment.time.full, "1970-01-01 00:00 UTC");
        assert_eq!(comment.home, home, "its references are read against its item");
        assert!(
            comment
                .body
                .starts_with("**bold** [link](https://example.com)\nline 0\n\nline 1"),
            "Markdown as written, its blank lines between kept, none before: {}",
            comment.body
        );
        let written = |text: &str| text.lines().filter(|line| !line.trim().is_empty()).count();
        assert_eq!(written(&comment.body), COMMENT_LINES);
        assert!(!comment.body.ends_with('\n'), "no blank line after");
        assert_eq!(written(&cut(&long, DESCRIPTION_LINES)), DESCRIPTION_LINES);
        assert_eq!(cut(" \n\n", DESCRIPTION_LINES), "", "only blank: nothing to show");
        // A fence cut open runs to the end, as Markdown reads it: no harm.
        assert_eq!(cut("```\na\nb\n```", 2), "```\na");
    }

    #[test]
    fn a_run_of_blank_lines_is_one_and_a_fences_blank_lines_count() {
        // Untrusted: thousands of blank lines between two words are one paragraph break.
        let padded = format!("a{}b", "\n \n".repeat(5_000));
        assert!(cut(&padded, COMMENT_LINES) == "a\n\nb", "one paragraph break");
        // In a fence, blank lines are its content: kept, and counted as lines.
        let fenced = format!("```\na{}b\n```", "\n".repeat(5_000));
        let shown = cut(&fenced, COMMENT_LINES);
        assert_eq!(shown.split('\n').count(), COMMENT_LINES, "bounded");
        assert!(
            shown.starts_with("```\na\n\n"),
            "the fence's blank lines stay: {shown:?}"
        );
        // A paragraph break and a fence's blank line are kept as written.
        assert_eq!(cut("a\n\nb\n```\nc\n\nd\n```", 20), "a\n\nb\n```\nc\n\nd\n```");
    }

    #[test]
    fn a_fact_starts_with_a_capital() {
        let fact = Fact {
            label: "fix version".into(),
            value: "1.3".into(),
            branch: None,
        };
        assert_eq!(fact_shown(&fact), ("Fix version".into(), FactValue::Text("1.3".into())));
    }

    #[test]
    fn a_check_opens_only_a_web_page() {
        let mut local = check(CheckStatus::Completed, Some(CheckConclusion::Failure));
        local.url = Some("file:///tmp/log".into());
        assert_eq!(
            check_shown(&local, Timestamp(0)).url,
            None,
            "a check elsewhere than the web is not a link"
        );
        local.url = Some("https://ci.example.com/1".into());
        assert_eq!(
            check_shown(&local, Timestamp(0)).url.as_deref(),
            Some("https://ci.example.com/1")
        );
    }

    fn rule(kind: ApprovalRuleKind, required: u32, approved: u32, met: bool) -> ApprovalRule {
        ApprovalRule {
            kind,
            required,
            approved,
            met,
            asked_of_me: false,
        }
    }

    fn with_rules(reviewers: Vec<Review>, rules: Vec<ApprovalRule>) -> Reviews {
        Reviews { reviewers, rules }
    }

    #[test]
    fn an_approval_rule_reads_as_a_rule_with_how_far_it_is() {
        let any = rule_shown(&rule(ApprovalRuleKind::AnyApprover, 1, 0, false));
        assert_eq!(
            (any.name.as_ref(), any.note.as_deref(), any.state, any.word.as_ref()),
            ("Any approver", Some("0 of 1 approved"), ReviewState::Pending, "waiting")
        );
        let owners = rule_shown(&rule(
            ApprovalRuleKind::CodeOwners {
                paths: "*".into(),
                section: None,
            },
            2,
            2,
            true,
        ));
        assert_eq!(
            (
                owners.name.as_ref(),
                owners.note.as_deref(),
                owners.state,
                owners.word.as_ref()
            ),
            (
                "Code owners (*)",
                Some("2 of 2 approved"),
                ReviewState::Approved,
                "approved"
            )
        );
        let docs = rule_shown(&rule(
            ApprovalRuleKind::CodeOwners {
                paths: "/docs/".into(),
                section: Some("Documentation".into()),
            },
            1,
            0,
            false,
        ));
        assert_eq!(docs.name.as_ref(), "Documentation code owners (/docs/)");
        let named = rule_shown(&rule(
            ApprovalRuleKind::Named {
                name: "Security".into(),
            },
            2,
            1,
            false,
        ));
        assert_eq!(
            (named.name.as_ref(), named.note.as_deref()),
            ("Security", Some("1 of 2 approved"))
        );
        let person = review_shown(&review(Verdict::Requested), &Avatars::new());
        assert_eq!(
            (person.name.as_ref(), person.note.as_deref(), person.word.as_ref()),
            ("grace", None, "requested"),
            "a person reads as before"
        );
    }

    #[test]
    fn rules_are_their_own_section_after_the_reviewers() {
        let reviews = with_rules(
            vec![review(Verdict::Approved)],
            vec![rule(ApprovalRuleKind::AnyApprover, 1, 0, false)],
        );
        let [people, rules] = reviews_parts(&reviews, &Avatars::new());
        assert!(
            matches!(&people, Part::Reviews(people) if people.len() == 1),
            "{people:?}"
        );
        assert!(matches!(&rules, Part::Rules(rules) if rules.len() == 1), "{rules:?}");
        assert!(people.rank() < rules.rank(), "the people first");
    }

    #[test]
    fn an_unmet_rule_waits_for_review_and_a_met_one_is_no_ones_approval() {
        let waiting = with_rules(Vec::new(), vec![rule(ApprovalRuleKind::AnyApprover, 1, 0, false)]);
        assert_eq!(
            reviews_requirement(&waiting),
            Some((CheckState::Pending, "Review requested".into())),
            "a rule not met waits for a review"
        );
        let met = with_rules(
            vec![review(Verdict::Requested)],
            vec![rule(ApprovalRuleKind::AnyApprover, 1, 1, true)],
        );
        assert_eq!(
            reviews_requirement(&met),
            Some((CheckState::Pending, "Review requested".into())),
            "a met rule is not one more approval"
        );
    }

    #[test]
    fn a_review_requirement_only_when_one_applies() {
        assert_eq!(
            reviews_requirement(&vec![review(Verdict::Commented), review(Verdict::Dismissed)].into()),
            None,
            "comments and dismissed reviews ask for nothing"
        );
        assert_eq!(
            reviews_requirement(&vec![review(Verdict::Commented), review(Verdict::Requested)].into()),
            Some((CheckState::Pending, "Review requested".into()))
        );
        assert_eq!(
            reviews_requirement(&vec![review(Verdict::Approved), review(Verdict::Dismissed)].into()),
            Some((CheckState::Success, "Approved by 1".into()))
        );
        assert_eq!(
            reviews_requirement(&vec![review(Verdict::ChangesRequested), review(Verdict::Requested)].into()),
            Some((CheckState::Failure, "Changes requested".into()))
        );
        let commented = merge_shown(
            &mergeability(MergeStatus::Clean),
            None,
            Some(&vec![review(Verdict::Commented)].into()),
        );
        assert!(commented.requirements.is_empty(), "a comment asks nothing of a merge");
    }

    #[test]
    fn an_empty_section_is_left_out() {
        let home = || ItemKey::issue("fake", "example.com", "acme/widget", 1);
        let empty = [
            Part::Checks(Vec::new()),
            Part::Reviews(Vec::new()),
            Part::Rules(Vec::new()),
            Part::Discussion(Vec::new()),
            Part::Links(Vec::new()),
            Part::Facts(Vec::new()),
            Part::Description(cut("  \n\n \t\n", DESCRIPTION_LINES).into(), home()),
        ];
        for part in empty {
            assert!(part.is_empty(), "{part:?}");
        }
        assert!(!Part::Description(cut("text", DESCRIPTION_LINES).into(), home()).is_empty());
        assert!(!Part::Merge(merge_shown(&mergeability(MergeStatus::Clean), None, None)).is_empty());
    }

    // A linked row reads "<the other item> <relation>": each relation is worded from the other
    // item's side, saying what it is to the item shown ("this").

    #[test]
    fn an_item_that_closes_this_one_reads_closes_this() {
        assert_eq!(relation_word(Relation::ClosedBy), "closes this");
    }

    #[test]
    fn an_item_this_change_closes_reads_closed_by_this() {
        assert_eq!(relation_word(Relation::Closes), "closed by this");
    }

    #[test]
    fn an_item_this_change_fixes_reads_fixed_by_this() {
        assert_eq!(relation_word(Relation::Fixes), "fixed by this");
    }

    #[test]
    fn an_item_this_one_blocks_reads_blocked_by_this() {
        assert_eq!(relation_word(Relation::Blocks), "blocked by this");
    }

    #[test]
    fn an_item_blocking_this_one_reads_blocks_this() {
        assert_eq!(relation_word(Relation::BlockedBy), "blocks this");
    }

    #[test]
    fn this_items_parent_reads_parent() {
        assert_eq!(relation_word(Relation::Parent), "parent");
    }

    #[test]
    fn this_items_child_reads_child() {
        assert_eq!(relation_word(Relation::Child), "child");
    }

    #[test]
    fn a_related_item_reads_related() {
        assert_eq!(relation_word(Relation::Related), "related");
    }

    #[test]
    fn an_item_this_one_follows_up_reads_followed_up_by_this() {
        assert_eq!(relation_word(Relation::FollowUp), "followed up by this");
    }

    #[test]
    fn an_item_this_one_is_part_of_reads_contains_this() {
        assert_eq!(relation_word(Relation::PartOf), "contains this");
    }

    #[test]
    fn an_item_this_change_backports_reads_backported_by_this() {
        assert_eq!(relation_word(Relation::BackportOf), "backported by this");
    }
}
