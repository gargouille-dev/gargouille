//! A ticket's details, as sections.

use gargouille_model::{
    Comment, Discussion, Fact, Happened, ItemKey, Link, Relation, Section, SourceEvent, Timestamp, Transition,
};
use gargouille_source::Result;
use gargouille_source::http::Request;

use crate::{JiraConnector, KIND, api, text, time};

/// The latest comments kept: the rows count them from the source's total.
const COMMENTS: usize = gargouille_model::LATEST_COMMENTS;
/// The fields the panel reads.
const FIELDS: &str =
    "summary,status,issuetype,priority,assignee,reporter,fixVersions,parent,issuelinks,description,comment";

/// The fields holding one value whose changes are events of their own beyond status, assignee and
/// summary, as the changelog names them, and as the item's facts do: what a reader follows; the
/// description, the rank, the time logged are not.
const FOLLOWED: &[(&str, &str)] = &[("priority", "priority"), ("issuetype", "type"), ("duedate", "due date")];

/// The followed fields holding several values (labels apart), each change adding or removing one.
const FOLLOWED_LISTS: &[(&str, &str)] = &[
    ("Fix Version", "fix versions"),
    ("Version", "affects versions"),
    ("Component", "components"),
];

/// Description, facts, links, the latest comments and events of ticket `key`, and where it may
/// move next.
pub(crate) async fn ticket(connector: &JiraConnector, key: &str) -> Result<Vec<Section>> {
    let (issue, me) = futures::try_join!(read(connector, key), connector.my_names())?;
    let events = issue
        .changelog
        .map_or_default(|changelog| events(changelog.histories, &me));
    let fields = issue.fields;
    let status = fields.status.as_ref().map(|status| status.name.clone());
    // Where it is already is no move.
    let transitions: Vec<Transition> = issue
        .transitions
        .into_iter()
        .filter_map(|transition| {
            let to = transition.to?.name;
            (Some(&to) != status.as_ref()).then_some(Transition { id: transition.id, to })
        })
        .collect();

    let mut facts = Vec::new();
    let mut fact = |label: &str, value: Option<String>| {
        if let Some(value) = value.filter(|value| !value.is_empty()) {
            facts.push(Fact {
                label: label.to_owned(),
                value,
                branch: None,
            });
        }
    };
    fact("status", fields.status.as_ref().map(|status| status.name.clone()));
    fact("type", fields.issuetype.as_ref().map(|kind| kind.name.clone()));
    fact(
        "priority",
        fields.priority.as_ref().map(|priority| priority.name.clone()),
    );
    fact(
        "assignee",
        fields.assignee.as_ref().map(|user| user.display_name.clone()),
    );
    fact(
        "reporter",
        fields.reporter.as_ref().map(|user| user.display_name.clone()),
    );
    let versions: Vec<&str> = fields
        .fix_versions
        .iter()
        .map(|version| version.name.as_str())
        .collect();
    fact("fix versions", Some(versions.join(", ")));

    let ticket = |key: &str| ItemKey::ticket(KIND, &connector.host, key);
    let mut links: Vec<Link> = fields
        .parent
        .iter()
        .map(|parent| Link {
            relation: Relation::Parent,
            key: ticket(&parent.key),
        })
        .collect();
    links.extend(fields.issuelinks.iter().filter_map(|link| {
        let blocks = link.kind.name.eq_ignore_ascii_case("blocks");
        match (&link.outward_issue, &link.inward_issue) {
            (Some(other), _) => Some(Link {
                relation: if blocks { Relation::Blocks } else { Relation::Related },
                key: ticket(&other.key),
            }),
            (None, Some(other)) => Some(Link {
                relation: if blocks { Relation::BlockedBy } else { Relation::Related },
                key: ticket(&other.key),
            }),
            (None, None) => None,
        }
    }));

    // Without the field, how many there are is not known.
    let (comments, total) = fields
        .comment
        .map_or((Vec::new(), None), |comments| (comments.comments, Some(comments.total)));
    let mut comments: Vec<Comment> = comments
        .into_iter()
        .map(|comment| Comment {
            id: comment.id,
            author_is_bot: comment.author.as_ref().is_some_and(api::User::is_bot),
            avatar: comment.author.as_ref().and_then(api::User::avatar),
            author: comment.author.map_or_default(|author| author.display_name),
            body: text::plain(&comment.body),
            at: time(&comment.created).unwrap_or(Timestamp(0)),
            review: None,
            on_code: false,
        })
        .collect();
    let skip = comments.len().saturating_sub(COMMENTS);
    comments.drain(..skip);

    Ok(vec![
        Section::Description(text::plain(&fields.description)),
        Section::Facts(facts),
        Section::Links(links),
        Section::Discussion(Discussion { comments, total }),
        Section::Transitions(transitions),
        Section::Events(events),
    ])
}

