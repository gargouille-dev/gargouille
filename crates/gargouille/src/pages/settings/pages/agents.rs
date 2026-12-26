//! The coding agents in the settings: the page listing them ([`AgentsPage`]) and one's own
//! ([`AgentPage`]), over what is known of them (`state::AgentsStore`).
//!
//! A page reads top to bottom: it collects what it shows from the store, then draws it.

mod agent_page;
mod agents_page;
mod dialogs;
mod sessions_root;
mod start;
mod variable;
mod words;

pub(in crate::pages::settings) use self::agent_page::{AgentPage, settings_of as agent_settings};
pub(in crate::pages::settings) use self::agents_page::AgentsPage;
pub(in crate::pages::settings) use self::sessions_root::SETTINGS as AGENTS_SETTINGS;
