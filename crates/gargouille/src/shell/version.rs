//! The version running: in the status bar, with a menu, and how this copy gets the next one
//! (docs/updates.md).

use gargouille_ui::theme::ActiveColors as _;
use gargouille_ui::tokens::{ControlSize, Space};
use gargouille_ui::{Button, ButtonVariant, Dialog, DropdownMenu, IconName, Label, Menu, MenuItem, open_dialog};
use gargouille_update::Updates;
use gpui_kit::prelude::*;
use gpui_kit::{App, ClipboardItem, SharedString, Window, div};

use crate::common::actions::CheckForUpdates;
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
pub(super) fn version(updates: Updates, cx: &App) -> DropdownMenu {
    let version = Button::new("status-version", VERSION)
        .accessible_name(named())
        .variant(ButtonVariant::Ghost)
        .size(ControlSize::Sm)
        .text_color(cx.colors().muted_foreground);
    DropdownMenu::new(version, move |_, _| {
        let menu = Menu::new().header(named());
        let menu = match updates {
            Updates::Itself => menu,
            Updates::Command(_) | Updates::Nobody => menu.item(
                MenuItem::new(text("update.check"))
                    .icon(IconName::Repeat)
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(CheckForUpdates), cx)),
            ),
        };
        menu.item(
            MenuItem::new(text("update.notes"))
                .icon(IconName::ExternalLink)
                .on_click(|_, _, cx| cx.open_url(&release_notes())),
        )
        .item(
            MenuItem::new(text("update.copy_version"))
                .icon(IconName::Copy)
                .on_click(|_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(named().to_string()))),
        )
    })
}

/// The user asked for a newer version: how this copy gets one.
pub(crate) fn check(updates: Updates, window: &mut Window, cx: &mut App) {
    match updates {
        Updates::Itself => {}
        Updates::Command(command) => {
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
        Updates::Nobody => {
            open_dialog(window, cx, |_, _| {
                Dialog::new(text("update.nobody.title"))
                    .description(text("update.nobody.description"))
                    .action(text("action.close"), true, |_, _, _| {})
            });
        }
    }
}
