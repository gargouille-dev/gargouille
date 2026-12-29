//! What a turn worked on: the pull and merge requests named in its tool calls (their content and
//! input), and the items of any kind its agent names in its last message, usually its summary
//! (#1026). Each source finds its own references
//! ([`find_references`](gargouille_source::find_references)). Offered for linking, never linked.
//!
//! A stack of changes is one item however many it holds: named among many of them (what opening
//! it prints), it is the work, and they are not a listing's.
//!
//! Offered in the background as the work ends ([`offer_stored`], [`offer_unread`]), whether the
//! session works in git or not; the user links or dismisses them.

use std::collections::HashSet;

use gargouille_model::agent::{
    Entry, LinkFound, LinkState, SessionAbout, SessionKey, SessionLink, ToolContent, Window,
};
use gargouille_model::{Container, ItemKey, ItemRef, Timestamp};
use gargouille_source::ReferenceContext;

use crate::session::{home, said};
use crate::{Engine, Error, Handle, Result, Shared, fetch, stacks};

/// How many items one turn's tool calls offer, at most: a short list to choose from.
const OFFERED: usize = 10;

/// How many pull or merge requests a tool's output may name, or items a message, and still be the
/// agent's work on them (one it created, one it viewed, its base): more is a listing
/// (`gh pr list`, a log).
const NAMED_BY_WORK: usize = 3;

/// What a session's agent did since the user's last message, as it was when read: what it worked on
/// is told from it, whatever the agent does next.
#[derive(Debug, Default)]
pub(crate) struct Worked {
    /// The repository its bare references are in.
    home: Option<Container>,
    /// Each tool call's input, and its output's texts, in order.
    calls: Vec<(Option<String>, Vec<String>)>,
    /// The last message it sent.
    said: Option<String>,
}

/// Reads what session `key`'s agent did since the user's last message.
async fn read(shared: &Shared, key: SessionKey) -> Result<Worked> {
    let hosts = shared.connections.now().hosts();
    shared
        .store(move |store| {
            store.read(|r| {
                let Some(prompt) = r.last_user_message(key)? else {
                    return Ok(Worked::default());
                };
                let Some(turn) = r.transcript_window(key, Window::From(prompt))? else {
                    return Ok(Worked::default());
                };
                let mut calls = Vec::new();
                for entry in &turn.entries {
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
                    calls.push((body.raw_input, output));
                }
                Ok(Worked {
                    home: home::read_in(r, key, &hosts)?,
                    calls,
                    said: said::since_prompt(r, key)?.into_iter().next(),
                })
            })
        })
        .await
}

/// The pull and merge requests the tool calls of `worked` worked on, in order:
/// what one call gives a tool or prints when it names a few (a listing of many, a text written,
/// is not work on them, #884), none of those `known` already; [`OFFERED`] at most.
fn in_tool_calls(shared: &Shared, worked: &Worked, known: &HashSet<ItemKey>) -> Vec<ItemKey> {
    let context = ReferenceContext {
        home: worked.home.clone(),
        hosts: shared.connections.now().source_hosts(),
        containers: Vec::new(),
    };
    // Only what is surely a pull or merge request, or a stack of them: a bare `#12` may be an issue.
    let changes = |text: &str| -> Vec<ItemKey> {
        let mut named = Vec::new();
        for reference in gargouille_source::find_references(&shared.kinds, text, &context) {
            if let Some(candidate) = reference.candidates.first()
                && matches!(candidate.item(), ItemRef::Change(_) | ItemRef::Stack(_))
                && !named.contains(candidate)
            {
                named.push(candidate.clone());
            }
        }
        named
    };
    let mut found: Vec<ItemKey> = Vec::new();
    for (input, output) in &worked.calls {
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
        for mut named in [given, printed] {
            if named.len() > NAMED_BY_WORK {
                named = work_of(named);
            }
            for item in named {
                if found.len() < OFFERED && !known.contains(&item) && !found.contains(&item) {
                    found.push(item);
                }
            }
        }
    }
    found
}

/// How many items a message may name and still have those not stored read from their source, to
/// find the stack among them: a summary names a stack and some of its changes, each by a number that
/// does not say what it is. More is a changelog, a list.
const READ_FOR_A_STACK: usize = 20;

