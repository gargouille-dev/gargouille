//! The version running: in the status bar, with a menu, and how this copy gets the next one
//! (docs/updates.md).

use gargouille_model::Timestamp;
use gargouille_ui::theme::ActiveColors as _;
use gargouille_ui::tokens::{ControlSize, Space};
use gargouille_ui::{
    AlertVariant, Button, ButtonVariant, Dialog, DropdownMenu, IconName, Label, Menu, MenuItem, Notification,
    open_dialog, push_notification,
};
use gargouille_update::{Blocked, Checked, LastCheck, UpdateState, UpdateStatus};
use gpui_kit::prelude::*;
use gpui_kit::{App, ClipboardItem, Entity, SharedString, Window, div};

use super::status::ago;
use crate::common::actions::CheckForUpdates;
use crate::config::shared_settings::SharedSettings;
use crate::parts::tell;
use crate::state::Updating;
use crate::text;

/// The version running.
const VERSION: &str = env!("CARGO_PKG_VERSION");

/// "Gargouille 0.2.0".
fn named() -> SharedString {
    format!("{} {VERSION}", text("app.name")).into()
}

/// The page of the version running: what it changed.
fn release_notes() -> String {
    format!("{}/releases/tag/v{VERSION}", env!("CARGO_PKG_REPOSITORY"))
}

/// The version running, at the end of the status bar, and its menu.
pub(super) fn version(cx: &App) -> DropdownMenu {
    let version = Button::new("status-version", VERSION)
        .accessible_name(named())
        .variant(ButtonVariant::Ghost)
        .size(ControlSize::Sm)
        .text_color(cx.colors().muted_foreground);
    DropdownMenu::new(version, |_, cx| {
        let updating = Updating::global(cx);
        let check = MenuItem::new(text("update.check"))
            .icon(IconName::Repeat)
            .on_click(|_, window, cx| window.dispatch_action(Box::new(CheckForUpdates), cx));
        let check = match &updating {
            Updating::Itself(state) => match last_check(state.read(cx)) {
                Some(said) => check.description(said),
                None => check,
            },
            Updating::Blocked(_) => check.description(text("update.blocked")),
            Updating::Command(_) | Updating::Nobody => check,
        };
        let menu = Menu::new()
            .header(named())
            .item(check)
            .item(
                MenuItem::new(text("update.notes"))
                    .icon(IconName::ExternalLink)
                    .on_click(|_, _, cx| cx.open_url(&release_notes())),
            )
            .item(
                MenuItem::new(text("update.copy_version"))
                    .icon(IconName::Copy)
                    .on_click(|_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(named().to_string()))),
            );
        match (&updating, SharedSettings::global(cx)) {
            (Updating::Itself(_), Some(settings)) => {
                let automatic = settings.read(cx).settings().automatic_updates.0;
                menu.separator()
                    .switch(text("update.automatic"), automatic, move |automatic, window, cx| {
                        let written =
                            settings.update(cx, |settings, cx| settings.set_automatic_updates(*automatic, cx));
                        tell::told(written.map_err(|error| error.to_string().into()), window, cx);
                    })
            }
            _ => menu,
        }
    })
}

/// When the last check was, and what it found: a server that keeps serving an old version shows.
fn last_check(state: &UpdateState) -> Option<SharedString> {
    if state.is_checking() {
        return Some(text("update.checking"));
    }
    let LastCheck { at, found } = state.last_check()?;
    let elapsed = at.elapsed().unwrap_or_default().as_millis();
    let now = Timestamp::now();
    let at = Timestamp(now.0.saturating_sub(i64::try_from(elapsed).unwrap_or(i64::MAX)));
    let ago = ago("update.ago", at, now);
    let said = match found {
        Checked::UpToDate => rust_i18n::t!("update.checked.newest", ago = ago),
        Checked::Newer(version) => rust_i18n::t!("update.checked.newer", version = version, ago = ago),
        Checked::Failed(_) | Checked::NotInstalled { .. } => rust_i18n::t!("update.checked.failed", ago = ago),
    };
    Some(said.into_owned().into())
}

