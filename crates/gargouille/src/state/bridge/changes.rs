//! What the changes of a round touch: which lists, items and sessions are read again.

use std::collections::HashSet;

use gargouille_engine::{Change, Changed, InboxList};
use gargouille_model::agent::{SessionKey, Window};
use gargouille_model::{ItemKey, ItemRef};

use super::super::TRANSCRIPT_PAGE;

/// What one round reads for an open session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SessionRead {
    /// Its first read: its last entries.
    Last,
    /// The entries from this one on, after a change.
    From(i64),
    /// Its row only (config options, commands, usage, background list): a change named no
    /// entry.
    Head,
}

impl SessionRead {
    /// The window of its transcript it reads.
    pub(super) fn window(self) -> Window {
        match self {
            Self::Last => Window::Last(TRANSCRIPT_PAGE),
            Self::From(seq) => Window::From(seq),
            Self::Head => Window::Last(0),
        }
    }
}

/// Whether a change of `entity` may change what texts are read against: the containers of the
/// items known, the connections.
pub(super) fn touches_references(entity: Changed) -> bool {
    matches!(
        entity,
        Changed::Item | Changed::Feed | Changed::Connection | Changed::Connections
    )
}

/// Whether `change` may change what open item `name` shows: anything keyed by it (its
/// discussion's folds among them) but its review (a draft, a file viewed), which the review reads
/// itself; and the connections, which say what may be done on it.
pub(super) fn touches_item(change: &Change, name: &str) -> bool {
    change.entity == Changed::Connections || (change.key == name && change.entity != Changed::Review)
}

/// Whether a change of `entity` may change the views: their list, what the open ones keep.
pub(super) fn touches_views(entity: Changed) -> bool {
    entity == Changed::View || touches_inbox(entity)
}

/// Whether any of `touched` may change the views.
pub(super) fn touches_views_any(touched: &[Change]) -> bool {
    touched.iter().any(|change| touches_views(change.entity))
}

/// The entities a change of `entity` touches in the inbox's list.
pub(super) fn touches_inbox(entity: Changed) -> bool {
    // Details touch it too: the rules read an item's reviews; pictures, as its rows show their
    // authors'. Sessions, agents and clones have their own lists; how
    // the user left an item's comments bears on no list.
    !matches!(
        entity,
        Changed::Session
            | Changed::Transcript
            | Changed::Snapshot
            | Changed::Review
            | Changed::Discussion
            | Changed::View
            | Changed::Agents
            | Changed::LocalClones
    )
}

/// An open session, as a round reads it: its key, whether its first read is due, whether it
/// was read, the first entry it holds.
pub(super) type OpenSession = (SessionKey, bool, bool, Option<i64>);

/// The sessions whose sub-agents a round reads: each open session of the top level, and the
/// parent of each open sub-agent, when its first read is due (`due`), when changes were missed
/// (`everything`), or when the list of sessions changed for it or for a session that is not of
/// the top level (a sub-agent's: `touched` keys, `top` those of the top level).
pub(super) fn subagent_reads(
    parents: &[(SessionKey, bool)],
    touched: &[Change],
    top: Option<&HashSet<String>>,
    everything: bool,
) -> Vec<SessionKey> {
    let Some(top) = top else {
        // The list was not read again (or could not be): nothing of it changed, but a first
        // read; every one's when changes were missed.
        return parents
            .iter()
            .filter(|(_, due)| *due || everything)
            .map(|(key, _)| *key)
            .collect();
    };
    let sessions: Vec<&str> = touched
        .iter()
        .filter(|change| change.entity == Changed::Session)
        .map(|change| change.key.as_str())
        .collect();
    let a_child_changed = sessions.iter().any(|key| !top.contains(*key));
    parents
        .iter()
        .filter(|(key, due)| *due || everything || a_child_changed || sessions.contains(&key.0.to_string().as_str()))
        .map(|(key, _)| *key)
        .collect()
}