/// What the agent names in its last message, none of it known to the session.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Named {
    /// The items stored.
    pub(crate) stored: Vec<ItemKey>,
    /// Those that are not, each as its candidates (a number may be an issue's or a pull
    /// request's): their source tells which it is ([`fetch::named`]).
    pub(crate) unread: Vec<Vec<ItemKey>>,
    /// It names more than its work ([`NAMED_BY_WORK`]): only the stacks among them may be offered
    /// ([`work_of`]).
    pub(crate) listing: bool,
}

/// What a message that names `items`, more than its work, is about: the stacks among them, unless
/// they are a list too.
fn work_of(mut items: Vec<ItemKey>) -> Vec<ItemKey> {
    items.retain(stacks::is_stack);
    if items.len() > NAMED_BY_WORK {
        items.clear();
    }
    items
}

/// The items, of any kind, the last message of `worked` names, none `known` already. Naming more
/// than [`NAMED_BY_WORK`], it is a listing, whose stacks alone count; past [`READ_FOR_A_STACK`],
/// those stored or linked to. Reads the store only.
async fn in_last_message(shared: &Shared, worked: &Worked, known: &HashSet<ItemKey>) -> Result<Named> {
    let Some(last) = &worked.said else {
        return Ok(Named::default());
    };
    let context = crate::round::context(shared, worked.home.clone()).await?;
    let mut named = distinct(
        gargouille_source::find_references(&shared.kinds, last, &context)
            .into_iter()
            .map(|found| found.candidates),
    );
    let count = named.len();
    let listing = count > NAMED_BY_WORK;
    named.retain(|candidates| !candidates.iter().any(|candidate| known.contains(candidate)));
    if named.is_empty() {
        return Ok(Named::default());
    }
    shared
        .store(move |store| {
            store.read(|r| {
                let mut found = Named {
                    listing,
                    ..Named::default()
                };
                for candidates in named {
                    match fetch::stored(r, &candidates)? {
                        Some(item) => found.stored.push(item),
                        // Only what may be a stack, of a listing; of a long one, only what is.
                        None if listing && !candidates.iter().any(stacks::is_stack) => {}
                        None if count > READ_FOR_A_STACK && !candidates.iter().all(stacks::is_stack) => {}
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
/// whatever their state (offered, linked, dismissed), the item it is about, and the changes of
/// the stacks among them.
async fn known(shared: &Shared, key: SessionKey) -> Result<HashSet<ItemKey>> {
    shared
        .store(move |store| {
            store.read(|r| {
                let mut known: HashSet<ItemKey> = r.session_links(key)?.into_iter().map(|link| link.item).collect();
                if let Some(SessionAbout::Item(item)) = r.session(key)?.and_then(|session| session.about) {
                    known.insert(item);
                }
                known.extend(stacks::changes_of(r, &known)?);
                Ok(known)
            })
        })
        .await
}

/// What session `key`'s agent did since the user's last message: read as its work
/// ends, before anything that may take long: it may go on meanwhile, and what it does then is
/// offered when that ends. Nothing when it cannot be read, logged.
pub(crate) async fn worked(shared: &Shared, key: SessionKey) -> Worked {
    read(shared, key).await.unwrap_or_else(|error| {
        tracing::warn!(%key, "cannot read what the agent worked on: {error}");
        Worked::default()
    })
}

/// Offers for linking what session `key`'s agent `worked` on: the pull or merge requests in its tool
/// calls, the items in its last message. What is left of that message is returned to
/// [`offer_unread`]: the items not stored, and all of a listing, only what it is about being
/// offered, told once the whole of it is read. The session's lock is held.
pub(super) async fn offer_stored(shared: &Shared, key: SessionKey, worked: &Worked) -> Named {
    // What the session knows already uses up none of these few.
    let mut known = known_links(shared, key).await;
    let mut found = in_tool_calls(shared, worked, &known);
    // Offered already: not read from its source to tell what it is.
    known.extend(found.iter().cloned());
    let mut named = in_last_message(shared, worked, &known).await.unwrap_or_else(|error| {
        tracing::warn!(%key, "cannot find the items the agent named: {error}");
        Named::default()
    });
    if !named.listing {
        found.append(&mut named.stored);
    }
    suggest(shared, key, found).await;
    named
}

/// Offers what is left of `named` ([`offer_stored`]): those its source has, or the stacks among
/// them when it is a listing. The session's lock is not held: the next prompt does not wait for a
/// forge.
pub(super) async fn offer_unread(shared: &Shared, key: SessionKey, named: Named) {
    let mut read = named.stored;
    for candidates in &named.unread {
        match crate::fetch::named(shared, candidates).await {
            Ok(item) => read.extend(item),
            Err(error) => tracing::debug!(%key, "cannot read an item the agent named: {error}"),
        }
    }
    if named.listing {
        read = work_of(read);
    }
    if read.is_empty() {
        return;
    }
    // Its source may name it otherwise (an issue moved to another repository).
    let known = known_links(shared, key).await;
    read.retain(|item| !known.contains(item));
    suggest(shared, key, read).await;
}

/// What session `key` knows already ([`known`]); nothing when it cannot be read, logged.
async fn known_links(shared: &Shared, key: SessionKey) -> HashSet<ItemKey> {
    known(shared, key).await.unwrap_or_else(|error| {
        tracing::warn!(%key, "cannot read the session's links: {error}");
        HashSet::new()
    })
}

/// Offers `items`, named by the agent, for linking to session `key`.
async fn suggest(shared: &Shared, key: SessionKey, items: Vec<ItemKey>) {
    if items.is_empty() {
        return;
    }
    let found: Vec<(ItemKey, LinkFound)> = items.into_iter().map(|item| (item, LinkFound::Named)).collect();
    let now = Timestamp::now();
    if let Err(error) = shared.write(move |w| w.suggest_links(key, &found, now)).await {
        tracing::warn!(%key, "cannot offer what the agent worked on: {error}");
    }
}

impl Engine {
    /// The pull and merge requests linked to `session`, offered for linking at the end of its
    /// turns (named in its tool calls, or items of any kind in its agent's last message), or
    /// dismissed; once the last turn's end is done, but for the items still being read from their
    /// source. A new
    /// offer is published as a [`Changed::Session`](crate::Changed::Session).
    pub fn session_links(&self, session: SessionKey) -> Handle<Vec<SessionLink>> {
        self.spawn(move |shared| {
            Box::pin(async move {
                let lock = shared.workspaces.lock(session);
                let _held = lock.lock().await;
                shared
                    .store(move |store| store.read(|r| r.session_links(session)))
                    .await
            })
        })
    }

    /// The user links `item` to `session` (one offered, or any).
    pub fn link_item(&self, session: SessionKey, item: ItemKey) -> Handle<()> {
        self.set_links(session, vec![item], LinkState::Linked)
    }

    /// The user dismisses `item` for `session`: it is not offered again.
    pub fn dismiss_link(&self, session: SessionKey, item: ItemKey) -> Handle<()> {
        self.set_links(session, vec![item], LinkState::Dismissed)
    }

    /// The user links `items` to `session` at once (what its turns offered: Link all), in one
    /// write.
    pub fn link_items(&self, session: SessionKey, items: Vec<ItemKey>) -> Handle<()> {
        self.set_links(session, items, LinkState::Linked)
    }

    /// The user dismisses `items` for `session` at once (Dismiss all), in one write: none is
    /// offered again.
    pub fn dismiss_links(&self, session: SessionKey, items: Vec<ItemKey>) -> Handle<()> {
        self.set_links(session, items, LinkState::Dismissed)
    }

    fn set_links(&self, session: SessionKey, items: Vec<ItemKey>, state: LinkState) -> Handle<()> {
        self.spawn(move |shared| {
            Box::pin(async move {
                let now = Timestamp::now();
                // Nothing to set: nothing written.
                if items.is_empty() {
                    return Ok(());
                }
                let stored = shared
                    .write(move |w| {
                        for item in &items {
                            // No such session: none of them is.
                            if !w.set_link(session, item, state, LinkFound::User, now)? {
                                return Ok(false);
                            }
                        }
                        Ok(true)
                    })
                    .await?;
                if stored {
                    Ok(())
                } else {
                    Err(Error::UnknownSession(session))
                }
            })
        })
    }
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
