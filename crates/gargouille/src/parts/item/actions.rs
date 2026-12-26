//! What a click may do on an item, as its source offers it: each [`Action`] given its place in
//! the panel (the header, its More menu, the merge box, the checks, the reviews, the comment
//! editor), its words, and whether it asks first. Whatever kind offered it, an action is shown
//! the same way.

use gargouille_model::{Action, ItemKey, ItemType, MergeMethod, Section};
use gpui_kit::SharedString;

use crate::text;

/// Where an action is offered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Place {
    /// With the item's other buttons, in its header.
    Header,
    /// In the header's More menu: the less frequent ones.
    More,
    /// In the header's "Move to" menu: where a ticket's workflow lets it go.
    Move,
    /// In the merge box.
    Merge,
    /// At the end of the checks' title.
    Checks,
    /// At the end of the reviews' title.
    Reviews,
    /// The comment editor, at the end of the discussion.
    Editor,
}

/// The question asked before an outward write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Confirm {
    pub(crate) title: SharedString,
    pub(crate) description: SharedString,
    pub(crate) destructive: bool,
}

/// What the user writes before the write is done, in the dialog asking first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Input {
    /// The merge commit's message; left empty, the source writes it.
    CommitMessage,
    /// Whom to ask for a review.
    Reviewer,
}

impl Input {
    /// `action` with what the user wrote and, for a merge, whether they chose to delete the
    /// source branch; `None` when it cannot be done with it.
    pub(crate) fn fill(self, action: &Action, written: &str, delete_branch: Option<bool>) -> Option<Action> {
        let written = written.trim();
        match (self, action) {
            (Self::CommitMessage, Action::Merge { method, head_sha, .. }) => Some(Action::Merge {
                method: *method,
                head_sha: head_sha.clone(),
                message: (!written.is_empty()).then(|| written.to_owned()),
                delete_branch,
            }),
            (Self::Reviewer, Action::RequestReview { .. }) if gargouille_model::is_reviewer(written) => {
                Some(Action::RequestReview {
                    reviewer: written.to_owned(),
                })
            }
            _ => None,
        }
    }
}

/// An action as the panel offers it. Several actions may be one button (the failed runs a
/// rerun starts again).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ActionShown {
    /// What a click performs, in order.
    pub(crate) actions: Vec<Action>,
    pub(crate) place: Place,
    /// Its element's id: `item-action-merge-squash`.
    pub(crate) id: SharedString,
    pub(crate) label: SharedString,
    /// The one action the place leads with.
    pub(crate) primary: bool,
    /// Offered, but the item cannot take it now (merging while blocked).
    pub(crate) disabled: bool,
    /// Why it cannot be done, when it says so: its tooltip.
    pub(crate) why: Option<SharedString>,
    pub(crate) confirm: Option<Confirm>,
    /// What the user writes first, in the dialog asking.
    pub(crate) input: Option<Input>,
    /// What the dialog starts with: the message the source proposes.
    pub(crate) proposed: Option<SharedString>,
    /// Whether a merge deletes the source branch, as the source has it by default, when the
    /// user may choose.
    pub(crate) delete_branch: Option<bool>,
    /// What the margin says once it is done.
    pub(crate) done: SharedString,
}

/// How an action is offered: its place, its id's suffix, its label, what the margin says once
/// it is done, the question asked first (title, why, destructive) and what is written first.
struct Offer {
    place: Place,
    suffix: Option<String>,
    label: SharedString,
    done: SharedString,
    ask: Option<(SharedString, SharedString, bool)>,
    input: Option<Input>,
}

impl Offer {
    fn new(place: Place, label: &str, done: &str) -> Self {
        Self {
            place,
            suffix: None,
            label: text(label),
            done: text(done),
            ask: None,
            input: None,
        }
    }

    fn suffix(mut self, suffix: impl Into<String>) -> Self {
        self.suffix = Some(suffix.into());
        self
    }

    /// Asks first, `title` naming `reference`.
    fn ask(mut self, title: &str, why: &str, reference: &str) -> Self {
        self.ask = Some((
            rust_i18n::t!(title, reference = reference).into_owned().into(),
            text(why),
            false,
        ));
        self
    }
}

