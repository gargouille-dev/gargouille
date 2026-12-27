//! The rules: what the source's own data says of an item, before any model. Deterministic, free,
//! and run with or without a model; the first rule that holds decides (their order is their
//! priority: what the user is asked first, then what blocks their own change).

use gargouille_model::{Action, CheckConclusion, CheckStatus, Item, MergeStatus, Reason, ReviewState, Section};

use crate::{Group, Suggested};

/// What the rules read of an item.
#[derive(Debug, Clone, Copy)]
pub struct Facts<'a> {
    /// The item.
    pub item: &'a Item,
    /// Why it reached the user (the strongest of its feeds').
    pub reason: Option<Reason>,
    /// The user opened it: a feed says so, or its author is the connection's account.
    pub by_me: bool,
    /// Its details, as last read (none read: empty).
    pub sections: &'a [Section],
    /// What its source offers to do on it now.
    pub actions: &'a [Action],
}

/// What a rule found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Rule {
    /// A review is asked of the user, and not given yet.
    ReviewRequested,
    /// The user approved, and a push since made the approval out of date.
    ApprovalReset,
    /// A reviewer asks for changes on the user's own change.
    ChangesRequested,
    /// A check failed (or timed out) on the head commit.
    ChecksFailed,
    /// The user's change conflicts with its base.
    Conflicts,
    /// The user's change is ready and theirs to merge.
    ReadyToMerge,
    /// The user's change was pushed past the reviews asking for changes: the reviewers' move.
    WaitingOnReviewers,
}

impl Rule {
    /// Every rule, in priority order.
    pub const ALL: [Self; 7] = [
        Self::ReviewRequested,
        Self::ApprovalReset,
        Self::ChangesRequested,
        Self::ChecksFailed,
        Self::Conflicts,
        Self::ReadyToMerge,
        Self::WaitingOnReviewers,
    ];

    /// How the store, the prompt and the app's texts name it.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ReviewRequested => "review_requested",
            Self::ApprovalReset => "approval_reset",
            Self::ChangesRequested => "changes_requested",
            Self::ChecksFailed => "checks_failed",
            Self::Conflicts => "conflicts",
            Self::ReadyToMerge => "ready_to_merge",
            Self::WaitingOnReviewers => "waiting_on_reviewers",
        }
    }

    /// The rule `name` names.
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|rule| rule.as_str() == name)
    }

    /// What it says, for the model: one plain sentence.
    pub(crate) fn said(self) -> &'static str {
        match self {
            Self::ReviewRequested => "A review is asked of the user and not given yet.",
            Self::ApprovalReset => "The user approved it; a push since made their approval out of date.",
            Self::ChangesRequested => "A reviewer asks for changes on the user's own change.",
            Self::ChecksFailed => "A check failed on the head commit.",
            Self::Conflicts => "The user's change conflicts with its base branch.",
            Self::ReadyToMerge => "The user's change can be merged, and the user may merge it.",
            Self::WaitingOnReviewers => {
                "The user's change was pushed past the reviews asking for changes: it waits on its reviewers."
            }
        }
    }
}

/// What the rules found of an item: the rule, the group it puts the item in, the actions it
/// suggests (among those offered).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    /// The rule that held.
    pub rule: Rule,
    /// Where it puts the item.
    pub group: Group,
    /// What it suggests, among what the source offers.
    pub actions: Vec<Suggested>,
}

