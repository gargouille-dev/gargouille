//! A stack of changes in the words and the parts the kit draws it with, the same wherever it
//! shows: its chip, its card, its row, its body.

use gargouille_engine::Engine;
use gargouille_model::{ItemKey, ItemState, SourceIdentity, Stack, StackProgress, StackedChange, StackedChecks};
use gargouille_ui::{CheckState, ItemMark, StackEntry, StackedProgress, StackedStatus};
use gpui_kit::SharedString;

use crate::text;

/// How many changes of `stack` stand at `status`.
fn counted(stack: &Stack, status: StackedStatus) -> usize {
    stack
        .changes
        .iter()
        .filter(|change| StackedStatus::from(*change) == status)
        .count()
}

/// What follows a stack's reference in a text: "(stack of 11)".
pub(crate) fn words(progress: StackProgress) -> SharedString {
    rust_i18n::t!("stack.words", count = progress.changes)
        .into_owned()
        .into()
}

/// How much of a stack is merged: "4 of 11 merged".
pub(crate) fn merged_said(progress: StackProgress) -> SharedString {
    rust_i18n::t!("stack.merged_of", merged = progress.merged, count = progress.changes)
        .into_owned()
        .into()
}

/// Where a stack stands, in a line: "into main · 4 merged · 1 failing", what there is none of left
/// out.
pub(crate) fn detail(stack: &Stack) -> SharedString {
    let counts = [
        (StackedStatus::Merged, "stack.merged"),
        (StackedStatus::Failed, "stack.failing"),
        (StackedStatus::Running, "stack.running"),
    ];
    let said = counts.into_iter().filter_map(|(status, words)| {
        let count = counted(stack, status);
        (count > 0).then(|| rust_i18n::t!(words, count = count).into_owned())
    });
    std::iter::once(rust_i18n::t!("stack.into", base = stack.base).into_owned())
        .chain(said)
        .collect::<Vec<_>>()
        .join(" · ")
        .into()
}

/// Where each change of `stack` stands, for its bar, and in words for who can't see it.
pub(crate) fn bar(stack: &Stack) -> StackedProgress {
    let counts = [
        (StackedStatus::Passed, "stack.passing"),
        (StackedStatus::Failed, "stack.failing"),
        (StackedStatus::Running, "stack.running"),
        (StackedStatus::None, "stack.unchecked"),
    ];
    let said = counts.into_iter().filter_map(|(status, words)| {
        let count = counted(stack, status);
        (count > 0).then(|| rust_i18n::t!(words, count = count).into_owned())
    });
    StackedProgress {
        label: std::iter::once(merged_said(stack.progress()).to_string())
            .chain(said)
            .collect::<Vec<_>>()
            .join(", ")
            .into(),
        changes: stack.changes.iter().map(StackedStatus::from).collect(),
    }
}

/// Where the checks of `stack`'s changes stand, all of them together, and that in words: one that
/// fails, else one that runs, else they passed; `None` when none says.
pub(crate) fn checks(stack: &Stack) -> Option<(CheckState, SharedString)> {
    [
        (StackedStatus::Failed, CheckState::Failure, "stack.failing"),
        (StackedStatus::Running, CheckState::Pending, "stack.running"),
        (StackedStatus::Passed, CheckState::Success, "stack.passing"),
    ]
    .into_iter()
    .find_map(|(status, state, words)| {
        let count = counted(stack, status);
        (count > 0).then(|| (state, rust_i18n::t!(words, count = count).into_owned().into()))
    })
}

/// The changes of `stack`, as its body and its dropdown list them, from `source`.
pub(crate) fn entries(stack: &Stack, engine: &Engine, source: SourceIdentity) -> Vec<StackEntry> {
    stack
        .changes
        .iter()
        .map(|change| StackEntry {
            key: change.key.clone(),
            mark: ItemMark::new(change.key.item_type(), change.state, source),
            reference: short(engine, &change.key),
            title: change.title.clone().into(),
            status: StackedStatus::from(change),
            status_label: change_said(change),
        })
        .collect()
}

/// `key` as its source writes it without its repository, which its stack says: "#1067".
fn short(engine: &Engine, key: &ItemKey) -> SharedString {
    let reference = engine.reference(key);
    reference
        .strip_prefix(key.path())
        .map_or_else(|| reference.clone(), str::to_owned)
        .into()
}

/// The state of `change` and of its checks: "Open, checks failing".
fn change_said(change: &StackedChange) -> SharedString {
    let state = text(&format!("state.{}", change.state.as_str()));
    let checks = match change.checks {
        Some(checks) if !matches!(change.state, ItemState::Merged | ItemState::Closed) => match checks {
            StackedChecks::Failed => "stack.checks.failed",
            StackedChecks::Running => "stack.checks.running",
            StackedChecks::Passed => "stack.checks.passed",
        },
        _ => return state,
    };
    format!("{state}, {}", text(checks)).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stack(changes: &[(ItemState, Option<StackedChecks>)]) -> Stack {
        Stack {
            base: "main".into(),
            open: true,
            changes: (1..)
                .zip(changes)
                .map(|(number, &(state, checks))| StackedChange {
                    key: ItemKey::change("fake", "example.com", "acme/widget", number),
                    title: format!("Change {number}"),
                    state,
                    checks,
                })
                .collect(),
        }
    }

    #[test]
    fn a_stack_says_every_state_its_bar_colours() {
        let stack = stack(&[
            (ItemState::Merged, Some(StackedChecks::Failed)),
            (ItemState::Open, Some(StackedChecks::Passed)),
            (ItemState::Open, Some(StackedChecks::Failed)),
            (ItemState::Open, Some(StackedChecks::Running)),
            (ItemState::Draft, None),
        ]);
        assert_eq!(
            bar(&stack).label,
            "1 of 5 merged, 1 passing, 1 failing, 1 running, 1 closed or without checks"
        );
        assert_eq!(detail(&stack), "into main · 1 merged · 1 failing · 1 running");
        assert_eq!(words(stack.progress()), "(stack of 5)");
        assert_eq!(change_said(&stack.changes[0]), "Merged", "its checks are over");
        assert_eq!(change_said(&stack.changes[2]), "Open, checks failing");
    }

    #[test]
    fn a_stacks_checks_are_its_worst() {
        use StackedChecks::{Failed, Passed, Running};

        let open = |checks: &[StackedChecks]| {
            let changes: Vec<_> = checks.iter().map(|&checks| (ItemState::Open, Some(checks))).collect();
            super::checks(&stack(&changes)).map(|(state, _)| state)
        };
        assert_eq!(open(&[Passed, Running, Failed]), Some(CheckState::Failure));
        assert_eq!(open(&[Passed, Running]), Some(CheckState::Pending));
        assert_eq!(open(&[Passed]), Some(CheckState::Success));
        assert_eq!(open(&[]), None);
        let merged = stack(&[(ItemState::Merged, Some(Failed))]);
        assert_eq!(super::checks(&merged), None);
        assert_eq!(detail(&stack(&[(ItemState::Open, None)])), "into main");
    }
}
