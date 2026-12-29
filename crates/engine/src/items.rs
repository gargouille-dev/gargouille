//! Items read again on their own (#925): once a session's agent worked (its turn ended, or a
//! follow-up of its own), the item the session is about, the items linked to it and those the
//! agent named in what it said since the user's last message ("I closed acme/widget#12", linked or
//! not; [`MENTIONED`] at most), so that what the agent did to them (merged, labelled, closed) shows
//! in its margin and the inbox.
//!
//! Each read gives the source the validator the previous one stored ([`Connector::item`]): an
//! unchanged item costs one conditional request (none of GitHub's quota) and writes only when it
//! was confirmed. A changed one is stored and published; its details, read at its previous update
//! time, are stale from then on. Only stored items are read, each once, the one asked first (a
//! session's own item) then the newest, [`MAX`] at most of each connection read; one connection's
//! one after another (the connections at the same time). A stack is read with what it holds, and
//! its open changes once the others were. A connection whose quota is spent or low is left alone, as the background details
//! reads leave it ([`details::may_read`]); one that runs out of quota pauses them both, and one
//! that cannot be reached or refuses the token ends its batch.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Instant;

use gargouille_model::agent::{LinkState, SessionAbout, SessionKey};
use gargouille_model::{Container, Item, ItemKey, Timestamp};
use gargouille_source::{Connector, Error as SourceError, Fetched, Validator};

use crate::session::{home, said};
use crate::{Error, Result, Shared, details, stacks};

/// An item to read again, with the validator its previous read gave.
type ToRead = (Item, Option<Validator>);

/// Items of one connection read again at once, at most.
pub(crate) const MAX: usize = details::MAX_PER_ROUND;

/// Items an agent named read again at once, at most, besides those of its session: a message may
/// list many.
pub(crate) const MENTIONED: usize = 10;

/// What a session's items to read again are found from, as stored once its agent is done.
struct Worked {
    /// The item it is about (kept in the session, not among its links).
    about: Option<ItemKey>,
    /// The items linked to it.
    linked: Vec<ItemKey>,
    /// The changes, maybe still open, of the stacks it is linked to or about.
    stacked: Vec<ItemKey>,
    /// What its agent said since the user's last message, the latest first.
    said: Vec<String>,
    /// Where the bare references of what it said are read.
    home: Option<Container>,
}

/// Session `key`'s agent worked and is done (a turn, or a follow-up of its own): the item the
/// session is about, the items linked to it and those the agent named are read again, in the
/// background. Resolves once what it said is read, before the next prompt starts another turn.
pub(crate) async fn work_ended(shared: &Arc<Shared>, key: SessionKey) {
    let hosts = shared.connection_hosts().collect();
    let worked = match shared.store(move |store| store.read(|r| worked(r, key, &hosts))).await {
        Ok(worked) => worked,
        Err(error) => {
            tracing::warn!("cannot list a session's items: {error}");
            return;
        }
    };
    let shared = Arc::clone(shared);
    tokio::spawn(async move {
        let mentioned = mentioned(&shared, &worked).await.unwrap_or_else(|error| {
            tracing::warn!("cannot find the items an agent named: {error}");
            Vec::new()
        });
        let mut keys = worked.linked;
        keys.extend(mentioned);
        refresh(&shared, worked.about, keys, worked.stacked).await;
    });
}

fn worked(r: &gargouille_store::Reader<'_>, key: SessionKey, hosts: &home::Hosts) -> gargouille_store::Result<Worked> {
    let about = r
        .session(key)?
        .and_then(|session| session.about)
        .map(|SessionAbout::Item(item)| item);
    let linked: Vec<ItemKey> = r
        .session_links(key)?
        .into_iter()
        .filter(|link| link.state == LinkState::Linked)
        .map(|link| link.item)
        .collect();
    let stacked = stacks::open_changes_of(r, linked.iter().chain(&about))?;
    Ok(Worked {
        about,
        linked,
        stacked,
        said: said::since_prompt(r, key)?,
        home: home::read_in(r, key, hosts)?,
    })
}

/// The stored items the agent named, its latest message's first, none of those its session has
/// already; [`MENTIONED`] at most.
async fn mentioned(shared: &Shared, worked: &Worked) -> Result<Vec<ItemKey>> {
    if worked.said.is_empty() {
        return Ok(Vec::new());
    }
    let context = crate::round::context(shared, worked.home.clone()).await?;
    let mut seen: HashSet<ItemKey> = worked
        .linked
        .iter()
        .chain(&worked.about)
        .chain(&worked.stacked)
        .cloned()
        .collect();
    // A number may be an issue or a pull request: the stored one is it.
    let named: Vec<ItemKey> = worked
        .said
        .iter()
        .flat_map(|text| gargouille_source::find_references(&shared.kinds, text, &context))
        .flat_map(|found| found.candidates)
        .filter(|candidate| seen.insert(candidate.clone()))
        .collect();
    if named.is_empty() {
        return Ok(Vec::new());
    }
    shared
        .store(move |store| {
            store.read(|r| {
                let mut stored = Vec::new();
                for key in named {
                    if stored.len() == MENTIONED {
                        break;
                    }
                    if r.item(&key)?.is_some() {
                        stored.push(key);
                    }
                }
                Ok(stored)
            })
        })
        .await
}

