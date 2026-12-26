//! Where sessions are made, and how their folders are shown.

use std::path::{Path, PathBuf};

use gpui_kit::{App, Entity};

use crate::config::shared_settings::SharedSettings;

/// Where new sessions' folders are made, as `settings.toml` says now, and the home folder others
/// are shown from.
#[derive(Debug, Clone)]
pub struct SessionFolders {
    settings: Entity<SharedSettings>,
    /// The data directory: the default root's.
    data: PathBuf,
    home: Option<PathBuf>,
}

impl SessionFolders {
    /// The folders `settings` says, the default root in `data`; `home` is the user's.
    #[must_use]
    pub fn new(settings: Entity<SharedSettings>, data: PathBuf, home: Option<PathBuf>) -> Self {
        Self { settings, data, home }
    }

    /// Where a new session's folder is made.
    pub(super) fn root(&self, cx: &App) -> PathBuf {
        self.settings.read(cx).settings().sessions_root(&self.data)
    }

    /// The user's home folder, which paths shown shorten to `~`.
    pub(super) fn home(&self) -> Option<&Path> {
        self.home.as_deref()
    }
}
