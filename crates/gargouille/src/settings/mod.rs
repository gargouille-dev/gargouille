//! The settings, in a dialog over the window ([`SettingsDialog`]): a tree of their pages
//! ([`SettingsPage`]), the sections with each connection and each agent under them, and the page
//! chosen in it.
//!
//! What the pages show comes from the stores of `state`: the connections, the AI providers, the
//! agents. A change (a connection added in its dialog, a feed removed, a default agent) is written
//! by its store; the engine starts again on a connection's (`agents.toml` and `providers.toml` are
//! given to the running engine instead: running sessions keep going), and the settings stay open.

mod appearance_page;
mod components;
mod connection;
mod dialog;
mod feeds;
mod matching;
mod navigation;
mod notifications_page;
mod page;
mod pages;
mod search;
mod setting;

use std::sync::Arc;

use gargouille_ui::{AlertDialog, open_alert_dialog};
use gpui_kit::{App, Context, Entity, Subscription, Window};

pub use self::connection::add_connection;
use self::connection::{replace_token, write_token};
pub use self::dialog::{OpenPage, SettingsDialog};
pub use self::feeds::add_feed;
pub use self::navigation::{Section, SettingsPage};
pub(crate) use self::page::feed_about;
use crate::shared_settings::SharedSettings;
use crate::state::{AgentsStore, ConnectionsStore, ProvidersStore};
use crate::tell::{told, told_later};
use crate::{Setup, text};

/// What the settings show, shared by their pages, whatever the engine: the stores of what they
/// say, followed together.
pub struct Settings {
    setup: Arc<Setup>,
    /// The connections and their feeds.
    connections: Entity<ConnectionsStore>,
    /// The coding agents.
    agents: Entity<AgentsStore>,
    /// The AI providers.
    providers: Entity<ProvidersStore>,
    /// `settings.toml`: where new sessions' folders are made, how the windows look.
    app: Entity<SharedSettings>,
    _changes: [Subscription; 4],
}

impl std::fmt::Debug for Settings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Settings").finish_non_exhaustive()
    }
}

impl Settings {
    /// The settings of `setup`: of its `connections`, its `agents` and its `providers`.
    pub(crate) fn new(
        setup: Arc<Setup>,
        connections: Entity<ConnectionsStore>,
        agents: Entity<AgentsStore>,
        providers: Entity<ProvidersStore>,
        cx: &mut Context<Self>,
    ) -> Self {
        let app = SharedSettings::install(setup.settings.clone(), cx);
        Self {
            _changes: [
                cx.observe(&connections, |_, _, cx| cx.notify()),
                cx.observe(&agents, |_, _, cx| cx.notify()),
                cx.observe(&providers, |_, _, cx| cx.notify()),
                cx.observe(&app, |_, _, cx| cx.notify()),
            ],
            setup,
            connections,
            agents,
            providers,
            app,
        }
    }

    /// The connections and their feeds.
    pub(crate) fn connections(&self) -> &Entity<ConnectionsStore> {
        &self.connections
    }

    /// `page` is shown: what it shows is asked to the running engine, once per engine (who each
    /// connection signs in as). The pages that are views of their own ask for it themselves.
    fn shown(&self, page: &SettingsPage, cx: &mut App) {
        match page {
            SettingsPage::Section(Section::Connections) | SettingsPage::Connection(_) => {
                self.connections.update(cx, ConnectionsStore::check_once);
            }
            SettingsPage::Section(
                Section::Providers | Section::Agents | Section::Appearance | Section::Notifications,
            )
            | SettingsPage::Agent(_) => {}
        }
    }
}

/// Asks before removing connection `id` from `connections`, then removes it.
pub fn confirm_remove(connections: &Entity<ConnectionsStore>, id: &str, window: &mut Window, cx: &mut App) {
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
                told(removed, window, cx);
            }
        })
    });
}

/// Asks before removing connection `id`'s write token from `connections`, then removes it.
pub fn confirm_remove_write_token(connections: &Entity<ConnectionsStore>, id: &str, window: &mut Window, cx: &mut App) {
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

/// The host of a connection's address: `https://github.com/` → `github.com`.
pub(crate) fn host(url: &str) -> String {
    let rest = url.trim().strip_prefix("https://").unwrap_or(url.trim());
    rest.trim_end_matches('/').to_owned()
}

#[cfg(test)]
mod tests {
    use super::host;

    #[test]
    fn a_host_is_the_address_without_its_scheme() {
        assert_eq!(host("https://github.com"), "github.com");
        assert_eq!(host("https://gitlab.example.com/"), "gitlab.example.com");
    }
}
