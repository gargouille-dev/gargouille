//! The settings' pages, each a view of its own, with its dialogs: it collects what it shows, then
//! draws it. The others are drawn by `SettingsPageView` until they move here
//! ([#1050](https://github.com/gargouille-dev/gargouille/issues/1050)).

mod agents;
mod connections;
mod providers;

pub(super) use self::agents::{AGENTS_SETTINGS, AgentPage, AgentsPage, agent_settings};
pub(super) use self::connections::{ConnectionPage, ConnectionsPage, connection_settings};
pub(crate) use self::connections::{add_connection, feed_about};
pub(super) use self::providers::{ProvidersPage, providers_settings};
