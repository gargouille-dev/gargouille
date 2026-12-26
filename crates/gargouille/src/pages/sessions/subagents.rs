//! A session's sub-agents at work, on their card above the composer: how far each one is, without
//! opening it. Those at work and those waiting for the user show, in the order they started; one
//! that failed until the user opens it or writes again. One that is done leaves its row, and the
//! card's header counts it. The details panel lists every one.

use std::collections::HashMap;
use std::sync::Arc;

use gargouille_engine::Engine;
use gargouille_model::agent::{
    PlanStatus, SessionKey, SessionStatus, StopReason, SubagentProgress, SubagentState, SubagentStop,
};
use gargouille_ui::{LineStatus, SubagentList, SubagentRow, tokens::Space};
use gpui_kit::prelude::*;
use gpui_kit::{Context, ElementId, Entity, EventEmitter, SharedString, Subscription, Task, Window, div};

use super::details::subagent_cancellable;
use super::{OpenSession, problem_alert};
use crate::state::{SessionModel, explain, session_title};
use crate::text;

/// The most rows shown before "+2 more".
const ROWS: usize = 3;

/// The sub-agents at work of one open session.
pub struct SessionSubagents {
    engine: Arc<Engine>,
    model: Entity<SessionModel>,
    /// Whether the card is open: until the user folds it.
    open: bool,
    /// The cancels on their way.
    cancelling: HashMap<SessionKey, Task<()>>,
    error: Option<SharedString>,
    _model: Subscription,
}

impl std::fmt::Debug for SessionSubagents {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionSubagents")
            .field("open", &self.open)
            .field("error", &self.error)
            .finish_non_exhaustive()
    }
}

impl EventEmitter<OpenSession> for SessionSubagents {}

/// Where a sub-agent stands, for the card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Standing {
    /// It has a row: it works, waits for the user, or failed.
    Row(LineStatus),
    /// It is done: the header counts it.
    Done,
    /// The card says nothing of it.
    Out,
}

/// Where `child` stands. Nothing for one no agent runs for: its stored state is not current.
fn standing(child: &SubagentProgress) -> Standing {
    let state = child.summary.subagent.as_ref().and_then(|told| told.state.as_ref());
    let (SessionStatus::Open, Some(state)) = (child.summary.status, state) else {
        return Standing::Out;
    };
    match state {
        SubagentState::Running => Standing::Row(LineStatus::Running),
        SubagentState::RequiresAction => Standing::Row(LineStatus::Paused),
        // What ended before the user wrote again is of an earlier exchange.
        SubagentState::Idle { .. } if !child.since_prompt => Standing::Out,
        state if state.failed() => {
            if child.summary.unread {
                Standing::Row(LineStatus::Failed)
            } else {
                Standing::Out
            }
        }
        SubagentState::Idle {
            stop_reason: Some(SubagentStop::Reason(StopReason::Cancelled)),
        }
        | SubagentState::Unknown
        | SubagentState::Other { .. } => Standing::Out,
        SubagentState::Idle { .. } => Standing::Done,
    }
}

/// The places of `rows` as the card shows them: in the order they started, but the first
/// [`ROWS`], the ones in sight, hold those that wait for the user.
fn in_sight_first(rows: &[LineStatus]) -> Vec<usize> {
    let waits = |at: &usize| rows[*at] == LineStatus::Paused;
    let (asking, others): (Vec<usize>, Vec<usize>) = (0..rows.len()).partition(waits);
    let mut sight: Vec<usize> = asking.into_iter().chain(others).collect();
    let mut rest = sight.split_off(sight.len().min(ROWS));
    sight.sort_unstable();
    rest.sort_unstable();
    sight.extend(rest);
    sight
}