/// What the item is, for the words and places of its actions.
pub(crate) struct Context<'a> {
    /// How it is written: `acme/widget#12`.
    pub(crate) reference: &'a str,
    pub(crate) item_type: ItemType,
    /// How another item is written.
    pub(crate) name: &'a dyn Fn(&ItemKey) -> String,
}

/// How `action` is offered on the item `context` tells of; `None` when it is not here (done has
/// its own button, a review is the code review's).
fn offer(action: &Action, context: &Context<'_>) -> Option<Offer> {
    let reference = context.reference;
    let change = matches!(context.item_type, ItemType::PullRequest | ItemType::MergeRequest);
    Some(match action {
        Action::MarkDone | Action::Review { .. } | Action::Reply { .. } | Action::Rerun { .. } => return None,
        Action::Comment { .. } => Offer::new(Place::Editor, "action.comment", "action.done.comment"),
        Action::Merge { .. } | Action::AutoMerge { .. } | Action::MergeQueue { .. } | Action::UpdateBranch { .. } => {
            return merge_offer(action, reference);
        }
        Action::RerunFailed { .. } => Offer::new(Place::Checks, "action.rerun", "action.done.rerun"),
        Action::ReadyForReview => Offer::new(Place::Header, "action.ready", "action.done.ready").ask(
            "action.ask.ready",
            "action.ask.ready_why",
            reference,
        ),
        Action::DeleteBranch => {
            let mut offer = Offer::new(Place::More, "action.delete_branch", "action.done.delete_branch").ask(
                "action.ask.delete_branch",
                "action.ask.delete_branch_why",
                reference,
            );
            if let Some(ask) = offer.ask.as_mut() {
                ask.2 = true;
            }
            offer
        }
        Action::MarkRead => Offer::new(Place::More, "action.mark_read", "action.done.mark_read"),
        Action::Unsubscribe => Offer::new(Place::More, "action.unsubscribe", "action.done.unsubscribe"),
        // A change's header leads with its review: assigning it is less frequent.
        Action::AssignToMe => Offer::new(
            if change { Place::More } else { Place::Header },
            "action.assign",
            "action.done.assign",
        )
        .ask("action.ask.assign", "action.ask.assign_why", reference),
        Action::Close { with: None } => Offer::new(Place::More, "action.close", "action.done.close").ask(
            "action.ask.close",
            "action.ask.close_why",
            reference,
        ),
        Action::Close { with: Some(with) } => {
            let other = (context.name)(with);
            Offer {
                place: Place::Header,
                suffix: None,
                label: rust_i18n::t!("action.close_with", change = other).into_owned().into(),
                done: text("action.done.close"),
                ask: Some((
                    rust_i18n::t!("action.ask.close_with", reference = reference, change = other)
                        .into_owned()
                        .into(),
                    rust_i18n::t!("action.ask.close_with_why", change = other)
                        .into_owned()
                        .into(),
                    false,
                )),
                input: None,
            }
        }
        Action::Transition { id, to } => Offer {
            place: Place::Move,
            suffix: Some(id.clone()),
            label: to.clone().into(),
            done: rust_i18n::t!("action.done.move", to = to).into_owned().into(),
            ask: Some((
                rust_i18n::t!("action.ask.move", reference = reference, to = to)
                    .into_owned()
                    .into(),
                text("action.ask.move_why"),
                false,
            )),
            input: None,
        },
        Action::RequestReview { .. } => Offer {
            input: Some(Input::Reviewer),
            ..Offer::new(Place::Reviews, "action.request_review", "action.done.request_review").ask(
                "action.ask.request_review",
                "action.ask.request_review_why",
                reference,
            )
        },
    })
}

