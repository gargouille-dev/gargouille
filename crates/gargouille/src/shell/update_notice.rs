//! A newer version, in the title bar: how far its download is, then the button that restarts into it
//! (docs/updates.md).

use gargouille_ui::tokens::{ControlSize, Space, Typography, TypographyExt as _};
use gargouille_ui::{Button, ButtonGroup, ButtonVariant, Dialog, IconName, Label, Spinner, open_dialog};
use gargouille_update::{UpdateState, UpdateStatus};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Entity, SharedString, Window, div};

use crate::common::actions::RestartToUpdate;
use crate::text;

/// What the title bar shows of the update `state` is at, if anything.
pub(super) fn notice(state: &Entity<UpdateState>, cx: &App) -> Option<AnyElement> {
    Some(match state.read(cx).notice()? {
        UpdateStatus::Idle => return None,
        UpdateStatus::Downloading { percent: None, .. } => working(text("update.downloading")),
        UpdateStatus::Downloading {
            percent: Some(percent), ..
        } => working(
            rust_i18n::t!("update.downloading.percent", percent = percent)
                .into_owned()
                .into(),
        ),
        UpdateStatus::Installing { .. } => working(text("update.installing")),
        UpdateStatus::Ready { version } => {
            let restart = Button::new("update-restart", text("update.restart"))
                .leading_icon(IconName::Download)
                .tooltip(rust_i18n::t!("update.restart.tooltip", version = version).into_owned());
            offered(state, restart, |window, cx| {
                window.dispatch_action(Box::new(RestartToUpdate), cx);
            })
        }
        UpdateStatus::Failed { version, error } => {
            let (failed, title, error) = (
                Button::new("update-failed", text("update.failed")).leading_icon(IconName::TriangleAlert),
                rust_i18n::t!("update.failed.title", version = version).into_owned(),
                error.clone(),
            );
            let trying = state.clone();
            offered(state, failed, move |window, cx| {
                say_why(&trying, title.clone().into(), error.clone(), window, cx);
            })
        }
    })
}

/// What goes on, nothing to press.
fn working(said: SharedString) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap(Space::Xs)
        .px(Space::Sm)
        .child(Spinner::new("update-working", said.clone()))
        .child(Label::secondary(said).id("update-progress").typography(Typography::Sm))
        .into_any_element()
}

/// `button`, which does `act`, and what hides it until the next version.
fn offered(state: &Entity<UpdateState>, button: Button, act: impl Fn(&mut Window, &mut App) + 'static) -> AnyElement {
    let hiding = state.clone();
    ButtonGroup::new("update-notice")
        .label(text("update.label"))
        .size(ControlSize::Sm)
        .child(button.variant(ButtonVariant::Outline))
        .child(Button::icon("update-hide", IconName::Close, text("update.hide")).variant(ButtonVariant::Outline))
        .on_click(move |index, window, cx| {
            if index == 0 {
                act(window, cx);
            } else {
                hiding.update(cx, UpdateState::hide);
            }
        })
        .into_any_element()
}

/// Why the update failed, and trying again.
fn say_why(state: &Entity<UpdateState>, title: SharedString, error: SharedString, window: &mut Window, cx: &mut App) {
    let state = state.clone();
    open_dialog(window, cx, move |_, _| {
        let trying = state.clone();
        Dialog::new(title.clone())
            .description(error.clone())
            .action(text("action.close"), false, |_, _, _| {})
            .action(text("update.failed.again"), true, move |_, _, cx| {
                trying.update(cx, UpdateState::check);
            })
    });
}