/// Where they stand, in a few words: "1 needs you · 2 running · 3 done".
fn summary(rows: &[LineStatus], done: usize) -> String {
    let count = |of| rows.iter().filter(|status| **status == of).count();
    [
        ("session.subagents.needs_you", count(LineStatus::Paused)),
        ("session.subagents.running", count(LineStatus::Running)),
        ("session.subagents.failed", count(LineStatus::Failed)),
        ("session.subagents.done", done),
    ]
    .into_iter()
    .filter(|(_, count)| *count > 0)
    .map(|(key, count)| rust_i18n::t!(key, count = count).into_owned())
    .collect::<Vec<_>>()
    .join(" · ")
}

/// What `child`, in `status`, is on: why it failed, that it waits, its step in progress.
fn activity(child: &SubagentProgress, status: LineStatus) -> Option<SharedString> {
    match status {
        LineStatus::Failed => match child.summary.subagent.as_ref()?.state.as_ref()? {
            SubagentState::Idle {
                stop_reason: Some(SubagentStop::Error { message, .. }),
            } => message.clone().map(SharedString::from),
            _ => None,
        },
        LineStatus::Running => child
            .plan
            .iter()
            .find(|step| step.status == PlanStatus::InProgress)
            .map(|step| step.content.clone().into()),
        _ => None,
    }
}

impl SessionSubagents {
    /// The sub-agents of `model`'s session.
    pub fn new(engine: Arc<Engine>, model: Entity<SessionModel>, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(&model, |_, _, cx| cx.notify());
        Self {
            engine,
            model,
            open: true,
            cancelling: HashMap::new(),
            error: None,
            _model: observe,
        }
    }

    /// Cancels the work of sub-agent `child`; what refused it is said.
    fn cancel(&mut self, child: SessionKey, cx: &mut Context<Self>) {
        if self.cancelling.contains_key(&child) {
            return;
        }
        self.error = None;
        let call = self.engine.cancel_subagent(child);
        let task = cx.spawn(async move |card, cx| {
            let outcome = call.await;
            let _ = card.update(cx, |card, cx| {
                card.cancelling.remove(&child);
                if let Err(error) = outcome {
                    card.error = Some(explain(&error));
                }
                cx.notify();
            });
        });
        self.cancelling.insert(child, task);
        cx.notify();
    }

    fn row(&self, child: &SubagentProgress, status: LineStatus, cx: &mut Context<Self>) -> SubagentRow {
        let key = child.summary.key;
        let title: SharedString = session_title(&self.engine, &child.summary).into();
        let said = text(match status {
            LineStatus::Paused => "session.subagent.needs_you",
            LineStatus::Failed => "session.subagent.failed",
            _ => "session.subagent.running",
        });
        let total = child.plan.len();
        let done = child
            .plan
            .iter()
            .filter(|step| step.status == PlanStatus::Completed)
            .count();
        let progress =
            rust_i18n::t!("session.subagent.progress", title = title, done = done, total = total).into_owned();
        let id = ElementId::Name(format!("session-subagent-{}", key.0).into());
        SubagentRow::new(id, title.clone(), status, said)
            .when_some(activity(child, status), SubagentRow::activity)
            .plan(progress, &child.plan)
            .when(
                subagent_cancellable(&child.summary) && !self.cancelling.contains_key(&key),
                |row| {
                    row.on_cancel(
                        rust_i18n::t!("session.subagent.cancel", title = title).into_owned(),
                        cx.listener(move |card, _, _, cx| card.cancel(key, cx)),
                    )
                },
            )
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(OpenSession(key))))
    }

    /// The card; `None` with no row to show.
    fn card(&self, cx: &mut Context<Self>) -> Option<SubagentList> {
        let children = self.model.read(cx).subagents().unwrap_or_default().to_vec();
        let mut done = 0;
        let mut shown = Vec::new();
        for child in &children {
            match standing(child) {
                Standing::Row(status) => shown.push((child, status)),
                Standing::Done => done += 1,
                Standing::Out => {}
            }
        }
        if shown.is_empty() {
            return None;
        }
        let statuses: Vec<LineStatus> = shown.iter().map(|(_, status)| *status).collect();
        let list = SubagentList::new("session-subagents-card", text("session.subagents"))
            .summary(summary(&statuses, done))
            .open(self.open)
            .on_toggle(cx.listener(|card, open: &bool, _, cx| {
                card.open = *open;
                cx.notify();
            }))
            .max_rows(
                ROWS,
                |count| {
                    rust_i18n::t!("session.subagents.more", count = count)
                        .into_owned()
                        .into()
                },
                text("session.subagents.fewer"),
            );
        Some(in_sight_first(&statuses).into_iter().fold(list, |list, at| {
            let (child, status) = shown[at];
            list.row(self.row(child, status, cx))
        }))
    }
}

