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
mod dialog;
mod matching;
mod navigation;
mod notifications_page;
mod page;
mod pages;
mod search;
mod setting;

use std::sync::Arc;

use gpui_kit::{Context, Entity, Subscription};

pub use self::dialog::{OpenPage, SettingsDialog};
pub use self::navigation::{Section, SettingsPage};
pub(crate) use self::pages::{add_connection, feed_about};
use crate::Setup;
use crate::shared_settings::SharedSettings;
use crate::state::{AgentsStore, ConnectionsStore, ProvidersStore};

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
}
