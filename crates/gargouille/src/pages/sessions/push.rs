//! Pushing a session's worktree, on the user's click: the branch at the source its `HEAD` goes
//! to, and a pull request opened from it when asked (its title, description and base). Through
//! the engine (`push`), with Gargouille's token, logged; the agent never gets it. What went
//! wrong is said on the field it is about; what was done, in the session's tab.

use std::rc::Rc;
use std::sync::Arc;

use gargouille_engine::{Engine, Error};
use gargouille_model::agent::{OpenChange, PushOptions, Pushed, SessionAbout, SessionKey};
use gargouille_model::{ItemKey, Section};
use gargouille_ui::{
    Alert, AlertVariant, Dialog, Field, Form, Input, InputState, Textarea, TextareaState, close_dialog, open_dialog,
    tokens::Space,
};
use gpui_kit::prelude::*;
use gpui_kit::{App, Entity, Role, SharedString, Task, TestSupportExt as _, Window, div};

use crate::state::{SessionModel, explain_git, session_title};
use crate::text;

/// What the form says once a push is done.
pub(super) type PushedHandler = Rc<dyn Fn(Pushed, &mut Window, &mut App)>;

/// The form pushing a session's worktree.
struct PushForm {
    branch: Entity<InputState>,
    title: Entity<InputState>,
    body: Entity<TextareaState>,
    base: Entity<InputState>,
    branch_error: Option<SharedString>,
    title_error: Option<SharedString>,
    base_error: Option<SharedString>,
    /// What went wrong that no field is about.
    error: Option<SharedString>,
    pushing: Option<Task<()>>,
    /// The base being read: the item's, or the default branch.
    reading_base: Option<Task<()>>,
}

/// The branch a pull request about `about` goes into, as its details say
/// ([`gargouille_model::change_branches`]), when they were read.
fn base_of(sections: Option<&[Section]>) -> Option<String> {
    gargouille_model::change_branches(sections?).1.map(str::to_owned)
}

/// Opens the form pushing `model`'s worktree; once pushed, `pushed` says what was done.
pub(super) fn open_push(
    engine: &Arc<Engine>,
    model: &Entity<SessionModel>,
    pushed: PushedHandler,
    window: &mut Window,
    cx: &mut App,
) {
    let (key, branch, title, about) = {
        let model = model.read(cx);
        let Some(worktree) = model.worktree() else {
            return;
        };
        let title = model.summary().map_or_default(|summary| session_title(engine, summary));
        let about = model
            .summary()
            .and_then(|summary| summary.about.as_ref().map(|SessionAbout::Item(key)| key.clone()));
        (model.key(), worktree.branch.clone().unwrap_or_default(), title, about)
    };
    let branch = cx.new(|cx| InputState::new(window, cx).default_value(branch));
    let title = cx.new(|cx| InputState::new(window, cx).default_value(title));
    let body = cx.new(|cx| TextareaState::new(window, cx).rows(4));
    let base = cx.new(|cx| InputState::new(window, cx));
    let form = cx.new(|_| PushForm {
        branch,
        title,
        body,
        base: base.clone(),
        branch_error: None,
        title_error: None,
        base_error: None,
        error: None,
        pushing: None,
        reading_base: None,
    });
    let reading = read_base(engine, key, about, base, window, cx);
    form.update(cx, |form, _| form.reading_base = Some(reading));
    let engine = Arc::clone(engine);
    open_dialog(window, cx, move |_, cx| {
        let (body, push, open, engine_push, engine_open, done_push, done_open) = (
            form.clone(),
            form.clone(),
            form.clone(),
            Arc::clone(&engine),
            Arc::clone(&engine),
            Rc::clone(&pushed),
            Rc::clone(&pushed),
        );
        let pushing = form.read(cx).pushing.is_some();
        Dialog::new(text("session.push.title"))
            .description(text("session.push.description"))
            .body(move |_, cx| render_form(&body, cx))
            .action(text("dialog.cancel"), false, |_, _, _| {})
            .checked_action(
                text(if pushing {
                    "session.push.pushing"
                } else {
                    "session.push.push"
                }),
                false,
                move |_, window, cx| {
                    submit(&push, &engine_push, key, false, done_push.clone(), window, cx);
                    false
                },
            )
            .checked_action(text("session.push.open"), true, move |_, window, cx| {
                submit(&open, &engine_open, key, true, done_open.clone(), window, cx);
                false
            })
    });
}

/// Reads the base a pull request goes into: the item's, as its details say, else the default
/// branch, as the source says; written in `base` unless the user wrote there meanwhile.
fn read_base(
    engine: &Arc<Engine>,
    key: SessionKey,
    about: Option<ItemKey>,
    base: Entity<InputState>,
    window: &mut Window,
    cx: &mut App,
) -> Task<()> {
    let engine = Arc::clone(engine);
    window.spawn(cx, async move |cx| {
        let of_item = match about {
            Some(about) => engine
                .item(about)
                .await
                .ok()
                .flatten()
                .and_then(|view| base_of(view.sections.as_deref())),
            None => None,
        };
        let found = match of_item {
            Some(found) => Some(found),
            None => engine.default_branch(key).await.ok(),
        };
        let Some(found) = found else { return };
        let _ = cx.update(|window, cx| {
            base.update(cx, |base, cx| {
                if base.value().trim().is_empty() {
                    base.set_value(found, window, cx);
                }
            });
            window.refresh();
        });
    })
}

