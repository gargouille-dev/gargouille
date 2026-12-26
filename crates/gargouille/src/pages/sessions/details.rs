//! What the details panel says of an open session: where it runs (in git: its worktree, its
//! branch, the clone, its snapshots), how full its context is and what it cost, and its
//! sub-agents. Drawn from the session's shared [`SessionModel`]; every action goes through the
//! engine. Its background work shows above its composer
//! ([`SessionBackground`](super::background::SessionBackground)).

use std::collections::HashMap;
use std::sync::Arc;

use gargouille_engine::Engine;
use gargouille_model::agent::{SessionAbout, SessionKey, SessionState, SessionStatus, SessionSummary, Usage, Worktree};
use gargouille_ui::{
    AgentStatus, Alert, AlertVariant, Button, ButtonVariant, Collapsible, DescriptionList, IconName, Item, ItemSize,
    tokens::{ControlSize, Space},
};
use gpui_kit::prelude::*;
use gpui_kit::{Context, ElementId, Entity, EventEmitter, SharedString, Subscription, Task, Window, div};

use super::{OpenSession, agent_state};
use crate::state::{SessionModel, explain, session_title};
use crate::text;

/// The details of one open session.
pub struct SessionDetails {
    engine: Arc<Engine>,
    model: Entity<SessionModel>,
    /// The cancels on their way, by what they cancel.
    cancelling: HashMap<String, Task<()>>,
    error: Option<SharedString>,
    _model: Subscription,
}

impl std::fmt::Debug for SessionDetails {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionDetails")
            .field("error", &self.error)
            .finish_non_exhaustive()
    }
}

impl EventEmitter<OpenSession> for SessionDetails {}

impl SessionDetails {
    /// The details of `model`'s session.
    pub fn new(engine: Arc<Engine>, model: Entity<SessionModel>, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(&model, |_, _, cx| cx.notify());
        Self {
            engine,
            model,
            cancelling: HashMap::new(),
            error: None,
            _model: observe,
        }
    }

    /// Cancels `what` with `call`; what refused it is said.
    fn cancelling(&mut self, what: String, call: gargouille_engine::Handle<()>, cx: &mut Context<Self>) {
        self.error = None;
        let key = what.clone();
        let task = cx.spawn(async move |details, cx| {
            let outcome = call.await;
            let _ = details.update(cx, |details, cx| {
                details.cancelling.remove(&key);
                if let Err(error) = outcome {
                    details.error = Some(explain(&error));
                }
                cx.notify();
            });
        });
        self.cancelling.insert(what, task);
        cx.notify();
    }

    /// Cancels the work of sub-agent `child`.
    pub fn cancel_subagent(&mut self, child: SessionKey, cx: &mut Context<Self>) {
        let call = self.engine.cancel_subagent(child);
        self.cancelling(format!("subagent:{}", child.0), call, cx);
    }

    fn render_summary(
        engine: &Engine,
        summary: &SessionSummary,
        usage: Option<&Usage>,
        git: Option<(&Worktree, usize)>,
    ) -> DescriptionList {
        let status = text(match summary.status {
            SessionStatus::Open => "session.status.open",
            SessionStatus::Detached => "session.status.detached",
            SessionStatus::Closed => "session.status.closed",
        });
        let mut list = DescriptionList::new("session-details", text("session.details"))
            .vertical(true)
            .item(text("session.details.folder"), summary.folder.display().to_string())
            .item(text("session.details.status"), status);
        if let Some(SessionAbout::Item(key)) = &summary.about {
            list = list.item(text("session.details.about"), engine.reference(key));
        }
        if let Some((worktree, snapshots)) = git {
            list = list
                .item(
                    text("session.details.repository"),
                    format!("{} · {}", worktree.repository, worktree.connection),
                )
                .item(
                    text("session.details.branch"),
                    worktree
                        .branch
                        .clone()
                        .map_or_else(|| text("session.details.in_clone"), SharedString::from),
                );
            if worktree.created {
                list = list.item(text("session.details.clone"), worktree.clone.display().to_string());
            }
            list = list.item(text("session.details.snapshots"), snapshots.to_string());
        }
        if let Some(usage) = usage {
            list = list.item(text("session.details.context"), context_said(usage));
            if let Some(cost) = &usage.cost {
                list = list.item(text("session.details.cost"), cost_said(cost.amount, &cost.currency));
            }
        }
        list
    }

    fn render_subagents(&self, children: &[SessionSummary], cx: &mut Context<Self>) -> Collapsible {
        let rows = children.iter().map(|child| {
            let id = format!("subagent-{}", child.key.0);
            let state = child
                .subagent
                .as_ref()
                .and_then(|subagent| subagent.state.as_ref())
                .map(crate::state::subagent_state);
            let (dot, label) = agent_state(
                child.status,
                state.as_ref(),
                crate::state::background_count(child),
                child.unread,
            );
            let title: SharedString = session_title(&self.engine, child).into();
            let key = child.key;
            let cancel = subagent_cancellable(child);
            let mut item = Item::new(ElementId::Name(id.clone().into()))
                .size(ItemSize::Sm)
                .title(title.clone())
                .label(rust_i18n::t!("session.subagent.label", title = title, state = label).into_owned())
                .link(true)
                .action(AgentStatus::new(
                    (ElementId::Name(id.clone().into()), "state"),
                    dot,
                    label,
                ))
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(OpenSession(key))));
            if let Some(description) = child
                .subagent
                .as_ref()
                .and_then(|subagent| subagent.description.clone())
            {
                item = item.description(description);
            }
            if cancel {
                let what = format!("subagent:{}", key.0);
                item = item.action(
                    Button::icon(
                        (ElementId::Name(id.into()), "cancel"),
                        IconName::CircleX,
                        rust_i18n::t!("session.subagent.cancel", title = title).into_owned(),
                    )
                    .variant(ButtonVariant::Ghost)
                    .size(ControlSize::Sm)
                    .loading(self.cancelling.contains_key(&what))
                    .on_click(cx.listener(move |details, _, _, cx| details.cancel_subagent(key, cx))),
                );
            }
            item
        });
        Collapsible::new("session-subagents", text("session.subagents"))
            .count(children.len())
            .open(true)
            .content(div().flex().flex_col().gap(Space::Xxs).children(rows))
    }
}

