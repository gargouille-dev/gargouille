//! What starting a session does, step by step, and how each step goes: shown while it starts, kept
//! with the session once it did.

use serde::{Deserialize, Serialize};

use crate::Timestamp;

/// One thing a session's start does. What starts otherwise (elsewhere than on this computer, say)
/// adds its own here, and says it where the others are said.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StartAction {
    /// A clone of the repository of the item it is about is looked for among the user's.
    Look {
        /// The repository; `None` while its item is not read.
        repository: Option<String>,
    },
    /// A repository is cloned.
    Clone {
        /// The repository.
        repository: String,
    },
    /// The items it is given are read, for its agent.
    Read {
        /// The items, as their source writes them (`acme/widget#12`).
        items: Vec<String>,
    },
    /// A worktree is made for it, what it starts from fetched first.
    Worktree {
        /// The pull or merge request it starts at; `None` for the default branch.
        change: Option<u64>,
    },
    /// Its agent starts, opens the session and takes the first message.
    Agent,
}

/// How a step of a session's start goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepProgress {
    /// Not begun.
    ToCome,
    /// Going on.
    Running {
        /// Since when.
        since: Timestamp,
    },
    /// Done.
    Done {
        /// How long it took, in milliseconds.
        millis: i64,
    },
    /// Failed: the start ends there.
    Failed {
        /// How long it ran, in milliseconds.
        millis: i64,
    },
    /// Stopped by the user: the start ends there.
    Stopped {
        /// How long it ran, in milliseconds.
        millis: i64,
    },
}

impl StepProgress {
    /// How long it took, or has taken as of `now`; `None` when it has not begun.
    #[must_use]
    pub fn took(self, now: Timestamp) -> Option<i64> {
        match self {
            Self::ToCome => None,
            Self::Running { since } => Some((now.0 - since.0).max(0)),
            Self::Done { millis } | Self::Failed { millis } | Self::Stopped { millis } => Some(millis),
        }
    }
}

/// A step of a session's start.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartStep {
    /// What it does.
    pub action: StartAction,
    /// How it goes.
    pub progress: StepProgress,
}

/// The steps of a session's start, in their order, one at a time: those to come are known from
/// the first moment; one it turns out not to need goes. Once a step failed or was stopped, none
/// is to come.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct StartSteps(Vec<StartStep>);

impl StartSteps {
    /// `actions`, all to come.
    pub fn new(actions: impl IntoIterator<Item = StartAction>) -> Self {
        let to_come = |action| StartStep {
            action,
            progress: StepProgress::ToCome,
        };
        Self(actions.into_iter().map(to_come).collect())
    }

    /// These, `before` them.
    #[must_use]
    pub fn after(mut self, before: Self) -> Self {
        self.0.splice(0..0, before.0);
        self
    }

    /// Those begun, without those to come.
    #[must_use]
    pub fn begun(mut self) -> Self {
        self.none_to_come();
        self
    }

    /// The steps, in order.
    pub fn iter(&self) -> std::slice::Iter<'_, StartStep> {
        self.0.iter()
    }

    /// Whether there is none.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The first step to come runs.
    pub fn begin(&mut self, now: Timestamp) {
        let next = self.0.iter_mut().find(|step| step.progress == StepProgress::ToCome);
        if let Some(step) = next {
            step.progress = StepProgress::Running { since: now };
        }
    }

    /// The running step is done.
    pub fn done(&mut self, now: Timestamp) {
        self.end(now, |millis| StepProgress::Done { millis });
    }

    /// The running step turned out not to be needed: it goes.
    pub fn not_needed(&mut self) {
        self.0
            .retain(|step| !matches!(step.progress, StepProgress::Running { .. }));
    }

    /// The start failed: at the running step, else at the next one, which could not begin.
    pub fn fail(&mut self, now: Timestamp) {
        if !self.running() {
            self.begin(now);
        }
        self.end(now, |millis| StepProgress::Failed { millis });
        self.none_to_come();
    }

    /// The start failed at `action`, which could not begin: those before it are not done.
    pub fn fail_at(&mut self, action: &StartAction, now: Timestamp) {
        self.0
            .retain(|step| step.progress != StepProgress::ToCome || step.action == *action);
        self.fail(now);
    }

    /// The user stopped it, at the running step.
    pub fn stop(&mut self, now: Timestamp) {
        self.end(now, |millis| StepProgress::Stopped { millis });
        self.none_to_come();
    }

    /// The step that failed, if one did.
    #[must_use]
    pub fn failed(&self) -> Option<&StartAction> {
        let failed = |step: &&StartStep| matches!(step.progress, StepProgress::Failed { .. });
        self.0.iter().find(failed).map(|step| &step.action)
    }

    /// How long they took, or have taken as of `now`, together.
    #[must_use]
    pub fn took(&self, now: Timestamp) -> i64 {
        self.0.iter().filter_map(|step| step.progress.took(now)).sum()
    }

    fn running(&self) -> bool {
        self.0
            .iter()
            .any(|step| matches!(step.progress, StepProgress::Running { .. }))
    }

    fn end(&mut self, now: Timestamp, how: impl Fn(i64) -> StepProgress) {
        for step in &mut self.0 {
            if let StepProgress::Running { .. } = step.progress {
                step.progress = how(step.progress.took(now).unwrap_or_default());
            }
        }
    }

    fn none_to_come(&mut self) {
        self.0.retain(|step| step.progress != StepProgress::ToCome);
    }
}

