//! `notifications.toml`, in the config directory: what Gargouille tells the user, and how it runs
//! in the background, as Settings › Notifications shows it. Read at start, written by the app when
//! the user chooses; like every file of Gargouille's, it has a required `version`
//! (docs/configuration.md).

use serde::Deserialize;

use crate::config::toml_file::{TomlFile, VersionedFile, unknown_keys};

/// The version of `notifications.toml` this build reads and writes: a new key keeps it, a new value of a
/// key bumps it ([`VersionedFile::VERSION`]).
pub const NOTIFICATIONS_VERSION: u32 = 1;

/// `notifications.toml` at its path ([`TomlFile`]).
pub type NotificationsFile = TomlFile<NotificationSettings>;

/// What closing the main window does.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum OnClose {
    /// Ask, the first time: keep running or quit.
    #[default]
    Ask,
    /// Keep running in the background: syncing, notifying, the agents working.
    KeepRunning,
    /// Quit, as closing the last window of most apps does.
    Quit,
}

/// What `notifications.toml` says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotificationSettings {
    /// What closing the window does.
    pub on_close: OnClose,
    /// Its icon in the system tray, while it runs.
    pub tray: bool,
    /// Gargouille starts when the user logs in.
    pub open_at_login: bool,
    /// Started at login, it opens no window: the tray icon and notifications only.
    pub start_in_background: bool,
}

impl Default for NotificationSettings {
    fn default() -> Self {
        Self {
            on_close: OnClose::Ask,
            tray: true,
            open_at_login: false,
            start_in_background: true,
        }
    }
}

impl NotificationSettings {
    /// Whether Gargouille asks the desktop to let it run with no window: it keeps running when the
    /// window closes, or starts at login.
    #[must_use]
    pub fn runs_in_background(&self) -> bool {
        self.keeps_running() || self.open_at_login
    }

    /// Whether closing the window keeps Gargouille running, as the settings' switch shows it:
    /// asking first counts as on, since keeping running is what the question offers first.
    #[must_use]
    pub fn keeps_running(&self) -> bool {
        self.on_close != OnClose::Quit
    }
}

/// The file as written.
#[derive(Deserialize)]
struct File {
    on_close: Option<OnClose>,
    tray: Option<bool>,
    open_at_login: Option<bool>,
    start_in_background: Option<bool>,
    /// Anything else (`version` included, read first): a newer version's additions, or a typo.
    #[serde(flatten)]
    other: toml::Table,
}

impl VersionedFile for NotificationSettings {
    const FILE: &'static str = "notifications.toml";
    const VERSION: u32 = NOTIFICATIONS_VERSION;

    fn read(table: toml::Table) -> Result<(Self, Vec<String>), String> {
        let file: File = table
            .try_into()
            .map_err(|error| format!("notifications.toml: {error}"))?;
        let defaults = Self::default();
        Ok((
            Self {
                on_close: file.on_close.unwrap_or(defaults.on_close),
                tray: file.tray.unwrap_or(defaults.tray),
                open_at_login: file.open_at_login.unwrap_or(defaults.open_at_login),
                start_in_background: file.start_in_background.unwrap_or(defaults.start_in_background),
            },
            unknown_keys(Self::FILE, "", &file.other),
        ))
    }

    fn write(&self, document: &mut toml_edit::DocumentMut) {
        document["on_close"] = toml_edit::value(self.on_close.as_str());
        document["tray"] = toml_edit::value(self.tray);
        document["open_at_login"] = toml_edit::value(self.open_at_login);
        document["start_in_background"] = toml_edit::value(self.start_in_background);
    }
}

impl OnClose {
    /// As `notifications.toml` writes it.
    fn as_str(self) -> &'static str {
        match self {
            Self::Ask => "ask",
            Self::KeepRunning => "keep-running",
            Self::Quit => "quit",
        }
    }
}

/// The rules every versioned file follows are tested once, in [`crate::config::toml_file`]; these are
/// `notifications.toml`'s keys.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::toml_file::Refused;

    #[test]
    fn a_value_of_another_shape_is_refused() {
        assert!(matches!(
            NotificationSettings::parse("version = 1\non_close = \"sometimes\"\n"),
            Err(Refused::Invalid(_))
        ));
        assert_eq!(
            NotificationSettings::parse("version = 1\n").unwrap(),
            (NotificationSettings::default(), Vec::new())
        );
    }

    #[test]
    fn the_first_close_asks_and_keeps_running_is_shown_on() {
        let defaults = NotificationSettings::default();
        assert_eq!(defaults.on_close, OnClose::Ask);
        assert!(defaults.keeps_running());
        assert!(defaults.tray, "the tray icon shows unless turned off");
        assert!(!defaults.open_at_login, "opt-in");
        assert!(defaults.start_in_background, "at login, no window unless asked");
        let quits = NotificationSettings {
            on_close: OnClose::Quit,
            ..defaults
        };
        assert!(!quits.keeps_running());
    }

    #[test]
    fn unknown_keys_are_warnings_and_what_it_writes_it_reads() {
        let (settings, warnings) =
            NotificationSettings::parse("version = 1\non_close = \"keep-running\"\nsound = true\n").unwrap();
        assert_eq!(settings.on_close, OnClose::KeepRunning);
        assert_eq!(
            warnings,
            ["notifications.toml: `sound` is unknown to this version, left out"]
        );
        let changed = NotificationSettings {
            on_close: OnClose::Quit,
            tray: false,
            open_at_login: true,
            start_in_background: false,
        };
        let written = changed.to_toml();
        assert!(written.starts_with("version = 1\n"), "{written}");
        assert_eq!(NotificationSettings::parse(&written).unwrap().0, changed);
    }
}