/// How an action of the merge box is offered on the item written `reference`.
fn merge_offer(action: &Action, reference: &str) -> Option<Offer> {
    Some(match action {
        Action::Merge { method, .. } => {
            let (suffix, label) = match method {
                MergeMethod::Merge => ("merge", "action.merge.merge"),
                MergeMethod::Squash => ("squash", "action.merge.squash"),
                MergeMethod::Rebase => ("rebase", "action.merge.rebase"),
            };
            let mut offer = Offer::new(Place::Merge, label, "action.done.merge").suffix(suffix).ask(
                "action.ask.merge",
                "action.ask.merge_why",
                reference,
            );
            // A rebase makes no commit of its own.
            if *method != MergeMethod::Rebase {
                offer.input = Some(Input::CommitMessage);
            }
            offer
        }
        Action::AutoMerge { enable: true, .. } => {
            Offer::new(Place::Merge, "action.auto_merge.on", "action.done.auto_merge_on")
                .suffix("on")
                .ask("action.ask.auto_merge", "action.ask.auto_merge_why", reference)
        }
        Action::AutoMerge { enable: false, .. } => {
            Offer::new(Place::Merge, "action.auto_merge.off", "action.done.auto_merge_off").suffix("off")
        }
        Action::MergeQueue { add: true } => Offer::new(Place::Merge, "action.queue.add", "action.done.queue_add")
            .suffix("add")
            .ask("action.ask.queue", "action.ask.queue_why", reference),
        Action::MergeQueue { add: false } => {
            Offer::new(Place::Merge, "action.queue.remove", "action.done.queue_remove").suffix("remove")
        }
        Action::UpdateBranch { rebase } => {
            let (suffix, label) = if *rebase {
                ("rebase", "action.update.rebase")
            } else {
                ("merge", "action.update.merge")
            };
            Offer::new(Place::Merge, label, "action.done.update")
                .suffix(suffix)
                .ask("action.ask.update", "action.ask.update_why", reference)
        }
        _ => return None,
    })
}

/// `actions` as the panel offers them, for the item `context` tells of, with `sections`: done
/// has its own button, and a review is the code review's; the failed runs are rerun with one
/// button.
pub(crate) fn shown(actions: &[Action], sections: &[Section], context: &Context<'_>) -> Vec<ActionShown> {
    let merge_box = sections.iter().find_map(|section| match section {
        Section::Merge(merge) => Some(merge),
        _ => None,
    });
    let can_merge = merge_box.map(|merge| merge.can_merge);
    // Blocked, but the user may merge past the rules: offered, with a warning.
    let bypass = merge_box.filter(|merge| !merge.can_merge && merge.can_bypass);
    let mut shown: Vec<ActionShown> = Vec::new();
    let mut merged_first = false;
    let mut closed_with = 0;
    for action in actions {
        let Some(mut offer) = offer(action, context) else {
            continue;
        };
        if let Action::RerunFailed { .. } = action
            && let Some(rerun) = shown
                .iter_mut()
                .find(|shown| matches!(shown.actions.first(), Some(Action::RerunFailed { .. })))
        {
            rerun.actions.push(action.clone());
            continue;
        }
        let suffix = match action {
            Action::Close { with: Some(_) } => {
                closed_with += 1;
                Some(format!("with-{}", closed_with - 1))
            }
            _ => offer.suffix,
        };
        let merging = matches!(action, Action::Merge { .. });
        let primary = merging && !merged_first;
        merged_first |= merging;
        if let Some(merge) = bypass.filter(|_| merging) {
            offer.label = rust_i18n::t!("action.merge.bypass", label = offer.label)
                .into_owned()
                .into();
            if let Some(ask) = offer.ask.as_mut() {
                let reason = match &merge.status {
                    gargouille_model::MergeStatus::Blocked(reason) => reason.as_str(),
                    _ => "",
                };
                ask.1 = rust_i18n::t!("action.ask.merge_bypass_why", reason = reason)
                    .into_owned()
                    .into();
                ask.2 = true;
            }
        }
        let (proposed, delete_branch) = match (action, merge_box) {
            (Action::Merge { method, .. }, Some(merge)) => (
                merge
                    .messages
                    .iter()
                    .find(|message| message.method == *method)
                    .map(|message| SharedString::from(message.message.clone())),
                merge.delete_branch,
            ),
            _ => (None, None),
        };
        shown.push(ActionShown {
            actions: vec![action.clone()],
            place: offer.place,
            id: match suffix {
                Some(suffix) => format!("item-action-{}-{suffix}", action.name()).into(),
                None => format!("item-action-{}", action.name()).into(),
            },
            label: offer.label,
            primary,
            disabled: merging && can_merge == Some(false) && bypass.is_none(),
            why: None,
            confirm: offer.ask.map(|(title, description, destructive)| Confirm {
                title,
                description,
                destructive,
            }),
            input: offer.input,
            proposed,
            delete_branch,
            done: offer.done,
        });
    }
    failed_rerun_why(&mut shown, sections);
    shown
}

