//! A session's start as its steps, on a card: under its first message while it starts, over its
//! composer once it failed or was stopped, one line over its first turn once it started.

use gargouille_model::Timestamp;
use gargouille_model::agent::{StartAction, StartStep, StartSteps, StepProgress};
use gargouille_ui::{CardStep, LineStatus, StepsCard};
use gpui_kit::{ElementId, SharedString};

use crate::common::words::duration;
use crate::text;

/// How a start stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Standing {
    /// It goes on.
    Starting,
    /// The session started.
    Started,
    /// It failed, for this reason.
    Failed(SharedString),
    /// The user stopped it.
    Stopped,
}

/// The card `id` of `steps`, the start of a session with `agent` (`None`: not known), standing
/// as `standing`, as of `now`; folded once the session started.
pub(crate) fn steps_card(
    id: impl Into<ElementId>,
    steps: &StartSteps,
    standing: &Standing,
    agent: Option<&str>,
    now: Timestamp,
) -> StepsCard {
    let (title, status) = match standing {
        Standing::Starting => ("start.starting", LineStatus::Running),
        Standing::Started => ("start.started", LineStatus::Done),
        Standing::Failed(_) => ("start.failed", LineStatus::Failed),
        Standing::Stopped => ("start.stopped", LineStatus::Cancelled),
    };
    steps
        .iter()
        .enumerate()
        .map(|(at, step)| card_step(at, step, standing, agent, now))
        .fold(StepsCard::new(id, text(title), status), StepsCard::step)
        .time(duration(steps.took(now)))
        .open(*standing != Standing::Started)
}

fn card_step(at: usize, step: &StartStep, standing: &Standing, agent: Option<&str>, now: Timestamp) -> CardStep {
    let (status, state) = match step.progress {
        StepProgress::ToCome => (LineStatus::Pending, "to_come"),
        StepProgress::Running { .. } => (LineStatus::Running, "running"),
        StepProgress::Done { .. } => (LineStatus::Done, "done"),
        StepProgress::Failed { .. } => (LineStatus::Failed, "failed"),
        StepProgress::Stopped { .. } => (LineStatus::Cancelled, "stopped"),
    };
    let card = CardStep::new(
        ("start-step", at),
        words(&step.action, state, agent),
        status,
        text(&format!("start.state.{state}")),
    );
    let card = match step.progress.took(now) {
        Some(took) => card.time(duration(took)),
        None => card,
    };
    match (step.progress, standing, &step.action) {
        (StepProgress::Failed { .. }, Standing::Failed(why), _) => card.reason(why.clone()),
        (StepProgress::Stopped { .. }, _, StartAction::Clone { .. }) => card.reason(text("start.stopped.clone")),
        _ => card,
    }
}

/// What `action` does, in the tense of its `state`: "Clone acme/widget", "Cloning acme/widget".
fn words(action: &StartAction, state: &str, agent: Option<&str>) -> SharedString {
    let said = match action {
        StartAction::Look { repository: Some(name) } => {
            rust_i18n::t!(&format!("start.look.{state}"), repository = name).into_owned()
        }
        StartAction::Look { repository: None } => return text(&format!("start.look_any.{state}")),
        StartAction::Clone { repository } => {
            rust_i18n::t!(&format!("start.clone.{state}"), repository = repository).into_owned()
        }
        StartAction::Read { items } => match items.as_slice() {
            [item] => rust_i18n::t!(&format!("start.read.{state}"), item = item).into_owned(),
            items => rust_i18n::t!(&format!("start.read_items.{state}"), count = items.len()).into_owned(),
        },
        StartAction::Worktree { change: Some(number) } => {
            rust_i18n::t!(&format!("start.worktree_at.{state}"), number = number).into_owned()
        }
        StartAction::Worktree { change: None } => return text(&format!("start.worktree.{state}")),
        StartAction::Agent => match agent {
            Some(agent) => rust_i18n::t!(&format!("start.agent.{state}"), agent = agent).into_owned(),
            None => return text(&format!("start.agent_any.{state}")),
        },
    };
    said.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every step is said, in every state: none shows its key.
    #[test]
    fn every_step_has_its_words() {
        let actions = [
            StartAction::Look {
                repository: Some("acme/widget".into()),
            },
            StartAction::Look { repository: None },
            StartAction::Clone {
                repository: "acme/widget".into(),
            },
            StartAction::Read {
                items: vec!["acme/widget#12".into()],
            },
            StartAction::Read {
                items: vec!["acme/widget#12".into(), "KEY-7".into()],
            },
            StartAction::Worktree { change: Some(12) },
            StartAction::Worktree { change: None },
            StartAction::Agent,
        ];
        for state in ["to_come", "running", "done", "failed", "stopped"] {
            assert!(!text(&format!("start.state.{state}")).contains("start."), "{state}");
            for action in &actions {
                for agent in [Some("Claude"), None] {
                    let said = words(action, state, agent);
                    assert!(!said.contains("start."), "{action:?}, {state}: {said}");
                    assert!(!said.contains("%{"), "{action:?}, {state}: {said}");
                }
            }
        }
        assert_eq!(
            words(&StartAction::Worktree { change: Some(12) }, "running", None).as_ref(),
            "Creating a worktree at #12"
        );
        assert_eq!(
            words(&StartAction::Agent, "failed", Some("Claude")).as_ref(),
            "Couldn't start Claude"
        );
    }
}
