//! The one path every write to a source takes: logged before it is sent, finished after,
//! follow-ups logged on their own with their parent.

use std::sync::Arc;

use futures::future::BoxFuture;
use gargouille_model::{Action, ItemKey, Timestamp, UserAction};
use gargouille_source::{Receipt, Target};
use gargouille_store::Origin;

use crate::{Error, Result, Shared};

/// Performs `action` on `key` through the connection that read it; what the user did at their
/// click is then told in the sessions about the item ([`crate::agents::events::tell`]), once the
/// source took it: a write that failed tells nothing.
pub(crate) fn perform(
    shared: Arc<Shared>,
    key: ItemKey,
    action: Action,
    origin: Origin,
    parent: Option<i64>,
) -> BoxFuture<'static, Result<Receipt>> {
    Box::pin(async move {
        let did = (origin == Origin::Click).then(|| UserAction::of(&action)).flatten();
        let receipt = send(Arc::clone(&shared), key.clone(), action, origin, parent).await?;
        if let Some(did) = did {
            crate::agents::events::tell(&shared, &key, did).await;
        }
        Ok(receipt)
    })
}

/// Performs `action` on `key` through the connection that read it, logged, its follow-ups after
/// it; what it did is told by the caller.
fn send(
    shared: Arc<Shared>,
    key: ItemKey,
    action: Action,
    origin: Origin,
    parent: Option<i64>,
) -> BoxFuture<'static, Result<Receipt>> {
    Box::pin(async move {
        let lookup = key.clone();
        let item = shared
            .store(move |store| store.read(|r| r.item(&lookup)))
            .await?
            .ok_or_else(|| Error::UnknownItem(key.clone()))?;
        crate::ready(&shared).await?;
        let connector = shared.connector(&item.connection)?;
        let (lookup, connection) = (key.clone(), item.connection.clone());
        let thread = shared
            .store(move |store| store.read(|r| r.thread(&lookup, &connection)))
            .await?;
        let target = Target {
            key: key.clone(),
            thread,
        };

        let (log_key, connection, name, payload) = (
            key.clone(),
            item.connection.clone(),
            action.name(),
            serde_json::to_value(&action).ok(),
        );
        let id = shared
            .write(move |w| {
                w.start_write(
                    &log_key,
                    &connection,
                    name,
                    payload.as_ref(),
                    origin,
                    parent,
                    Timestamp::now(),
                )
            })
            .await?;

        let outcome = connector.perform(&target, &action).await;
        let error = outcome.as_ref().err().map(ToString::to_string);
        let link = outcome.as_ref().ok().and_then(|receipt| receipt.link.clone());
        shared
            .write(move |w| w.finish_write(id, error.as_deref(), link.as_deref()))
            .await?;

        let receipt = outcome?;
        if changes_the_item(&action) {
            read_again(&shared, connector.as_ref(), &key).await;
        }
        if matches!(action, Action::Review { .. } | Action::Reply { .. }) {
            // Its reviews and threads changed: shown as the source has them now.
            if let Err(error) = crate::refresh_details(&shared, key.clone()).await {
                tracing::debug!(item = %key, "details not read again after a review: {error}");
            }
        }
        for follow_up in receipt.follow_ups.clone() {
            // A failed follow-up is logged; it does not undo the write it follows.
            if let Err(error) = send(Arc::clone(&shared), key.clone(), follow_up, Origin::FollowUp, Some(id)).await {
                tracing::warn!(item = %key, "follow-up failed: {error}");
            }
        }
        Ok(receipt)
    })
}

/// Whether `action` changes what the stored item says (its state): it is read again after it,
/// or the panel would show it as it was until the next sync.
fn changes_the_item(action: &Action) -> bool {
    matches!(
        action,
        Action::Close { .. }
            | Action::Transition { .. }
            | Action::AssignToMe
            | Action::Merge { .. }
            | Action::ReadyForReview
    )
}

/// Reads `key` again from its source and stores it, when the source can look it up; the write
/// it follows stands either way.
async fn read_again(shared: &Arc<Shared>, connector: &dyn gargouille_source::Connector, key: &ItemKey) {
    let found = connector
        .lookup(&gargouille_source::Lookup::Reference(key.clone()))
        .await;
    let item = match found {
        Ok(items) => items.into_iter().find(|item| item.key == *key),
        Err(error) => {
            tracing::debug!(item = %key, "not read again after a write: {error}");
            None
        }
    };
    let Some(item) = item else { return };
    match shared.store(move |store| store.write(|w| w.put_item(&item))).await {
        Ok(((), commit)) => shared.publish(commit),
        Err(error) => tracing::warn!(item = %key, "the item read again is not stored: {error}"),
    }
}

/// Marks `key` done here at once (the inbox updates; told in the sessions about it, when the user
/// did it), then at its source when it can.
pub(crate) async fn mark_done(shared: Arc<Shared>, key: ItemKey, origin: Origin) -> Result<()> {
    let lookup = key.clone();
    let item = shared
        .store(move |store| store.read(|r| r.item(&lookup)))
        .await?
        .ok_or_else(|| Error::UnknownItem(key.clone()))?;
    let local = key.clone();
    shared.write(move |w| w.mark_done(&local, Timestamp::now())).await?;
    // Done: what the user did, told in the sessions about it whatever the source says.
    if origin == Origin::Click {
        crate::agents::events::tell(&shared, &key, UserAction::MarkedDone).await;
    }

    crate::ready(&shared).await?;
    // Done here already; the source must hear of it too, or the caller is told why not.
    let connector = shared.connector(&item.connection)?;
    // Done at a source is a feed entry's (a notification, a todo): without one, there is
    // nothing to tell it.
    let (lookup, connection) = (key.clone(), item.connection.clone());
    let listed = shared
        .store(move |store| store.read(|r| r.thread(&lookup, &connection)))
        .await?
        .is_some();
    if !listed {
        return Ok(());
    }
    if connector.actions(&item, &[]).contains(&Action::MarkDone) {
        send(shared, key, Action::MarkDone, origin, None).await?;
    }
    Ok(())
}