impl<'a> IntoIterator for &'a StartSteps {
    type Item = &'a StartStep;
    type IntoIter = std::slice::Iter<'a, StartStep>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clone() -> StartAction {
        StartAction::Clone {
            repository: "acme/widget".into(),
        }
    }

    fn worktree() -> StartAction {
        StartAction::Worktree { change: Some(12) }
    }

    fn steps() -> StartSteps {
        StartSteps::new([clone(), worktree(), StartAction::Agent])
    }

    fn progress(steps: &StartSteps) -> Vec<StepProgress> {
        steps.iter().map(|step| step.progress).collect()
    }

    fn actions(steps: &StartSteps) -> Vec<StartAction> {
        steps.iter().map(|step| step.action.clone()).collect()
    }

    #[test]
    fn steps_go_one_after_the_other_each_with_its_time() {
        let mut steps = steps();
        steps.begin(Timestamp(1_000));
        assert_eq!(steps.took(Timestamp(3_000)), 2_000, "the running one counts");
        steps.done(Timestamp(4_000));
        steps.begin(Timestamp(4_000));
        assert_eq!(
            progress(&steps),
            [
                StepProgress::Done { millis: 3_000 },
                StepProgress::Running {
                    since: Timestamp(4_000)
                },
                StepProgress::ToCome,
            ]
        );
        assert_eq!(steps.took(Timestamp(5_000)), 4_000);
    }

    #[test]
    fn a_step_not_needed_goes() {
        let mut steps = steps();
        steps.begin(Timestamp(0));
        steps.not_needed();
        assert_eq!(actions(&steps), [worktree(), StartAction::Agent]);
    }

    #[test]
    fn a_failure_ends_the_start_at_its_step() {
        let mut failed = steps();
        failed.begin(Timestamp(0));
        failed.fail(Timestamp(9_000));
        assert_eq!(progress(&failed), [StepProgress::Failed { millis: 9_000 }]);
        assert_eq!(failed.failed(), Some(&clone()));

        // Between two steps, the next one could not begin.
        let mut between = steps();
        between.begin(Timestamp(0));
        between.done(Timestamp(10));
        between.fail(Timestamp(10));
        assert_eq!(between.failed(), Some(&worktree()));

        let mut agent = steps();
        agent.fail_at(&StartAction::Agent, Timestamp(0));
        assert_eq!(actions(&agent), [StartAction::Agent]);
        assert_eq!(agent.failed(), Some(&StartAction::Agent));
    }

    #[test]
    fn stopped_it_ends_at_its_step_without_a_failure() {
        let mut steps = steps();
        steps.begin(Timestamp(0));
        steps.stop(Timestamp(5));
        assert_eq!(progress(&steps), [StepProgress::Stopped { millis: 5 }]);
        assert_eq!(steps.failed(), None);
    }

    #[test]
    fn they_are_read_back_as_stored() {
        let mut steps = steps();
        steps.begin(Timestamp(0));
        steps.done(Timestamp(5));
        let json = serde_json::to_string(&steps).unwrap();
        assert_eq!(serde_json::from_str::<StartSteps>(&json).unwrap(), steps);
    }
}
