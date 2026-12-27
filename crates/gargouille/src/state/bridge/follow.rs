//! What else the bridge follows: the items asked for by name, what interrupts the user, the
//! engine's status.

use std::rc::Rc;
use std::sync::Arc;

use futures::StreamExt as _;
use futures::channel::mpsc;
use futures::future::Either;
use gargouille_engine::{Engine, RecvError};
use gargouille_model::ItemKey;
use gpui_kit::{Context, Task};

use super::super::LiveItems;
use super::{Bridge, Interrupt};

/// How long the asks for items not held must stop before the bridge reads them: a text being
/// typed asks for every reference it holds on the way.
pub const QUIET: std::time::Duration = std::time::Duration::from_millis(300);
/// How many items not held one round reads, the last asked for; the others may be asked again.
pub const PER_ROUND: usize = 8;

/// Reads the items the views asked for (`wanted`) and no list holds, by their key: once the asks
/// stop for [`QUIET`], the last [`PER_ROUND`] of them, one at a time (the engine dedups and bounds
/// them too); the others may be asked again. Each item the engine answers with joins the items
/// shown live at once: one stored already (a previous run's, one that left its feed, the pull
/// request an issue number named) publishes no change.
pub(super) fn follow_wants(
    engine: Arc<Engine>,
    live: Rc<LiveItems>,
    mut wanted: mpsc::UnboundedReceiver<ItemKey>,
    cx: &mut Context<Bridge>,
) -> Task<()> {
    cx.spawn(async move |_, cx| {
        while let Some(first) = wanted.next().await {
            let mut batch = vec![first];
            loop {
                let quiet = std::pin::pin!(cx.background_executor().timer(QUIET));
                match futures::future::select(wanted.next(), quiet).await {
                    Either::Left((Some(key), _)) => batch.push(key),
                    Either::Left((None, _)) => return,
                    Either::Right(_) => break,
                }
            }
            batch.dedup();
            let older = batch.len().saturating_sub(PER_ROUND);
            for key in batch.drain(..older) {
                live.forget_asked(&key);
            }
            let mut found = Vec::new();
            for key in batch.iter().cloned() {
                match engine.fetch_item(key).await {
                    Ok(Some(item)) => found.push(item),
                    Ok(None) => {}
                    Err(error) => tracing::debug!("an item asked for was not read: {error}"),
                }
            }
            // What the stacks among them hold, once each is known to be one: a number asked for as an
            // issue's may be a stack's. One not read yet comes back as a change.
            let mut stacks = batch;
            stacks.extend(found.iter().map(|item| item.key.clone()));
            stacks.sort();
            stacks.dedup();
            let stacks = engine.stacks(stacks).await.unwrap_or_else(|error| {
                tracing::debug!("what the stacks asked for hold was not read: {error}");
                Vec::new()
            });
            if found.is_empty() && stacks.is_empty() {
                continue;
            }
            cx.update(|cx| {
                let held = live.set_stacks(stacks, cx);
                let learned = live.set_fetched(&found, cx);
                if learned {
                    live.bump();
                }
                if learned || held {
                    cx.refresh_windows();
                }
            });
        }
    })
}

/// Emits each new item that needs the user, for the window to tell them.
pub(super) fn follow_interrupts(engine: &Engine, cx: &mut Context<Bridge>) -> Task<()> {
    let mut notifications = engine.notifications();
    cx.spawn(async move |bridge, cx| {
        loop {
            let notification = match notifications.recv().await {
                Ok(notification) => notification,
                // Missed ones are still in the inbox; telling them late is worse than not.
                Err(RecvError::Lagged(_)) => continue,
                Err(RecvError::Closed) => return,
            };
            let interrupt = Interrupt::Item {
                key: notification.key,
                title: notification.title.into(),
            };
            if bridge.update(cx, |_, cx| cx.emit(interrupt)).is_err() {
                return;
            }
        }
    })
}

/// Mirrors the engine's status.
pub(super) fn follow_status(engine: &Engine, cx: &mut Context<Bridge>) -> Task<()> {
    let mut status = engine.status();
    cx.spawn(async move |bridge, cx| {
        loop {
            let current = status.borrow_and_update().clone();
            let applied = bridge.update(cx, |bridge, cx| {
                bridge.status.update(cx, |sync, cx| {
                    sync.status = current;
                    cx.notify();
                });
            });
            if applied.is_err() || status.changed().await.is_err() {
                return;
            }
        }
    })
}
