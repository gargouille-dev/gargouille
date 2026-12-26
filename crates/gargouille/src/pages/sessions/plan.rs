//! The checklist a session's agent is on, on its card above the composer: always in view while the
//! conversation goes on, updated in place, folded until the user opens it.

use gargouille_model::agent::{PlanEntry, PlanStatus};
use gargouille_ui::PlanCard;

use crate::text;

/// The card of `steps`; it draws nothing without any.
pub(super) fn card(steps: &[PlanEntry]) -> PlanCard {
    let total = steps.len();
    let done = steps.iter().filter(|step| step.status == PlanStatus::Completed).count();
    let all = if total == 1 {
        "session.plan.done.one"
    } else {
        "session.plan.done.other"
    };
    PlanCard::new(
        "session-plan",
        text("session.plan"),
        rust_i18n::t!("session.plan.progress", done = done, total = total).into_owned(),
    )
    .entries(steps)
    .done(rust_i18n::t!(all, count = total).into_owned())
}