/// Whether sub-agent `child` may be cancelled: its parent says it may be, and it works (as its
/// tab says: only while an agent runs for it, never on a state stored before a detach or close).
pub(super) fn subagent_cancellable(child: &SessionSummary) -> bool {
    if child.status != SessionStatus::Open {
        return false;
    }
    let state = child
        .subagent
        .as_ref()
        .and_then(|subagent| subagent.state.as_ref())
        .map(crate::state::subagent_state);
    let live = matches!(state, Some(SessionState::Running | SessionState::RequiresAction));
    child
        .subagent
        .as_ref()
        .is_some_and(|subagent| subagent.capabilities.cancel)
        && live
}

/// How full the context is, in words: its share and its tokens.
pub(crate) fn context_said(usage: &Usage) -> String {
    rust_i18n::t!(
        "session.usage.context",
        share = share(usage.used, usage.size),
        used = thousands(usage.used),
        size = thousands(usage.size)
    )
    .into_owned()
}

/// The share of `size` that `used` is, in percent, between 0 and 100.
pub(crate) fn share(used: u64, size: u64) -> u64 {
    if size == 0 {
        return 0;
    }
    used.min(size) * 100 / size
}

/// `number` with its thousands apart: `200,000`.
fn thousands(number: u64) -> String {
    let digits = number.to_string();
    let mut said = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            said.push(',');
        }
        said.push(digit);
    }
    said
}

/// What a session cost, written for the user: dollars as `$1.20`, other units after the amount.
pub(crate) fn cost_said(amount: f64, currency: &str) -> String {
    let (prefix, suffix) = if currency == "USD" {
        ("$".to_owned(), String::new())
    } else {
        (String::new(), format!(" {currency}"))
    };
    if amount > 0.0 && amount < 0.01 {
        return format!("< {prefix}0.01{suffix}");
    }
    format!("{prefix}{amount:.2}{suffix}")
}

impl Render for SessionDetails {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (summary, usage, children, git) = {
            let model = self.model.read(cx);
            (
                model.summary().cloned(),
                model.usage().cloned(),
                model
                    .subagents()
                    .map(|children| children.iter().map(|child| child.summary.clone()).collect::<Vec<_>>()),
                model
                    .worktree()
                    .cloned()
                    .map(|worktree| (worktree, model.snapshots().len())),
            )
        };
        div()
            .id("session-details-panel")
            .flex()
            .flex_col()
            .gap(Space::Md)
            .children(summary.map(|summary| {
                Self::render_summary(
                    &self.engine,
                    &summary,
                    usage.as_ref(),
                    git.as_ref().map(|(worktree, snapshots)| (worktree, *snapshots)),
                )
            }))
            .children(
                children
                    .filter(|children| !children.is_empty())
                    .map(|children| self.render_subagents(&children, cx)),
            )
            .children(
                self.error
                    .clone()
                    .map(|error| Alert::new("session-details-problem", AlertVariant::Destructive, error)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sub_agent_is_cancelled_only_while_open_and_working() {
        let child = |status, state, cancel| SessionSummary {
            key: SessionKey(2),
            agent: "fake".into(),
            agent_session: gargouille_model::agent::SessionId("s-child".into()),
            folder: "/tmp".into(),
            additional_directories: Vec::new(),
            about: None,
            title: None,
            agent_title: None,
            created_at: gargouille_model::Timestamp(0),
            updated_at: gargouille_model::Timestamp(0),
            last_message_at: None,
            done_at: None,
            unread: false,
            system_prompt_sent: None,
            status,
            parent: Some(SessionKey(1)),
            subagent: Some(gargouille_model::agent::Subagent {
                title: None,
                description: None,
                capabilities: gargouille_model::agent::SubagentCapabilities { cancel },
                state: Some(state),
            }),
            background: None,
            linked: Vec::new(),
        };
        let running = gargouille_model::agent::SubagentState::Running;
        let waits = gargouille_model::agent::SubagentState::RequiresAction;
        let idle = gargouille_model::agent::SubagentState::Idle { stop_reason: None };
        assert!(subagent_cancellable(&child(SessionStatus::Open, running.clone(), true)));
        assert!(subagent_cancellable(&child(SessionStatus::Open, waits, true)));
        assert!(!subagent_cancellable(&child(
            SessionStatus::Open,
            running.clone(),
            false
        )));
        assert!(!subagent_cancellable(&child(SessionStatus::Open, idle, true)));
        // Its stored state was running, but no agent runs for it any more.
        assert!(!subagent_cancellable(&child(
            SessionStatus::Detached,
            running.clone(),
            true
        )));
        assert!(!subagent_cancellable(&child(SessionStatus::Closed, running, true)));
    }

    #[test]
    fn usage_and_cost_are_written_for_the_user() {
        let usage = Usage {
            used: 54_000,
            size: 200_000,
            cost: None,
        };
        assert_eq!(context_said(&usage), "27% · 54,000 of 200,000 tokens");
        assert_eq!(share(1, 0), 0);
        assert_eq!(cost_said(1.2, "USD"), "$1.20");
        assert_eq!(cost_said(0.001, "USD"), "< $0.01");
        assert_eq!(cost_said(3.0, "credits"), "3.00 credits");
    }
}