fn render_form(form: &Entity<PushForm>, cx: &App) -> gpui_kit::AnyElement {
    let form = form.read(cx);
    let fields = Form::new("push-form", text("session.push.title"))
        .field(
            Field::new("push-branch", text("session.push.branch"))
                .description(text("session.push.branch.description"))
                .error(form.branch_error.clone())
                .control(Input::new(
                    "push-branch-input",
                    &form.branch,
                    text("session.push.branch"),
                )),
        )
        .field(
            Field::new("push-title", text("session.push.change_title"))
                .error(form.title_error.clone())
                .control(Input::new(
                    "push-title-input",
                    &form.title,
                    text("session.push.change_title"),
                )),
        )
        .field(
            Field::new("push-body", text("session.push.body")).control(Textarea::new(
                "push-body-input",
                &form.body,
                text("session.push.body"),
            )),
        )
        .field(
            Field::new("push-base", text("session.push.base"))
                .description(text("session.push.base.description"))
                .error(form.base_error.clone())
                .control(Input::new("push-base-input", &form.base, text("session.push.base"))),
        );
    div()
        .flex()
        .flex_col()
        .gap(Space::Md)
        .child(fields)
        .children(form.error.clone().map(|error| {
            // Found by its id and named by its words: the design system's alert is neither.
            div()
                .id("push-problem")
                .test_support()
                .role(Role::Alert)
                .aria_label(error.clone())
                .child(Alert::new("push-problem-alert", AlertVariant::Destructive, error))
        }))
        .into_any_element()
}

/// Pushes as `form` says (and opens a pull request with `open`); closes the dialog once done
/// and says what was done, or says what went wrong where it belongs.
fn submit(
    form: &Entity<PushForm>,
    engine: &Arc<Engine>,
    key: SessionKey,
    open: bool,
    pushed: PushedHandler,
    window: &mut Window,
    cx: &mut App,
) {
    let (branch, title, body, base) = {
        let state = form.read(cx);
        if state.pushing.is_some() {
            return;
        }
        (
            state.branch.read(cx).value().trim().to_owned(),
            state.title.read(cx).value().trim().to_owned(),
            state.body.read(cx).value().trim().to_owned(),
            state.base.read(cx).value().trim().to_owned(),
        )
    };
    let branch_error = branch.is_empty().then(|| text("session.push.no_branch"));
    let title_error = (open && title.is_empty()).then(|| text("session.push.no_title"));
    let base_error = (open && base.is_empty()).then(|| text("session.push.no_base"));
    if branch_error.is_some() || title_error.is_some() || base_error.is_some() {
        form.update(cx, |form, cx| {
            form.branch_error = branch_error;
            form.title_error = title_error;
            form.base_error = base_error;
            form.error = None;
            cx.notify();
        });
        window.refresh();
        return;
    }
    let options = PushOptions {
        branch,
        open_change: open.then_some(OpenChange { title, body, base }),
    };
    let push = engine.push(key, options);
    let weak = form.downgrade();
    let task = window.spawn(cx, async move |cx| {
        let outcome = push.await;
        let _ = cx.update(|window, cx| {
            let _ = weak.update(cx, |form, cx| {
                form.pushing = None;
                if let Err(error) = &outcome {
                    match error {
                        // What git said of the push: about the branch (a name refused, the
                        // branch at the source moved on).
                        Error::Git(_) => form.branch_error = Some(explain_git(error)),
                        // Pushed, then the source refused to open it.
                        Error::Source(why) => {
                            form.error = Some(
                                rust_i18n::t!("session.push.not_opened", why = why.to_string())
                                    .into_owned()
                                    .into(),
                            );
                        }
                        error => form.error = Some(explain_git(error)),
                    }
                }
                cx.notify();
            });
            if let Ok(done) = outcome {
                close_dialog(window, cx);
                pushed(done, window, cx);
            }
            window.refresh();
        });
    });
    form.update(cx, |form, cx| {
        form.branch_error = None;
        form.title_error = None;
        form.base_error = None;
        form.error = None;
        form.pushing = Some(task);
        cx.notify();
    });
    window.refresh();
}

#[cfg(test)]
mod tests {
    use super::*;
    use gargouille_model::{Branch, Fact};

    #[test]
    fn the_base_is_the_items_as_its_details_say() {
        let facts = |label: &str, branch| {
            vec![
                Section::Description(String::new()),
                Section::Facts(vec![Fact {
                    label: label.into(),
                    value: "release".into(),
                    branch,
                }]),
            ]
        };
        assert_eq!(
            base_of(Some(&facts("target", Some(Branch::Base)))).as_deref(),
            Some("release")
        );
        assert_eq!(base_of(Some(&facts("head", Some(Branch::Head)))), None);
        assert_eq!(base_of(Some(&facts("base", None))), None, "a label names no branch");
        assert_eq!(base_of(None), None);
    }
}
