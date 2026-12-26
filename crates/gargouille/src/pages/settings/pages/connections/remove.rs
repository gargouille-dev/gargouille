//! Removing a connection, or its write token, once confirmed.

use gargouille_ui::{AlertDialog, open_alert_dialog};
use gpui_kit::{App, Entity, Window};

use crate::pages::settings::components::host;
use crate::parts::tell::told_later;
use crate::state::ConnectionsStore;
use crate::text;

/// Asks before removing connection `id` from `connections`, then removes it.
pub(super) fn confirm_remove(connections: &Entity<ConnectionsStore>, id: &str, window: &mut Window, cx: &mut App) {
    let host = connections
        .read(cx)
        .get(id)
        .map_or_else(|| id.to_owned(), |connection| host(&connection.url));
    let (connections, id) = (connections.downgrade(), id.to_owned());
    open_alert_dialog(window, cx, move |_, _| {
        let (connections, id) = (connections.clone(), id.clone());
        AlertDialog::new(
            rust_i18n::t!("settings.remove.title", connection = host).into_owned(),
            text("settings.remove.description"),
            text("settings.remove.ok"),
            text("dialog.cancel"),
        )
        .destructive()
        .on_confirm(move |window, cx| {
            if let Ok(removed) = connections.update(cx, |connections, cx| connections.remove(&id, cx)) {
                told_later(removed, window, cx);
            }
        })
    });
}

/// Asks before removing connection `id`'s write token from `connections`, then removes it.
pub(super) fn confirm_remove_write_token(
    connections: &Entity<ConnectionsStore>,
    id: &str,
    window: &mut Window,
    cx: &mut App,
) {
    let host = connections
        .read(cx)
        .get(id)
        .map_or_else(|| id.to_owned(), |connection| host(&connection.url));
    let (connections, id) = (connections.downgrade(), id.to_owned());
    open_alert_dialog(window, cx, move |_, _| {
        let (connections, id) = (connections.clone(), id.clone());
        AlertDialog::new(
            rust_i18n::t!("settings.write_token.remove.title", connection = host).into_owned(),
            text("settings.write_token.remove.description"),
            text("settings.remove.ok"),
            text("dialog.cancel"),
        )
        .destructive()
        .on_confirm(move |window, cx| {
            if let Ok(removed) = connections.update(cx, |connections, cx| connections.remove_write_token(&id, cx)) {
                told_later(removed, window, cx);
            }
        })
    });
}
