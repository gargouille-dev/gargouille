//! Telling the user what went wrong with what they asked, in a notification: what the pages share,
//! `state` knowing no window.

use gargouille_engine::Handle;
use gargouille_ui::{AlertVariant, Notification, push_notification};
use gpui_kit::{App, SharedString, Window};

use crate::state::explain;

/// What `outcome` gave; else tells why it failed.
pub(crate) fn told<T>(outcome: Result<T, SharedString>, window: &mut Window, cx: &mut App) -> Option<T> {
    outcome
        .map_err(|why| push_notification(window, cx, Notification::new(AlertVariant::Destructive, why)))
        .ok()
}

/// Waits for `call`; tells what went wrong in a notification. What it changes shows through the
/// bridge.
pub(crate) fn run<T: Send + 'static>(call: Handle<T>, window: &mut Window, cx: &mut App) {
    told_later(async move { call.await.map_err(|error| explain(&error)) }, window, cx);
}

/// Waits for `answer`; tells why it failed, if it did.
pub(crate) fn told_later<T: 'static>(
    answer: impl Future<Output = Result<T, SharedString>> + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    once(
        answer,
        |answer, window, cx| {
            told(answer, window, cx);
        },
        window,
        cx,
    );
}

/// Waits for `answer`, then tells it with `say`, whatever `window` shows by then: a page or a
/// dialog gone since does not keep a failure from being told.
pub(crate) fn once<T: 'static>(
    answer: impl Future<Output = T> + 'static,
    say: impl FnOnce(T, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    // One-shot: it ends with the answer. What was asked runs without it.
    #[allow(
        clippy::disallowed_methods,
        reason = "one-shot call, asked already; only its answer is waited for"
    )]
    window
        .spawn(cx, async move |cx| {
            let answer = answer.await;
            let _ = cx.update(|window, cx| say(answer, window, cx));
        })
        .detach();
}