impl Render for SessionSubagents {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let card = self.card(cx);
        if card.is_none() && self.error.is_none() {
            // Nothing to say: no room taken either (no gap above the composer).
            return gpui_kit::Empty.into_any_element();
        }
        div()
            .flex()
            .flex_col()
            .gap(Space::Xs)
            .children(card)
            .children(
                self.error
                    .clone()
                    .map(|error| problem_alert("session-subagents-problem", error)),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pages::sessions::tests::subagent;

    fn child(status: SessionStatus, state: SubagentState, unread: bool, since_prompt: bool) -> SubagentProgress {
        let mut child = subagent("a", status, state);
        child.summary.unread = unread;
        child.since_prompt = since_prompt;
        child
    }

    #[test]
    fn a_sub_agent_has_a_row_while_it_works_waits_or_its_failure_is_not_seen() {
        use SessionStatus::{Detached, Open};
        let ended = |stop_reason| SubagentState::Idle { stop_reason };
        let failed = || {
            ended(Some(SubagentStop::Error {
                code: None,
                message: None,
            }))
        };
        let cancelled = ended(Some(SubagentStop::Reason(StopReason::Cancelled)));
        for (what, status, state, unread, since_prompt, expected) in [
            (
                "works",
                Open,
                SubagentState::Running,
                false,
                false,
                Standing::Row(LineStatus::Running),
            ),
            (
                "waits",
                Open,
                SubagentState::RequiresAction,
                false,
                false,
                Standing::Row(LineStatus::Paused),
            ),
            ("failed", Open, failed(), true, true, Standing::Row(LineStatus::Failed)),
            ("failed, opened", Open, failed(), false, true, Standing::Out),
            ("failed, the user wrote", Open, failed(), true, false, Standing::Out),
            ("done", Open, ended(None), true, true, Standing::Done),
            ("done, the user wrote", Open, ended(None), true, false, Standing::Out),
            ("cancelled", Open, cancelled, true, true, Standing::Out),
            (
                "no agent runs",
                Detached,
                SubagentState::Running,
                false,
                true,
                Standing::Out,
            ),
            ("not known", Open, SubagentState::Unknown, false, true, Standing::Out),
        ] {
            assert_eq!(
                standing(&child(status, state, unread, since_prompt)),
                expected,
                "{what}"
            );
        }
    }

    #[test]
    fn rows_keep_their_order_but_one_that_waits_is_never_behind_the_fold() {
        use LineStatus::{Paused, Running};
        assert_eq!(in_sight_first(&[]), Vec::<usize>::new());
        assert_eq!(in_sight_first(&[Running, Paused, Running]), [0, 1, 2], "in its place");
        assert_eq!(
            in_sight_first(&[Running, Running, Running, Running, Paused]),
            [0, 1, 4, 2, 3],
            "the last in sight makes room"
        );
        assert_eq!(in_sight_first(&[Paused; 5]), [0, 1, 2, 3, 4]);
    }

    #[test]
    fn the_header_counts_those_that_need_the_user_first() {
        use LineStatus::{Failed, Paused, Running};
        assert_eq!(
            summary(&[Running, Paused, Failed, Running], 3),
            "1 needs you · 2 running · 1 failed · 3 done"
        );
        assert_eq!(summary(&[Running], 0), "1 running");
    }
}
