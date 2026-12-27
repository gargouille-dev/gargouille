//! What the stacks of changes a session is linked to hold: read from their stored details, so
//! that a change is known to be in a stack without being asked about.

use std::sync::Arc;
use std::time::Instant;

use gargouille_model::{Item, ItemKey, ItemRef, Section, Stack};

use crate::{Result, Shared, details, fetch};

/// Whether `key` is a stack's.
pub(crate) fn is_stack(key: &ItemKey) -> bool {
    matches!(key.item(), ItemRef::Stack(_))
}

/// What stack `key` holds, as stored; `None` when its details were not read, or for any other
/// item.
pub(crate) fn stored(r: &gargouille_store::Reader<'_>, key: &ItemKey) -> gargouille_store::Result<Option<Stack>> {
    if !is_stack(key) {
        return Ok(None);
    }
    Ok(r.details(key)?.and_then(|details| {
        details.sections.into_iter().find_map(|section| match section {
            Section::Stack(stack) => Some(stack),
            _ => None,
        })
    }))
}

/// Whether stack `item` is no longer what its details (`sections`) say: a change of it was merged
/// or joined it, or it was closed. Its item is then read again too: its state is said there.
pub(crate) fn moved(item: &Item, sections: &[Section]) -> bool {
    sections.iter().any(|section| {
        matches!(section, Section::Stack(stack)
            if Some(stack.progress()) != item.stack || stack.state() != item.state)
    })
}

/// The changes of the stacks among `keys` that may still be open, as stored: what is merged or
/// closed is not read again for its stack.
pub(crate) fn open_changes_of<'a>(
    r: &gargouille_store::Reader<'_>,
    keys: impl IntoIterator<Item = &'a ItemKey>,
) -> gargouille_store::Result<Vec<ItemKey>> {
    let mut changes = Vec::new();
    for key in keys {
        if let Some(stack) = stored(r, key)? {
            let open = stack.changes.into_iter().filter(|change| change.state.may_be_open());
            changes.extend(open.map(|change| change.key));
        }
    }
    Ok(changes)
}

/// The changes of the stacks among `keys`, as stored.
pub(crate) fn changes_of<'a>(
    r: &gargouille_store::Reader<'_>,
    keys: impl IntoIterator<Item = &'a ItemKey>,
) -> gargouille_store::Result<Vec<ItemKey>> {
    let mut changes = Vec::new();
    for key in keys {
        if let Some(stack) = stored(r, key)? {
            changes.extend(stack.changes.into_iter().map(|change| change.key));
        }
    }
    Ok(changes)
}

/// The stacks among `keys` as stored, in their order. Those never read are read from their source
/// in the background: the change published says when they are there.
pub(crate) async fn of(shared: &Arc<Shared>, keys: Vec<ItemKey>) -> Result<Vec<(ItemKey, Stack)>> {
    let (found, unread) = shared
        .store(move |store| {
            store.read(|r| {
                let (mut found, mut unread) = (Vec::new(), Vec::new());
                for key in keys.into_iter().filter(is_stack) {
                    match stored(r, &key)? {
                        Some(stack) => found.push((key, stack)),
                        None => unread.push(key),
                    }
                }
                Ok((found, unread))
            })
        })
        .await?;
    if !unread.is_empty() {
        let shared = Arc::clone(shared);
        tokio::spawn(async move {
            for key in unread {
                if let Err(error) = read(&shared, &key).await {
                    tracing::info!(%key, "cannot read a stack: {error}");
                }
            }
        });
    }
    Ok(found)
}

/// Reads stack `key`, its item when it is not stored (a read of it in flight waited for), and what
/// it holds, unless another asked for it and it was read meanwhile; nothing while its connection's
/// quota is low.
async fn read(shared: &Shared, key: &ItemKey) -> Result<()> {
    if fetch::named(shared, std::slice::from_ref(key)).await?.is_none() {
        return Ok(());
    }
    let lookup = key.clone();
    let unread = shared
        .store(move |store| {
            store.read(|r| match stored(r, &lookup)? {
                Some(_) => Ok(None),
                None => r.item(&lookup),
            })
        })
        .await?;
    match unread {
        Some(item) if details::may_read(shared, &item.connection, Instant::now()) => {
            crate::refresh_details(shared, item.key).await
        }
        Some(_) | None => Ok(()),
    }
}

/// Change `key`'s details were read: the stack they say it is in is read again when what is stored
/// of it does not agree (it joined it since, others did). One never read is left to who shows it.
pub(crate) async fn follow(shared: &Shared, key: ItemKey) -> Result<()> {
    let outdated = shared
        .store(move |store| {
            store.read(|r| {
                let place = r.details(&key)?.and_then(|details| {
                    details.sections.into_iter().find_map(|section| match section {
                        Section::InStack(place) => Some(place),
                        _ => None,
                    })
                });
                let Some(place) = place else { return Ok(None) };
                let agrees = stored(r, &place.stack)?.is_none_or(|stack| {
                    let at = usize::try_from(place.position).unwrap_or(usize::MAX).checked_sub(1);
                    stack.progress().changes == place.size
                        && at
                            .and_then(|at| stack.changes.get(at))
                            .is_some_and(|change| change.key == key)
                });
                Ok((!agrees).then_some(place.stack))
            })
        })
        .await?;
    match outdated {
        Some(stack) => crate::refresh_details(shared, stack).await,
        None => Ok(()),
    }
}
