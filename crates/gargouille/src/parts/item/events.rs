//! What happened to an item, as its source tells (#411): each event on a line of the item's
//! timeline, before its brief and its conversation, drawn as the kit's [`Marker`].

use gargouille_model::{Happened, ReviewState, Section, SourceEvent, Timestamp};
use gargouille_ui::{IconName, Marker};
use gpui_kit::SharedString;

use crate::common::words::{short_time, text};

/// An event, in the words and icon its line takes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventShown {
    /// When it happened.
    pub(crate) at: Timestamp,
    pub(crate) icon: IconName,
    /// What happened: "ada requested your review".
    pub(crate) text: SharedString,
    /// The user did it.
    pub(crate) by_me: bool,
    /// What happened, as its source told it: what a conversation telling the same act matches.
    pub(crate) what: Happened,
}

impl EventShown {
    /// Its line, the `n`-th of the item's events, its time said as seen at `now`.
    pub(crate) fn marker(&self, n: usize, now: Timestamp) -> Marker {
        Marker::new(format!("item-event-{n}"), self.icon, self.text.clone()).time(short_time(self.at, now))
    }
}

/// The events of `sections`, oldest first, as their lines say them.
pub(crate) fn shown(sections: &[Section]) -> Vec<EventShown> {
    sections
        .iter()
        .find_map(|section| match section {
            Section::Events(events) => Some(events),
            _ => None,
        })
        .map_or_default(|events| events.iter().map(event_shown).collect())
}

/// `event` in its line's words and icon.
fn event_shown(event: &SourceEvent) -> EventShown {
    let who: String = if event.by_me {
        text("item.event.you").to_string()
    } else if event.actor.is_empty() {
        text("item.event.someone").to_string()
    } else {
        event.actor.clone()
    };
    let (key, icon) = key_and_icon(event);
    let (mut whom, mut label, mut from, mut to, mut field, mut value, mut count) = ("", "", "", "", "", "", 0);
    match &event.what {
        Happened::ReviewRequested { reviewer: person, .. }
        | Happened::ReviewRequestRemoved { reviewer: person, .. }
        | Happened::Assigned { assignee: person, .. }
        | Happened::Unassigned { assignee: person, .. } => whom = person,
        Happened::Pushed { commits } => count = *commits,
        Happened::Labelled { label: name } | Happened::Unlabelled { label: name } => label = name,
        Happened::Renamed { from: was, to: is } | Happened::Moved { from: was, to: is } => (from, to) = (was, is),
        Happened::Changed { field: name, to: is } => (field, to) = (name, is),
        Happened::Added { field: name, value: it } | Happened::Removed { field: name, value: it } => {
            (field, value) = (name, it);
        }
        _ => {}
    }
    let said = rust_i18n::t!(
        &key,
        who = who,
        whom = whom,
        count = count,
        label = label,
        from = from,
        to = to,
        field = field,
        value = value
    );
    EventShown {
        at: event.at,
        icon,
        text: said.into_owned().into(),
        by_me: event.by_me,
        what: event.what.clone(),
    }
}