/// What the rules find of the item `facts` describe: the first rule that holds, none for a
/// finished item or when none does.
#[must_use]
pub fn rules(facts: &Facts<'_>) -> Option<Found> {
    if !facts.item.state.may_be_open() {
        return None;
    }
    let reviews = facts.sections.iter().find_map(|section| match section {
        Section::Reviews(reviews) => Some(reviews),
        _ => None,
    });
    let merge = facts.sections.iter().find_map(|section| match section {
        Section::Merge(merge) => Some(merge),
        _ => None,
    });
    let failed = facts.sections.iter().any(|section| match section {
        Section::Checks(checks) => checks.iter().any(|check| {
            check.status == CheckStatus::Completed
                && matches!(
                    check.conclusion,
                    Some(CheckConclusion::Failure | CheckConclusion::TimedOut)
                )
        }),
        _ => false,
    });
    let mine = |state: ReviewState, outdated: bool| {
        reviews.is_some_and(|reviews| {
            reviews
                .reviewers
                .iter()
                .any(|review| review.mine && review.state == state && review.outdated == outdated)
        })
    };
    let others = |state: ReviewState, outdated: bool| {
        reviews.is_some_and(|reviews| {
            reviews
                .reviewers
                .iter()
                .any(|review| !review.mine && review.state == state && review.outdated == outdated)
        })
    };
    let asked = match reviews {
        // Asked again after an earlier review is asked too (GitHub marks it out of date), and
        // so is an approver of a rule not met.
        Some(reviews) => reviews.pending_on_me(),
        None => facts.reason == Some(Reason::ReviewRequested),
    };
    let found = |rule, group, actions| Some(Found { rule, group, actions });
    if asked && !facts.by_me {
        return found(Rule::ReviewRequested, Group::NeedsYou, Vec::new());
    }
    if !facts.by_me && mine(ReviewState::Approved, true) {
        return found(Rule::ApprovalReset, Group::NeedsYou, Vec::new());
    }
    let changes_requested = others(ReviewState::ChangesRequested, false);
    if facts.by_me && changes_requested {
        return found(Rule::ChangesRequested, Group::NeedsYou, Vec::new());
    }
    if failed {
        let reruns: Vec<Action> = facts
            .actions
            .iter()
            .filter(|action| matches!(action, Action::RerunFailed { .. }))
            .cloned()
            .collect();
        let actions = if reruns.is_empty() {
            Vec::new()
        } else {
            vec![Suggested {
                actions: reruns,
                primary: true,
            }]
        };
        return found(Rule::ChecksFailed, Group::NeedsYou, actions);
    }
    if facts.by_me && merge.is_some_and(|merge| merge.status == MergeStatus::Conflicts) {
        return found(Rule::Conflicts, Group::NeedsYou, Vec::new());
    }
    if facts.by_me
        && merge.is_some_and(|merge| merge.status == MergeStatus::Clean && merge.can_merge)
        && let Some(merging) = facts
            .actions
            .iter()
            .find(|action| matches!(action, Action::Merge { .. }))
    {
        let actions = vec![Suggested {
            actions: vec![merging.clone()],
            primary: true,
        }];
        return found(Rule::ReadyToMerge, Group::NeedsYou, actions);
    }
    let pushed_past = others(ReviewState::ChangesRequested, true) || others(ReviewState::Requested, true);
    if facts.by_me && pushed_past && !changes_requested {
        return found(Rule::WaitingOnReviewers, Group::Fyi, Vec::new());
    }
    None
}

#[cfg(test)]
mod tests {
    use gargouille_model::{
        ApprovalRule, ApprovalRuleKind, Check, ItemKey, ItemState, ItemType, MergeMethod, Mergeability, Review,
        Reviews, Timestamp,
    };

    use super::*;

    fn item(state: ItemState) -> Item {
        Item {
            key: ItemKey::change("fake", "example.com", "acme/widget", 1),
            connection: "fake".into(),
            item_type: ItemType::PullRequest,
            title: "Change".into(),
            state,
            url: "https://example.com/acme/widget/pull/1".into(),
            author: Some("someone".into()),
            author_is_bot: false,
            created_at: None,
            updated_at: Timestamp(100),
            labels: Vec::new(),
            stack: None,
            ext: None,
            author_avatar: None,
        }
    }

