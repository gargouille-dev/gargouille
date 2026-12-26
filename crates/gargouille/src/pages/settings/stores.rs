//! What the settings show, whatever the engine: the stores their pages are of.

use std::path::PathBuf;

use gpui_kit::Entity;

use crate::config::shared_notifications::SharedNotifications;
use crate::config::shared_settings::SharedSettings;
use crate::state::{AgentsStore, ConnectionsStore, ProvidersStore};

/// The stores the settings show and change. Each page is given those it is of; the tree and its
/// search (`navigation`, `search`) read what they say of the pages.
#[derive(Debug)]
pub(crate) struct Stores {
    /// The connections and their feeds.
    pub(crate) connections: Entity<ConnectionsStore>,
    /// The coding agents.
    pub(crate) agents: Entity<AgentsStore>,
    /// The AI providers.
    pub(crate) providers: Entity<ProvidersStore>,
    /// `settings.toml`: where new sessions' folders are made, how the windows look.
    pub(crate) app: Entity<SharedSettings>,
    /// `notifications.toml`, a pause, and what the desktop allows.
    pub(crate) notices: Entity<SharedNotifications>,
    /// The data directory, where new sessions' folders are made unless `app` says otherwise.
    pub(crate) data: PathBuf,
}
