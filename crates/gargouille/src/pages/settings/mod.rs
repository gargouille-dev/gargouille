//! The settings, in a dialog over the window ([`SettingsDialog`]): a tree of their pages
//! ([`SettingsPage`]), the sections with each connection and each agent under them, and the page
//! chosen in it.
//!
//! What the pages show comes from the stores of `state`: the connections, the AI providers, the
//! agents. A change (a connection added in its dialog, a feed removed, a default agent) is written
//! by its store; the engine starts again on a connection's (`agents.toml` and `providers.toml` are
//! given to the running engine instead: running sessions keep going), and the settings stay open.

mod components;
mod dialog;
mod matching;
mod navigation;
mod pages;
mod search;
mod setting;
mod stores;

pub use self::dialog::{OpenPage, SettingsDialog};
pub use self::navigation::{Section, SettingsPage};
pub(crate) use self::pages::{add_connection, feed_about};
pub(crate) use self::stores::Stores;
