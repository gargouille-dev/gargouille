//! The settings' pages, each a view of its own, with its dialogs: it collects what it shows, then
//! draws it.

mod agents;
mod appearance_page;
mod connections;
mod notifications_page;
mod providers;

pub(super) use self::agents::{AGENTS_SETTINGS, AgentPage, AgentsPage, agent_settings};
pub(super) use self::appearance_page::{AppearancePage, SETTINGS as APPEARANCE_SETTINGS};
pub(super) use self::connections::{ConnectionPage, ConnectionsPage, connection_settings};
pub(crate) use self::connections::{add_connection, feed_about};
pub(super) use self::notifications_page::{NotificationsPage, SETTINGS as NOTIFICATIONS_SETTINGS};
pub(super) use self::providers::{ProvidersPage, providers_settings};
