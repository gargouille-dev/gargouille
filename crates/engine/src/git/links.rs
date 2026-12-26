//! What a turn worked on: the pull and merge requests named in its tool calls (their content and
//! input), and the items of any kind its agent names in its last message, usually its summary
//! (#1026). Each source finds its own references
//! ([`find_references`](gargouille_source::find_references)). Offered for linking, never linked.

use std::collections::HashSet;

use gargouille_model::agent::{Entry, SessionAbout, SessionKey, ToolContent, Window};
use gargouille_model::{ItemKey, ItemRef};
use gargouille_source::ReferenceContext;

use crate::agents::{home, said};
use crate::{Result, Shared, fetch};

/// How many items one turn's tool calls offer, at most: a short list to choose from.
const OFFERED: usize = 10;

/// How many pull or merge requests a tool's output may name, or items a message, and still be the
/// agent's work on them (one it created, one it viewed, its base): more is a listing
/// (`gh pr list`, a log).
const NAMED_BY_WORK: usize = 3;

/// The pull and merge requests the tool calls of session `key` worked on since the user's last
/// message, up to entry `end`, in order:
/// what one call gives a tool or prints when it names a few (a listing of many, a text written,
/// is not work on them, #884), none of those `known` already; [`OFFERED`] at most.
pub(crate) async fn in_tool_calls(
    shared: &Shared,
    key: SessionKey,
    end: i64,
    known: &HashSet<ItemKey>,
) -> Result<Vec<ItemKey>> {
    let hosts = shared.connection_hosts().collect();
    let (home, texts) = shared
        .store(move |store| {
            store.read(|r| {
                let Some(prompt) = r.last_user_message(key)? else {
                    return Ok((None, Vec::new()));
                };
                let Some(turn) = r.transcript_window(key, Window::From(prompt))? else {
                    return Ok((None, Vec::new()));
                };
                // Each tool call's input, and its output's texts.
                let mut texts = Vec::new();
                for entry in turn.entries.iter().take_while(|entry| entry.seq <= end) {
                    if !matches!(entry.entry, Entry::ToolCall(_)) {
                        continue;
                    }
                    let Some(body) = r.tool_call_content(key, entry.seq)? else {
                        continue;
                    };
                    let output: Vec<String> = body
                        .content
                        .into_iter()
                        .flatten()
                        .filter_map(|content| match content {
                            ToolContent::Text(text) => Some(text),
                            _ => None,
                        })
                        .collect();
                    texts.push((body.raw_input, output));
                }
                Ok((home::read_in(r, key, &hosts)?, texts))
            })
        })
        .await?;
    let context = ReferenceContext {
        home,
        hosts: shared.source_hosts(),
        containers: Vec::new(),
    };
    // Only what is surely a pull or merge request: a bare `#12` may be an issue.
    let changes = |text: &str| -> Vec<ItemKey> {
        let mut named = Vec::new();
        for reference in gargouille_source::find_references(&shared.kinds, text, &context) {
            if let Some(candidate) = reference.candidates.first()
                && matches!(candidate.item(), ItemRef::Change(_))
                && !named.contains(candidate)
            {
                named.push(candidate.clone());
            }
        }
        named
    };
    let mut found: Vec<ItemKey> = Vec::new();
    for (input, output) in &texts {
        // A few named in one call is work on them; more is a listing, or a text written (a
        // changelog), whether given to the tool or printed by it.
        let given = input.as_deref().map_or_default(changes);
        let printed: Vec<ItemKey> = output
            .iter()
            .flat_map(|text| changes(text))
            .fold(Vec::new(), |mut all, item| {
                if !all.contains(&item) {
                    all.push(item);
                }
                all
            });
        for named in [given, printed] {
            if named.len() > NAMED_BY_WORK {
                continue;
            }
            for item in named {
                if found.len() < OFFERED && !known.contains(&item) && !found.contains(&item) {
                    found.push(item);
                }
            }
        }
    }
    Ok(found)
}

/// What the agent names in its last message, none of it known to the session.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Named {
    /// The items stored.
    pub(crate) stored: Vec<ItemKey>,
    /// Those that are not, each as its candidates (a number may be an issue's or a pull
    /// request's): their source tells which it is ([`fetch::named`]).
    pub(crate) unread: Vec<Vec<ItemKey>>,
}

/// The items, of any kind, session `key`'s agent names in the last message it sent since the
/// user's, up to entry `end`: none when it names more than [`NAMED_BY_WORK`], nor any `known` already. Reads the
/// store only.
pub(crate) async fn in_last_message(
    shared: &Shared,
    key: SessionKey,
    end: i64,
    known: &HashSet<ItemKey>,
) -> Result<Named> {
    let hosts = shared.connection_hosts().collect();
    let (home, last) = shared
        .store(move |store| {
            store.read(|r| {
                let last = said::since_prompt(r, key, Some(end))?.into_iter().next();
                Ok((home::read_in(r, key, &hosts)?, last))
            })
        })
        .await?;
    let Some(last) = last else {
        return Ok(Named::default());
    };
    let context = crate::round::context(shared, home).await?;
    let mut named = distinct(
        gargouille_source::find_references(&shared.kinds, &last, &context)
            .into_iter()
            .map(|found| found.candidates),
    );
    if named.len() > NAMED_BY_WORK {
        return Ok(Named::default());
    }
    named.retain(|candidates| !candidates.iter().any(|candidate| known.contains(candidate)));
    if named.is_empty() {
        return Ok(Named::default());
    }
    shared
        .store(move |store| {
            store.read(|r| {
                let mut found = Named::default();
                for candidates in named {
                    match fetch::stored(r, &candidates)? {
                        Some(item) => found.stored.push(item),
                        None => found.unread.push(candidates),
                    }
                }
                Ok(found)
            })
        })
        .await
}

/// Each item of `named` once, as its candidates: two sharing one name the same item, the fewer
/// candidates telling more (a link says it is a pull request, a number does not).
fn distinct(named: impl IntoIterator<Item = Vec<ItemKey>>) -> Vec<Vec<ItemKey>> {
    let mut items: Vec<Vec<ItemKey>> = Vec::new();
    for candidates in named {
        match items
            .iter_mut()
            .find(|item| item.iter().any(|key| candidates.contains(key)))
        {
            Some(item) if candidates.len() < item.len() => *item = candidates,
            Some(_) => {}
            None => items.push(candidates),
        }
    }
    items
}

/// What session `key` knows already, never offered again nor counted in a turn's few: its links,
/// whatever their state (offered, linked, dismissed), and the item it is about.
pub(crate) async fn known(shared: &Shared, key: SessionKey) -> Result<HashSet<ItemKey>> {
    shared
        .store(move |store| {
            store.read(|r| {
                let mut known: HashSet<ItemKey> = r.session_links(key)?.into_iter().map(|link| link.item).collect();
                if let Some(SessionAbout::Item(item)) = r.session(key)?.and_then(|session| session.about) {
                    known.insert(item);
                }
                Ok(known)
            })
        })
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_item_named_twice_is_one_and_its_link_tells_what_it_is() {
        let issue = |number| ItemKey::issue("github", "github.com", "acme/widget", number);
        let change = |number| ItemKey::change("github", "github.com", "acme/widget", number);
        let either = |number| vec![issue(number), change(number)];
        assert_eq!(
            distinct([
                either(1),
                vec![change(1)],
                either(2),
                vec![change(3)],
                either(3),
                either(2)
            ]),
            [vec![change(1)], either(2), vec![change(3)]]
        );
    }
}