    fn review(state: ReviewState, mine: bool, outdated: bool) -> Review {
        Review {
            reviewer: if mine { "me" } else { "ada" }.into(),
            state,
            body: None,
            at: None,
            mine,
            outdated,
            avatar: None,
        }
    }

    fn check(conclusion: CheckConclusion) -> Check {
        Check {
            name: "test".into(),
            status: CheckStatus::Completed,
            conclusion: Some(conclusion),
            url: None,
            run_id: Some("7".into()),
            job_id: None,
            started_at: None,
            completed_at: None,
            steps: Vec::new(),
        }
    }

    fn merge_box(status: MergeStatus, can_merge: bool) -> Section {
        Section::Merge(Mergeability {
            status,
            can_merge,
            can_bypass: false,
            can_update_branch: false,
            methods: vec![MergeMethod::Squash],
            head_sha: "abc".into(),
            auto_merge: false,
            queue: None,
            auto_merge_allowed: true,
            requirements: Vec::new(),
            messages: Vec::new(),
            delete_branch: None,
            can_push: None,
        })
    }

    fn squash() -> Action {
        Action::Merge {
            method: MergeMethod::Squash,
            head_sha: "abc".into(),
            message: None,
            delete_branch: None,
        }
    }

    /// The rule found for an open item with `sections`, offering `actions`.
    fn rule(reason: Reason, by_me: bool, sections: &[Section], actions: &[Action]) -> Option<Found> {
        let item = item(ItemState::Open);
        rules(&Facts {
            item: &item,
            reason: Some(reason),
            by_me,
            sections,
            actions,
        })
    }

    fn name(found: Option<Found>) -> Option<(Rule, Group)> {
        found.map(|found| (found.rule, found.group))
    }

    #[test]
    fn an_approval_rule_the_user_may_approve_for_needs_them() {
        let backend = ApprovalRule {
            kind: ApprovalRuleKind::Named { name: "Backend".into() },
            required: 1,
            approved: 0,
            met: false,
            asked_of_me: true,
        };
        let asked = [Section::Reviews(Reviews {
            reviewers: Vec::new(),
            rules: vec![backend],
        })];
        assert_eq!(
            name(rule(Reason::Subscribed, false, &asked, &[])),
            Some((Rule::ReviewRequested, Group::NeedsYou))
        );
    }

    #[test]
    fn a_review_asked_of_the_user_needs_them() {
        let asked = [Section::Reviews(
            vec![review(ReviewState::Requested, true, false)].into(),
        )];
        assert_eq!(
            name(rule(Reason::Subscribed, false, &asked, &[])),
            Some((Rule::ReviewRequested, Group::NeedsYou))
        );
        assert_eq!(
            name(rule(Reason::ReviewRequested, false, &[], &[])),
            Some((Rule::ReviewRequested, Group::NeedsYou)),
            "reviews not read: the feed's reason says so"
        );
        let asked_again = [Section::Reviews(
            vec![review(ReviewState::Requested, true, true)].into(),
        )];
        assert_eq!(
            name(rule(Reason::Subscribed, false, &asked_again, &[])),
            Some((Rule::ReviewRequested, Group::NeedsYou)),
            "asked again after an earlier review (GitHub marks it outdated)"
        );
        let given = [Section::Reviews(
            vec![review(ReviewState::Commented, true, false)].into(),
        )];
        assert_eq!(
            name(rule(Reason::ReviewRequested, false, &given, &[])),
            None,
            "reviews read: the request was answered"
        );
    }

    #[test]
    fn an_approval_made_out_of_date_by_a_push_is_reset() {
        let reset = [Section::Reviews(vec![review(ReviewState::Approved, true, true)].into())];
        assert_eq!(
            name(rule(Reason::ReviewRequested, false, &reset, &[])),
            Some((Rule::ApprovalReset, Group::NeedsYou))
        );
        let current = [Section::Reviews(
            vec![review(ReviewState::Approved, true, false)].into(),
        )];
        assert_eq!(name(rule(Reason::ReviewRequested, false, &current, &[])), None);
    }