/// Running the failed checks again, said disabled with why: where the user may not push, while
/// a failed check's run still runs, or where its source does not offer it though a check of a
/// run failed.
fn failed_rerun_why(shown: &mut Vec<ActionShown>, sections: &[Section]) {
    let why = |reason: &str| -> SharedString {
        rust_i18n::t!(
            "check.menu.unavailable",
            action = text("action.rerun"),
            why = text(reason)
        )
        .into_owned()
        .into()
    };
    let no_access = sections
        .iter()
        .any(|section| matches!(section, Section::Merge(merge) if merge.can_push == Some(false)));
    if let Some(rerun) = shown
        .iter_mut()
        .find(|shown| matches!(shown.actions.first(), Some(Action::RerunFailed { .. })))
    {
        if no_access {
            rerun.disabled = true;
            rerun.why = Some(why("check.menu.why.no_access"));
        }
        return;
    }
    let checks = sections
        .iter()
        .find_map(|section| match section {
            Section::Checks(checks) => Some(checks.as_slice()),
            _ => None,
        })
        .unwrap_or_default();
    let failed: Vec<&str> = checks
        .iter()
        .filter(|check| check.failed())
        .filter_map(|check| check.run_id.as_deref())
        .collect();
    if failed.is_empty() {
        return;
    }
    let reason = if no_access {
        "check.menu.why.no_access"
    } else if failed.iter().any(|run| !gargouille_model::run_ended(checks, run)) {
        "check.menu.why.run_running"
    } else {
        "check.menu.why.source"
    };
    shown.push(ActionShown {
        actions: Vec::new(),
        place: Place::Checks,
        id: "item-action-rerun_failed".into(),
        label: text("action.rerun"),
        primary: false,
        disabled: true,
        why: Some(why(reason)),
        confirm: None,
        input: None,
        proposed: None,
        delete_branch: None,
        done: text("action.done.rerun"),
    });
}

/// An entry of a check's menu: what it does, or why it cannot be chosen (its label saying so).
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Entry {
    /// What choosing it performs.
    Offered(ActionShown),
    /// Shown, but not chosen: its label says why.
    Unavailable(SharedString),
}

/// What a check's menu offers: running it again, and its run's failed jobs when it has some.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct CheckMenu {
    pub(crate) rerun: Entry,
    pub(crate) rerun_failed: Option<Entry>,
}