/// What to read for each open session in this round: its first read, or the entries from the
/// first one a change touched (from the first it holds when that is later: it shows nothing
/// before; all it holds when changes were missed).
pub(super) fn session_reads(
    open: &[OpenSession],
    touched: &[Change],
    everything: bool,
) -> Vec<(SessionKey, SessionRead)> {
    open.iter()
        .filter_map(|&(key, due, loaded, first)| {
            if due {
                return Some((key, SessionRead::Last));
            }
            if !loaded {
                return None;
            }
            if everything {
                return Some((key, first.map_or(SessionRead::Last, SessionRead::From)));
            }
            let name = key.0.to_string();
            let mut changes = touched
                .iter()
                .filter(|change| change.entity == Changed::Transcript && change.key == name)
                .peekable();
            changes.peek()?;
            // A change of its row alone names no entry.
            let read = match changes.filter_map(|change| change.from_seq).min() {
                Some(from) => SessionRead::From(first.map_or(from, |first| from.max(first))),
                None => SessionRead::Head,
            };
            Some((key, read))
        })
        .collect()
}

/// The items stored that a round reads by their key: those its changes touched (`touched`), and
/// those held (`held`) when changes were missed. Those the inbox holds are left to its rows
/// ([`items_outside`]).
pub(super) fn fetched_reads(touched: &[Change], held: Vec<ItemKey>, everything: bool) -> Vec<ItemKey> {
    let mut keys: Vec<ItemKey> = touched
        .iter()
        .filter(|change| change.entity == Changed::Item)
        .filter_map(|change| change.key.parse::<ItemKey>().ok())
        .collect();
    if everything {
        keys.extend(held);
    }
    keys.sort();
    keys.dedup();
    keys
}

/// The stacks whose contents a round reads: those whose details its changes touched (`touched`),
/// and those `held` when changes were missed.
pub(super) fn stack_reads(touched: &[Change], held: Vec<ItemKey>, everything: bool) -> Vec<ItemKey> {
    let mut keys: Vec<ItemKey> = touched
        .iter()
        .filter(|change| change.entity == Changed::Details)
        .filter_map(|change| change.key.parse::<ItemKey>().ok())
        .filter(|key| matches!(key.item(), ItemRef::Stack(_)))
        .collect();
    if everything {
        keys.extend(held);
    }
    keys.sort();
    keys.dedup();
    keys
}

/// The items among `items` the inbox's `list` does not hold (all of them when it was not read:
/// nothing it holds changed).
pub(super) fn items_outside(
    items: Vec<gargouille_model::Item>,
    list: Option<&InboxList>,
) -> Vec<gargouille_model::Item> {
    let Some(list) = list else { return items };
    let in_inbox: HashSet<&ItemKey> = list.rows.iter().map(|row| &row.item.key).collect();
    items.into_iter().filter(|item| !in_inbox.contains(&item.key)).collect()
}