    #[test]
    fn failed_checks_suggest_rerunning_every_failed_run_the_source_offers() {
        let failed = [Section::Checks(vec![
            check(CheckConclusion::Success),
            check(CheckConclusion::Failure),
        ])];
        let offered = [
            Action::MarkDone,
            Action::RerunFailed { run_id: "7".into() },
            Action::RerunFailed { run_id: "8".into() },
        ];
        let found = rule(Reason::Author, true, &failed, &offered).unwrap();
        assert_eq!((found.rule, found.group), (Rule::ChecksFailed, Group::NeedsYou));
        assert_eq!(
            found.actions,
            [Suggested {
                actions: offered[1..].to_vec(),
                primary: true
            }]
        );
        let timed_out = [Section::Checks(vec![check(CheckConclusion::TimedOut)])];
        let found = rule(Reason::Author, true, &timed_out, &[]).unwrap();
        assert_eq!(found.rule, Rule::ChecksFailed);
        assert!(found.actions.is_empty(), "nothing offered, nothing suggested");
    }

    #[test]
    fn the_users_own_change_ready_to_merge_suggests_the_merge_offered() {
        let ready = [merge_box(MergeStatus::Clean, true)];
        let found = rule(Reason::Author, true, &ready, &[Action::MarkDone, squash()]).unwrap();
        assert_eq!(found.rule, Rule::ReadyToMerge);
        assert_eq!(found.actions[0].actions, [squash()]);
        assert_eq!(
            rule(
                Reason::Author,
                true,
                &[merge_box(MergeStatus::Clean, false)],
                &[squash()]
            ),
            None,
            "the user may not merge"
        );
        assert_eq!(
            rule(Reason::Author, true, &ready, &[Action::MarkDone]),
            None,
            "the source offers no merge"
        );
        assert_eq!(
            rule(Reason::Mention, false, &ready, &[squash()]),
            None,
            "someone else's change"
        );
    }

    #[test]
    fn the_users_own_change_blocked_by_its_reviewers_or_its_base() {
        let changes = [Section::Reviews(
            vec![review(ReviewState::ChangesRequested, false, false)].into(),
        )];
        assert_eq!(
            name(rule(Reason::Author, true, &changes, &[])),
            Some((Rule::ChangesRequested, Group::NeedsYou))
        );
        assert_eq!(
            name(rule(
                Reason::Author,
                true,
                &[merge_box(MergeStatus::Conflicts, false)],
                &[]
            )),
            Some((Rule::Conflicts, Group::NeedsYou))
        );
        let pushed_past = [Section::Reviews(
            vec![review(ReviewState::ChangesRequested, false, true)].into(),
        )];
        assert_eq!(
            name(rule(Reason::Author, true, &pushed_past, &[])),
            Some((Rule::WaitingOnReviewers, Group::Fyi))
        );
    }

    #[test]
    fn the_first_rule_that_holds_decides() {
        let both = [
            Section::Reviews(vec![review(ReviewState::Requested, true, false)].into()),
            Section::Checks(vec![check(CheckConclusion::Failure)]),
        ];
        assert_eq!(
            rule(Reason::ReviewRequested, false, &both, &[]).map(|found| found.rule),
            Some(Rule::ReviewRequested)
        );
    }

    #[test]
    fn a_finished_item_has_no_rule() {
        let item = item(ItemState::Merged);
        let failed = [Section::Checks(vec![check(CheckConclusion::Failure)])];
        let facts = Facts {
            item: &item,
            reason: Some(Reason::ReviewRequested),
            by_me: false,
            sections: &failed,
            actions: &[],
        };
        assert_eq!(rules(&facts), None);
    }

    #[test]
    fn rules_are_named_as_the_store_writes_them() {
        for rule in Rule::ALL {
            assert_eq!(Rule::parse(rule.as_str()), Some(rule));
        }
    }
}