/// The menu of `check`, one of `checks`, of the item written `reference`, with what its source
/// offers (`offered`) and its merge box: `None` when it has no run its source knows (a commit
/// status), nothing to run again. An entry the source does not offer for it, while it or its run
/// runs, or where the user may not push, is shown, saying why it cannot be chosen.
pub(crate) fn check_menu(
    check: &gargouille_model::Check,
    checks: &[gargouille_model::Check],
    offered: &[Action],
    merge: Option<&gargouille_model::Mergeability>,
    reference: &str,
) -> Option<CheckMenu> {
    use gargouille_model::CheckStatus;
    let run = check.run_id.as_deref()?;
    let unavailable = |label: &str, why: &str| {
        Entry::Unavailable(
            rust_i18n::t!("check.menu.unavailable", action = text(label), why = text(why))
                .into_owned()
                .into(),
        )
    };
    // Why it cannot be done now, whichever action.
    let waits = if !gargouille_model::run_ended(checks, run) {
        Some("check.menu.why.run_running")
    } else if merge.and_then(|merge| merge.can_push) == Some(false) {
        Some("check.menu.why.no_access")
    } else {
        None
    };
    let rerun = check.rerun().filter(|action| offered.contains(action));
    let rerun = match (check.status, waits, rerun) {
        (CheckStatus::Queued | CheckStatus::InProgress, _, _) => {
            unavailable("check.menu.rerun", "check.menu.why.running")
        }
        (_, Some(why), _) => unavailable("check.menu.rerun", why),
        (_, None, Some(action)) => Entry::Offered(ActionShown {
            confirm: Some(Confirm {
                title: rust_i18n::t!("action.ask.rerun", check = check.name.as_str(), reference = reference)
                    .into_owned()
                    .into(),
                description: text("action.ask.rerun_why"),
                destructive: false,
            }),
            ..in_menu(action, text("check.menu.rerun"), text("action.done.rerun_check"))
        }),
        (_, None, None) => unavailable("check.menu.rerun", "check.menu.why.source"),
    };
    let rerun_failed = check.rerun_failed().filter(|action| offered.contains(action));
    let rerun_failed = match (waits, rerun_failed) {
        (_, None) if !check.failed() => None,
        (Some(why), _) => Some(unavailable("check.menu.rerun_failed", why)),
        // As the checks' own button: without asking.
        (None, Some(action)) => Some(Entry::Offered(in_menu(
            action,
            text("check.menu.rerun_failed"),
            text("action.done.rerun"),
        ))),
        (None, None) => Some(unavailable("check.menu.rerun_failed", "check.menu.why.source")),
    };
    Some(CheckMenu { rerun, rerun_failed })
}

/// `action` as a menu entry offers it: `label`, saying `done` once it is done, without asking.
fn in_menu(action: Action, label: SharedString, done: SharedString) -> ActionShown {
    ActionShown {
        id: format!("check-action-{}", action.name()).into(),
        actions: vec![action],
        place: Place::Checks,
        label,
        primary: false,
        disabled: false,
        why: None,
        confirm: None,
        input: None,
        proposed: None,
        delete_branch: None,
        done,
    }
}

#[cfg(test)]
mod tests {
    use gargouille_model::{MergeStatus, Mergeability};

    use super::*;

