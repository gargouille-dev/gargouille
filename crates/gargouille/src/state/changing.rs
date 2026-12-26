//! How the stores change what they keep: in turn, each change to its end, saying what went wrong
//! to whoever asked.

use futures::channel::oneshot;
use futures::future::LocalBoxFuture;
use gpui_kit::{AsyncApp, Context, Entity, SharedString, Task};

/// What a change ends with. It is made whether this is waited for or not.
pub(crate) type Changing<E = SharedString> = LocalBoxFuture<'static, Result<(), E>>;

/// Who waits for the end of a change.
pub(super) type Answer = oneshot::Sender<Result<(), SharedString>>;

/// `answered`; `lost` when nobody answers any more: another change took its place, or the engine
/// it was asked to stopped.
pub(super) fn unless_lost<E: 'static>(answered: oneshot::Receiver<Result<(), E>>, lost: Result<(), E>) -> Changing<E> {
    Box::pin(async move { answered.await.unwrap_or(lost) })
}

/// Nothing was asked: `outcome` at once.
pub(super) fn at_once(outcome: Result<(), SharedString>) -> Changing {
    Box::pin(std::future::ready(outcome))
}

/// The changes of a store, one after the other: the engine and the keychain answer when they want
/// (the user may be asked to unlock it), so two that did not wait for each other could each start
/// from what the other is changing.
#[derive(Debug, Default)]
pub(super) struct Turns {
    /// The last change asked for: it waits for the one before.
    last: Option<Task<()>>,
}

impl Turns {
    /// Does `work` once what was asked before is done, to its end: whoever asked may go meanwhile
    /// (a dialog closed, its window), only the answer is lost. `lost`: the answer when the turns
    /// are dropped before its own.
    pub(super) fn take<S: 'static, E: 'static>(
        &mut self,
        work: impl AsyncFnOnce(Entity<S>, &mut AsyncApp) -> Result<(), E> + 'static,
        lost: Result<(), E>,
        cx: &Context<S>,
    ) -> Changing<E> {
        let before = self.last.take();
        let (answer, answered) = oneshot::channel();
        // Held by its own turn until it ends, whoever else lets go of it.
        let store = cx.entity();
        self.last = Some(cx.spawn(async move |_, cx| {
            if let Some(before) = before {
                before.await;
            }
            let _ = answer.send(work(store, cx).await);
        }));
        unless_lost(answered, lost)
    }
}