/// The user asked for a newer version: looks for one, or says how this copy gets it.
pub(crate) fn check(window: &mut Window, cx: &mut App) {
    match Updating::global(cx) {
        Updating::Itself(state) => state.update(cx, UpdateState::check),
        Updating::Command(command) => {
            open_dialog(window, cx, move |_, _| {
                Dialog::new(text("update.package.title"))
                    .description(text("update.package.description"))
                    .body(move |_, _| {
                        div()
                            .pt(Space::Xs)
                            .child(Label::code(command).id("update-command"))
                            .into_any_element()
                    })
                    .action(text("action.close"), false, |_, _, _| {})
                    .action(text("update.package.copy"), true, move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(command.to_owned()));
                    })
            });
        }
        Updating::Blocked(why) => {
            open_dialog(window, cx, move |_, _| {
                Dialog::new(text("update.blocked.title"))
                    .description(text(match why {
                        Blocked::ReadOnly => "update.blocked.read_only",
                        Blocked::NotAllowed => "update.blocked.not_allowed",
                    }))
                    .action(text("action.close"), true, |_, _, _| {})
            });
        }
        Updating::Nobody => {
            open_dialog(window, cx, |_, _| {
                Dialog::new(text("update.nobody.title"))
                    .description(text("update.nobody.description"))
                    .action(text("action.close"), true, |_, _, _| {})
            });
        }
    }
}

/// Tells what a check the user asked for found.
pub(crate) fn tell(state: &Entity<UpdateState>, checked: &Checked, window: &mut Window, cx: &mut App) {
    let (variant, said) = told(checked, state.read(cx).status());
    push_notification(window, cx, Notification::new(variant, said));
}

/// What a check the user asked for found, `status` being where updating stands after it.
fn told(checked: &Checked, status: &UpdateStatus) -> (AlertVariant, SharedString) {
    let (variant, said) = match checked {
        Checked::UpToDate => (
            AlertVariant::Success,
            rust_i18n::t!("update.told.newest", version = VERSION),
        ),
        Checked::Newer(version) if matches!(status, UpdateStatus::Ready { .. }) => (
            AlertVariant::Info,
            rust_i18n::t!("update.told.ready", version = version),
        ),
        Checked::Newer(version) => (
            AlertVariant::Info,
            rust_i18n::t!("update.told.downloading", version = version),
        ),
        Checked::Failed(error) => (
            AlertVariant::Destructive,
            rust_i18n::t!("update.told.failed", error = error),
        ),
        Checked::NotInstalled { version, error } => (
            AlertVariant::Destructive,
            rust_i18n::t!("update.told.not_installed", version = version, error = error),
        ),
    };
    (variant, said.into_owned().into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_check_asked_for_says_what_it_found() {
        let said = |checked: Checked, status: UpdateStatus| told(&checked, &status).1.to_string();
        let newer = || Checked::Newer("9.0.0".to_owned());
        let version = || "9.0.0".to_owned();
        assert_eq!(
            said(Checked::UpToDate, UpdateStatus::Idle),
            format!("Gargouille {VERSION} is the newest version")
        );
        let downloading = UpdateStatus::Downloading {
            version: version(),
            percent: None,
        };
        assert_eq!(said(newer(), downloading), "Gargouille 9.0.0 is out: downloading it");
        assert_eq!(
            said(newer(), UpdateStatus::Ready { version: version() }),
            "Gargouille 9.0.0 is ready: it runs after a restart"
        );
        assert_eq!(
            said(Checked::Failed("no network".into()), UpdateStatus::Idle),
            "Couldn't check for updates: no network"
        );
        let not_installed = Checked::NotInstalled {
            version: version(),
            error: "offline".into(),
        };
        assert_eq!(
            said(
                not_installed,
                UpdateStatus::Ready {
                    version: "8.0.0".into()
                }
            ),
            "Couldn't download Gargouille 9.0.0: offline"
        );
    }
}