/// The `open` items a round's changes touched (`touched`), or all of them when changes were
/// missed (`everything`): read again.
pub(super) fn open_item_reads(open: Vec<ItemKey>, touched: &[Change], everything: bool) -> Vec<ItemKey> {
    open.into_iter()
        .filter(|key| {
            let name = key.to_string();
            everything || touched.iter().any(|change| touches_item(change, &name))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn transcript(key: i64, from_seq: Option<i64>) -> Change {
        Change {
            entity: Changed::Transcript,
            key: key.to_string(),
            from_seq,
        }
    }

    #[test]
    fn an_open_item_is_read_again_for_its_own_changes_not_its_reviews_drafts() {
        let key = "github:github.com/acme/widget!12";
        let change = |entity| Change {
            entity,
            key: key.to_owned(),
            from_seq: None,
        };
        assert!(touches_item(&change(Changed::Details), key));
        assert!(touches_item(&change(Changed::ItemState), key));
        assert!(touches_item(&change(Changed::Avatars), key), "its people's pictures");
        assert!(!touches_item(&change(Changed::Review), key), "a draft or a file viewed");
        assert!(
            touches_item(&change(Changed::Discussion), key),
            "a comment folded or opened"
        );
        assert!(!touches_item(
            &change(Changed::Details),
            "github:github.com/acme/widget!13"
        ));
        let connections = Change {
            key: String::new(),
            ..change(Changed::Connections)
        };
        assert!(touches_item(&connections, key), "what may be done on it");
    }

    #[test]
    fn a_view_made_or_edited_reads_the_views_again_not_the_inbox() {
        assert!(!touches_inbox(Changed::View), "the inbox does not change with a view");
        assert!(touches_inbox(Changed::Avatars), "its rows show their authors' pictures");
        assert!(touches_views(Changed::View));
        assert!(touches_views(Changed::Feed), "the views read what the inbox does");
        assert!(!touches_views(Changed::Session));
    }

    #[test]
    fn a_comment_folded_or_opened_reads_neither_the_inbox_nor_the_views() {
        assert!(
            !touches_inbox(Changed::Discussion),
            "no bearing on attention or sorting"
        );
        assert!(!touches_views(Changed::Discussion), "nor on what a view lists");
    }

    #[test]
    fn the_lists_change_with_details_and_models() {
        assert!(touches_inbox(Changed::Details), "the rules read an item's reviews");
        assert!(
            touches_inbox(Changed::Models),
            "sorted by the agent once a model briefs"
        );
    }

    #[test]
    fn an_open_session_reads_only_from_the_first_entry_changed() {
        let (one, two, three) = (SessionKey(1), SessionKey(2), SessionKey(3));
        let open = [
            (one, false, true, Some(40)),
            (two, true, false, None),
            (three, false, false, None),
        ];
        let touched = [
            transcript(1, Some(52)),
            transcript(1, Some(47)),
            transcript(1, None),
            transcript(3, Some(1)),
        ];
        let mut reads = session_reads(&open, &touched, false);
        reads.sort_by_key(|(key, _)| *key);
        assert!(
            matches!(reads[0], (key, SessionRead::From(47)) if key == one),
            "{reads:?}"
        );
        assert!(
            matches!(reads[1], (key, SessionRead::Last) if key == two),
            "its first read"
        );
        assert_eq!(reads.len(), 2, "not read yet, and not due: nothing");
        // Before what it holds: from what it holds; missed changes: all it holds.
        let reads = session_reads(&open[..1], &[transcript(1, Some(3))], false);
        assert!(matches!(reads[0].1, SessionRead::From(40)));
        let reads = session_reads(&open[..1], &[], true);
        assert!(matches!(reads[0].1, SessionRead::From(40)));
        assert_eq!(session_reads(&open[..1], &[], false), []);
        // A change of its row alone (config options, usage…): its row only.
        let reads = session_reads(&open[..1], &[transcript(1, None)], false);
        assert_eq!(reads, [(one, SessionRead::Head)]);
    }

    #[test]
    fn sub_agents_are_read_when_their_list_may_have_changed() {
        let (parent, other) = (SessionKey(1), SessionKey(2));
        let parents = [(parent, false), (other, true)];
        let session = |key: &str| Change {
            entity: Changed::Session,
            key: key.into(),
            from_seq: None,
        };
        let top: HashSet<String> = ["1".to_owned(), "2".to_owned()].into();
        // Not read again: only a first read.
        assert_eq!(subagent_reads(&parents, &[], None, false), [other]);
        // A session of the top level changed: its own.
        assert_eq!(
            subagent_reads(&parents, &[session("1")], Some(&top), false),
            [parent, other]
        );
        assert_eq!(
            subagent_reads(&[(parent, false)], &[session("2")], Some(&top), false),
            []
        );
        // A sub-agent changed: every parent's.
        assert_eq!(
            subagent_reads(&[(parent, false)], &[session("9")], Some(&top), false),
            [parent]
        );
        assert_eq!(subagent_reads(&[(parent, false)], &[], Some(&top), true), [parent]);
        // Changes were missed and the list could not be read: every one's all the same.
        assert_eq!(subagent_reads(&parents, &[], None, true), [parent, other]);
    }
}