/// Reads `first`, `keys` and `last` again from their sources, conditionally: see the module's
/// documentation. In that order, whatever their update times: the cap on each connection never
/// leaves `first` out, and `last` (the many changes a stack may hold) takes only what the others
/// leave.
pub(crate) async fn refresh(shared: &Shared, first: Option<ItemKey>, keys: Vec<ItemKey>, last: Vec<ItemKey>) {
    if (first.is_none() && keys.is_empty() && last.is_empty()) || crate::ready(shared).await.is_err() {
        return;
    }
    let now = Instant::now();
    let stored = match shared
        .store(move |store| store.read(|r| stored(r, first.as_ref(), keys, last)))
        .await
    {
        Ok(stored) => stored,
        Err(error) => {
            tracing::warn!("cannot read the items to read again: {error}");
            return;
        }
    };
    let mut by_connection: Vec<(Arc<dyn Connector>, Vec<ToRead>)> = Vec::new();
    let mut skipped = HashSet::new();
    for (item, validator) in stored {
        if let Some((_, items)) = by_connection
            .iter_mut()
            .find(|(_, items)| items[0].0.connection == item.connection)
        {
            if items.len() < MAX {
                items.push((item, validator));
            }
            continue;
        }
        if skipped.contains(&item.connection) {
            continue;
        }
        match shared.connector(&item.connection) {
            Ok(connector) if details::may_read(shared, &item.connection, now) => {
                by_connection.push((connector, vec![(item, validator)]));
            }
            _ => {
                tracing::debug!(
                    connection = item.connection,
                    "items not read again: not connected or limited"
                );
                skipped.insert(item.connection);
            }
        }
    }
    futures::future::join_all(
        by_connection
            .into_iter()
            .map(|(connector, items)| read_connection(shared, connector, items, now)),
    )
    .await;
}

/// The stored ones of `first`, `keys` and `last`, each once with its validator: `first`, then
/// `keys`, then `last`, each newest first.
fn stored(
    r: &gargouille_store::Reader<'_>,
    first: Option<&ItemKey>,
    keys: Vec<ItemKey>,
    last: Vec<ItemKey>,
) -> gargouille_store::Result<Vec<ToRead>> {
    let mut seen = HashSet::new();
    let mut stored = Vec::new();
    let after = keys.len() + usize::from(first.is_some());
    for (at, key) in first.cloned().into_iter().chain(keys).chain(last).enumerate() {
        if !seen.insert(key.clone()) {
            continue;
        }
        if let Some(item) = r.item(&key)? {
            stored.push((at >= after, item, r.item_validator(&key)?.map(Validator)));
        }
    }
    stored.sort_by_key(|(last, item, _)| (Some(&item.key) != first, *last, std::cmp::Reverse(item.updated_at)));
    Ok(stored
        .into_iter()
        .map(|(_, item, validator)| (item, validator))
        .collect())
}

/// Reads `items` of one connection again, one after another; stops when the source cannot
/// answer.
async fn read_connection(shared: &Shared, connector: Arc<dyn Connector>, items: Vec<ToRead>, now: Instant) {
    for (item, validator) in items {
        match read(shared, connector.as_ref(), &item.key, validator.as_ref()).await {
            // What a stack holds, and its checks, are its details.
            Ok(_) if stacks::is_stack(&item.key) => {
                if let Err(error) = crate::refresh_details(shared, item.key.clone()).await {
                    tracing::info!(item = %item.key, "cannot read what a stack holds again: {error}");
                }
            }
            Ok(_) => {}
            Err(Error::Source(SourceError::NotFound)) => {
                tracing::debug!(item = %item.key, "an item read again is not there");
            }
            Err(Error::Source(SourceError::RateLimited { reset_at })) => {
                tracing::info!(connection = item.connection, "quota spent: items read again wait");
                details::pause_until_reset(shared, &item.connection, reset_at, now);
                return;
            }
            Err(Error::Source(error @ (SourceError::Unreachable(_) | SourceError::Unauthorized(_)))) => {
                tracing::info!(connection = item.connection, "items not read again: {error}");
                return;
            }
            Err(error) => tracing::warn!(connection = item.connection, "cannot read an item again: {error}"),
        }
    }
}

/// Reads `key` with `validator` and stores what its source answered; the change is published. The
/// update time of the item stored; `None` when it did not change.
pub(crate) async fn read(
    shared: &Shared,
    connector: &dyn Connector,
    key: &ItemKey,
    validator: Option<&Validator>,
) -> Result<Option<Timestamp>> {
    let fetched = connector.item(key, validator).await?;
    let (key, now) = (key.clone(), Timestamp::now());
    let (version, commit) = shared
        .store(move |store| {
            store.write(|w| {
                match &fetched {
                    Fetched::Fresh { value, validator } => {
                        w.put_item_read(value, validator.as_ref().map(|v| v.0.as_str()), now)?;
                    }
                    Fetched::Unchanged => w.item_confirmed(&key, now)?,
                }
                Ok(match fetched {
                    Fetched::Fresh { value, .. } => Some(value.updated_at),
                    Fetched::Unchanged => None,
                })
            })
        })
        .await?;
    shared.publish(commit);
    Ok(version)
}