    fn context(reference: &'static str, item_type: ItemType) -> Context<'static> {
        Context {
            reference,
            item_type,
            name: &|key: &ItemKey| gargouille_source::plain_reference(key),
        }
    }

    #[test]
    fn an_issues_actions_go_in_its_header_and_its_more_menu() {
        let change = ItemKey::change("fake", "example.com", "acme/widget", 2);
        let actions = [
            Action::AssignToMe,
            Action::Close {
                with: Some(change.clone()),
            },
            Action::Close { with: None },
            Action::Transition {
                id: "21".into(),
                to: "In Review".into(),
            },
            Action::RequestReview {
                reviewer: String::new(),
            },
        ];
        let issue = shown(&actions, &[], &context("acme/widget#1", ItemType::Issue));
        let places: Vec<_> = issue.iter().map(|shown| (shown.id.as_ref(), shown.place)).collect();
        assert_eq!(
            places,
            [
                ("item-action-assign_to_me", Place::Header),
                ("item-action-close-with-0", Place::Header),
                ("item-action-close", Place::More),
                ("item-action-transition-21", Place::Move),
                ("item-action-request_review", Place::Reviews),
            ]
        );
        assert_eq!(issue[1].label, "Close with acme/widget#2");
        assert!(
            issue.iter().all(|shown| shown.confirm.is_some()),
            "each one writes outward"
        );
        assert_eq!(
            issue[3].confirm.as_ref().unwrap().title,
            "Move acme/widget#1 to In Review?"
        );
        let change = shown(&actions[..1], &[], &context("acme/widget#2", ItemType::PullRequest));
        assert_eq!(change[0].place, Place::More, "a change's header leads with its review");
    }

    #[test]
    fn what_is_written_first_fills_the_action() {
        let squash = merge(MergeMethod::Squash);
        assert_eq!(
            Input::CommitMessage.fill(&squash, "  Cache the reader \n", None),
            Some(Action::Merge {
                method: MergeMethod::Squash,
                head_sha: "abc".into(),
                message: Some("Cache the reader".into()),
                delete_branch: None,
            })
        );
        assert_eq!(
            Input::CommitMessage.fill(&squash, " ", None),
            Some(squash.clone()),
            "the source writes it"
        );
        let ask = Action::RequestReview {
            reviewer: String::new(),
        };
        assert_eq!(
            Input::Reviewer.fill(&ask, " @core ", None),
            Some(Action::RequestReview {
                reviewer: "@core".into()
            })
        );
        for malformed in ["@acme/", "@@core", "ada lovelace", "@acme/core/x"] {
            assert_eq!(
                Input::Reviewer.fill(&ask, malformed, None),
                None,
                "{malformed:?} names nobody"
            );
        }
        assert_eq!(
            Input::Reviewer.fill(&ask, "@acme/core-team", None),
            Some(Action::RequestReview {
                reviewer: "@acme/core-team".into()
            })
        );
        assert_eq!(Input::Reviewer.fill(&ask, "@", None), None, "nobody named");
        assert_eq!(
            Input::CommitMessage.fill(&squash, "", Some(false)),
            Some(Action::Merge {
                method: MergeMethod::Squash,
                head_sha: "abc".into(),
                message: None,
                delete_branch: Some(false),
            }),
            "the branch kept, as chosen"
        );
    }

    #[test]
    fn a_merge_starts_from_what_the_source_proposes() {
        let mut merge_box = merge_box(true);
        if let Section::Merge(merge) = &mut merge_box {
            merge.messages = vec![gargouille_model::MergeMessage {
                method: MergeMethod::Squash,
                message: "Cache the reader (#1)".into(),
            }];
            merge.delete_branch = Some(true);
        }
        let shown = shown(
            &[merge(MergeMethod::Squash), merge(MergeMethod::Merge)],
            &[merge_box],
            &context("x", ItemType::PullRequest),
        );
        assert_eq!(shown[0].proposed.as_deref(), Some("Cache the reader (#1)"));
        assert_eq!(shown[1].proposed, None, "none proposed for that method");
        assert_eq!(shown[0].delete_branch, Some(true));
    }

    #[test]
    fn a_blocked_merge_is_offered_to_who_may_bypass_the_rules_with_a_warning() {
        let mut merge_box = merge_box(false);
        if let Section::Merge(merge) = &mut merge_box {
            merge.status = MergeStatus::Blocked("1 more approval needed".into());
            merge.can_bypass = true;
        }
        let shown = shown(
            &[merge(MergeMethod::Squash)],
            &[merge_box],
            &context("x", ItemType::PullRequest),
        );
        assert!(!shown[0].disabled);
        assert_eq!(shown[0].label, "Squash and merge, bypassing the rules");
        let confirm = shown[0].confirm.as_ref().unwrap();
        assert!(confirm.destructive);
        assert_eq!(
            confirm.description,
            "It does not follow the branch's rules: 1 more approval needed. As an administrator, you may merge it anyway."
        );
    }

    #[test]
    fn a_merge_but_a_rebase_asks_for_its_message() {
        let shown = shown(
            &[merge(MergeMethod::Squash), merge(MergeMethod::Rebase)],
            &[merge_box(true)],
            &context("x", ItemType::PullRequest),
        );
        assert_eq!(shown[0].input, Some(Input::CommitMessage));
        assert_eq!(shown[1].input, None);
    }

    fn merge_box(can_merge: bool) -> Section {
        Section::Merge(Mergeability {
            status: MergeStatus::Clean,
            can_merge,
            can_bypass: false,
            can_update_branch: false,
            methods: vec![MergeMethod::Squash, MergeMethod::Merge],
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

    fn merge(method: MergeMethod) -> Action {
        Action::Merge {
            method,
            head_sha: "abc".into(),
            message: None,
            delete_branch: None,
        }
    }

    #[test]
    fn each_action_has_its_place_and_the_outward_ones_ask() {
        let actions = [
            Action::MarkDone,
            Action::Comment { body: String::new() },
            merge(MergeMethod::Squash),
            merge(MergeMethod::Merge),
            Action::RerunFailed { run_id: "1".into() },
            Action::RerunFailed { run_id: "2".into() },
            Action::ReadyForReview,
            Action::AutoMerge {
                enable: false,
                method: None,
            },
        ];
        let shown = shown(
            &actions,
            &[merge_box(true)],
            &context("acme/widget#1", ItemType::PullRequest),
        );
        let places: Vec<_> = shown
            .iter()
            .map(|shown| (shown.id.as_ref(), shown.place, shown.primary, shown.confirm.is_some()))
            .collect();
        assert_eq!(
            places,
            [
                ("item-action-comment", Place::Editor, false, false),
                ("item-action-merge-squash", Place::Merge, true, true),
                ("item-action-merge-merge", Place::Merge, false, true),
                ("item-action-rerun_failed", Place::Checks, false, false),
                ("item-action-ready_for_review", Place::Header, false, true),
                ("item-action-auto_merge-off", Place::Merge, false, false),
            ]
        );
        assert_eq!(shown[3].actions.len(), 2, "one button reruns every failed run");
        assert_eq!(
            shown[1].confirm.as_ref().unwrap().title,
            "Merge acme/widget#1?",
            "it names what it merges"
        );
    }

    #[test]
    fn running_the_failed_checks_again_says_why_it_cannot() {
        use gargouille_model::{Check, CheckConclusion, CheckStatus};
        let failed = Section::Checks(vec![Check {
            name: "test".into(),
            status: CheckStatus::Completed,
            conclusion: Some(CheckConclusion::Failure),
            url: None,
            run_id: Some("1".into()),
            job_id: None,
            started_at: None,
            completed_at: None,
            steps: Vec::new(),
        }]);
        let rerun = [Action::RerunFailed { run_id: "1".into() }];
        let pr = context("x", ItemType::PullRequest);
        let offered = shown(&rerun, &[merge_box(true), failed.clone()], &pr);
        assert!(!offered[0].disabled);
        assert_eq!(offered[0].why, None);

        let mut no_push = merge_box(true);
        if let Section::Merge(merge) = &mut no_push {
            merge.can_push = Some(false);
        }
        let refused = shown(&rerun, &[no_push, failed.clone()], &pr);
        assert!(refused[0].disabled);
        assert_eq!(
            refused[0].why.as_deref(),
            Some("Run the failed ones again (no write access)")
        );

        let cannot = shown(&[], &[merge_box(true), failed.clone()], &pr);
        assert_eq!(cannot.len(), 1, "shown, though its source does not offer it");
        assert_eq!(cannot[0].id, "item-action-rerun_failed");
        assert!(cannot[0].disabled);
        assert!(cannot[0].actions.is_empty(), "it does nothing");
        assert_eq!(
            cannot[0].why.as_deref(),
            Some("Run the failed ones again (not offered by its source)")
        );
        assert!(
            shown(&[], &[merge_box(true)], &pr).is_empty(),
            "nothing failed: nothing to run again"
        );

        let mut running = failed.clone();
        if let Section::Checks(checks) = &mut running {
            let mut sibling = checks[0].clone();
            sibling.status = CheckStatus::InProgress;
            sibling.conclusion = None;
            checks.push(sibling);
        }
        let waits = shown(&[], &[merge_box(true), running], &pr);
        assert_eq!(
            waits[0].why.as_deref(),
            Some("Run the failed ones again (its run is still running)")
        );

        let mut status = failed;
        if let Section::Checks(checks) = &mut status {
            checks[0].run_id = None;
        }
        assert!(
            shown(&[], &[merge_box(true), status], &pr).is_empty(),
            "a failed commit status has no run to run again"
        );
    }

    #[test]
    fn merging_is_offered_disabled_while_the_merge_box_says_it_cannot() {
        let blocked = shown(
            &[merge(MergeMethod::Squash)],
            &[merge_box(false)],
            &context("x", ItemType::PullRequest),
        );
        assert!(blocked[0].disabled);
        let ready = shown(
            &[merge(MergeMethod::Squash)],
            &[merge_box(true)],
            &context("x", ItemType::PullRequest),
        );
        assert!(!ready[0].disabled);
    }
}