/// Ticket `key` with its fields, where it may move and what happened to it.
async fn read(connector: &JiraConnector, key: &str) -> Result<api::Issue> {
    connector
        .read
        .send(
            Request::get(format!("/issue/{key}"))
                .query("fields", FIELDS)
                .query("expand", "transitions,changelog"),
        )
        .await?
        .json()
}

/// What `histories` tell, the latest oldest first; the user's (`me`: what names them, their id,
/// name or key) said so.
fn events(histories: Vec<api::History>, me: &[String]) -> Vec<SourceEvent> {
    let is_me = |name: Option<&str>| name.is_some_and(|name| me.iter().any(|mine| mine == name));
    let mut events = Vec::new();
    for history in histories {
        let Some(at) = time(&history.created) else { continue };
        let by_me = history
            .author
            .as_ref()
            .is_some_and(|author| is_me(author.id()) || is_me(author.key.as_deref()));
        let actor = history.author.map_or_default(|author| author.display_name);
        for item in history.items {
            for what in happened(item, &is_me) {
                events.push(SourceEvent {
                    actor: actor.clone(),
                    by_me,
                    at,
                    what,
                });
            }
        }
    }
    gargouille_model::latest_events(events)
}

/// What a field's change says happened: a move, someone (un)assigned, a new title, labels
/// removed and added, a followed field set, a value added to or removed from a followed list;
/// nothing for the others. `is_me` says whether an account named in it is the user.
fn happened(item: api::HistoryItem, is_me: &dyn Fn(Option<&str>) -> bool) -> Vec<Happened> {
    let named = |field: &str, names: &[(&str, &str)]| {
        names
            .iter()
            .find(|(id, _)| *id == field)
            .map(|(_, name)| (*name).to_owned())
    };
    match item.field.as_str() {
        "status" => vec![Happened::Moved {
            from: item.from_string,
            to: item.to_string,
        }],
        "assignee" if item.to_string.is_empty() => vec![Happened::Unassigned {
            to_me: is_me(item.from.as_deref()),
            assignee: item.from_string,
        }],
        "assignee" => vec![Happened::Assigned {
            to_me: is_me(item.to.as_deref()),
            assignee: item.to_string,
        }],
        "summary" => vec![Happened::Renamed {
            from: item.from_string,
            to: item.to_string,
        }],
        "labels" => {
            let before: Vec<&str> = item.from_string.split_whitespace().collect();
            let after: Vec<&str> = item.to_string.split_whitespace().collect();
            let removed = before
                .iter()
                .filter(|label| !after.contains(label))
                .map(|label| Happened::Unlabelled {
                    label: (*label).to_owned(),
                });
            let added = after
                .iter()
                .filter(|label| !before.contains(label))
                .map(|label| Happened::Labelled {
                    label: (*label).to_owned(),
                });
            removed.chain(added).collect()
        }
        field => {
            if let Some(field) = named(field, FOLLOWED) {
                return vec![Happened::Changed {
                    field,
                    to: item.to_string,
                }];
            }
            let Some(field) = named(field, FOLLOWED_LISTS) else {
                return Vec::new();
            };
            // One value each: added, or removed.
            if item.to_string.is_empty() {
                vec![Happened::Removed {
                    field,
                    value: item.from_string,
                }]
            } else {
                vec![Happened::Added {
                    field,
                    value: item.to_string,
                }]
            }
        }
    }
}