/// The translation key of `event`'s words, and its icon. Who was asked or assigned may be the user
/// ("your review") or the one who did it ("self-assigned").
fn key_and_icon(event: &SourceEvent) -> (String, IconName) {
    let person = |name: &str, mine: bool, key: &str| -> String {
        if mine && event.by_me || (!event.actor.is_empty() && name.eq_ignore_ascii_case(&event.actor)) {
            format!("{key}.self")
        } else if mine {
            format!("{key}.you")
        } else {
            key.to_owned()
        }
    };
    let (key, icon) = match &event.what {
        Happened::ReviewRequested { reviewer, of_me } => {
            return (person(reviewer, *of_me, "item.event.review_requested"), IconName::Eye);
        }
        Happened::ReviewRequestRemoved { reviewer, of_me } => {
            return (
                person(reviewer, *of_me, "item.event.review_request_removed"),
                IconName::EyeOff,
            );
        }
        Happened::Assigned { assignee, to_me } => {
            return (person(assignee, *to_me, "item.event.assigned"), IconName::User);
        }
        Happened::Unassigned { assignee, to_me } => {
            return (person(assignee, *to_me, "item.event.unassigned"), IconName::User);
        }
        Happened::Reviewed { verdict } => match verdict {
            ReviewState::Approved => ("item.event.approved", IconName::Check),
            ReviewState::ChangesRequested => ("item.event.changes_requested", IconName::FileDiff),
            ReviewState::Dismissed => ("item.event.dismissed", IconName::EyeOff),
            ReviewState::Commented | ReviewState::Requested => ("item.event.reviewed", IconName::MessageSquare),
        },
        Happened::Pushed { commits: 1 } => ("item.event.pushed.one", IconName::GitCommitHorizontal),
        Happened::Pushed { .. } => ("item.event.pushed.other", IconName::GitCommitHorizontal),
        Happened::ForcePushed => ("item.event.force_pushed", IconName::GitCommitHorizontal),
        Happened::Labelled { .. } => ("item.event.labelled", IconName::Tag),
        Happened::Unlabelled { .. } => ("item.event.unlabelled", IconName::Tag),
        Happened::Closed => ("item.event.closed", IconName::CircleSlash),
        Happened::Reopened => ("item.event.reopened", IconName::CircleDot),
        Happened::Merged => ("item.event.merged", IconName::GitMerge),
        Happened::MarkedReady => ("item.event.marked_ready", IconName::GitPullRequest),
        Happened::MarkedDraft => ("item.event.marked_draft", IconName::GitPullRequestDraft),
        Happened::Renamed { .. } => ("item.event.renamed", IconName::Pencil),
        Happened::Moved { from, .. } if from.is_empty() => ("item.event.moved.to", IconName::ArrowRight),
        Happened::Moved { .. } => ("item.event.moved", IconName::ArrowRight),
        Happened::Changed { to, .. } if to.is_empty() => ("item.event.changed.cleared", IconName::Pencil),
        Happened::Changed { .. } => ("item.event.changed", IconName::Pencil),
        Happened::Added { .. } => ("item.event.added", IconName::Pencil),
        Happened::Removed { .. } => ("item.event.removed", IconName::Pencil),
    };
    (key.to_owned(), icon)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(actor: &str, by_me: bool, what: Happened) -> (String, IconName) {
        let shown = event_shown(&SourceEvent {
            actor: actor.into(),
            by_me,
            at: Timestamp(0),
            what,
        });
        (shown.text.to_string(), shown.icon)
    }

    #[test]
    fn each_event_says_who_did_what_to_whom() {
        let asked = |reviewer: &str, of_me| Happened::ReviewRequested {
            reviewer: reviewer.into(),
            of_me,
        };
        assert_eq!(
            said("ada", false, asked("me", true)),
            ("ada requested your review".into(), IconName::Eye)
        );
        assert_eq!(
            said("ada", false, asked("@core", false)).0,
            "ada requested a review from @core"
        );
        assert_eq!(
            said(
                "me",
                true,
                Happened::Reviewed {
                    verdict: ReviewState::Approved
                }
            ),
            ("You approved".into(), IconName::Check)
        );
        assert_eq!(
            said("ada", false, Happened::Pushed { commits: 1 }).0,
            "ada pushed 1 commit"
        );
        assert_eq!(
            said("ada", false, Happened::Pushed { commits: 3 }).0,
            "ada pushed 3 commits"
        );
        assert_eq!(
            said(
                "ada",
                false,
                Happened::Assigned {
                    assignee: "Ada".into(),
                    to_me: false
                }
            )
            .0,
            "ada self-assigned"
        );
        assert_eq!(
            said(
                "me",
                true,
                Happened::Assigned {
                    assignee: "me".into(),
                    to_me: true
                }
            )
            .0,
            "You self-assigned"
        );
        assert_eq!(
            said("", false, Happened::Unlabelled { label: "wip".into() }),
            ("Someone removed the label wip".into(), IconName::Tag)
        );
        assert_eq!(
            said(
                "Rae",
                false,
                Happened::Moved {
                    from: "To Do".into(),
                    to: "In Progress".into()
                }
            )
            .0,
            "Rae moved from To Do to In Progress"
        );
        // As a conversation says what the user did there (#582).
        assert_eq!(said("me", true, Happened::Merged).0, "You merged");
        assert_eq!(said("me", true, Happened::Closed).0, "You closed");
        assert_eq!(said("me", true, Happened::MarkedReady).0, "You marked ready for review");
        assert_eq!(
            said(
                "Rae",
                false,
                Happened::Removed {
                    field: "fix versions".into(),
                    value: "4.17".into()
                }
            )
            .0,
            "Rae removed 4.17 from fix versions"
        );
        assert_eq!(
            said(
                "Rae",
                false,
                Happened::Changed {
                    field: "priority".into(),
                    to: String::new()
                }
            )
            .0,
            "Rae cleared priority"
        );
    }
}
