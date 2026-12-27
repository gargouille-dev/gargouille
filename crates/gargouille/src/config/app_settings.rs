//! `settings.toml`, in the config directory: the app's own settings that belong to no other file,
//! as Settings shows them: the folder new sessions about several items are made in
//! (`[sessions] root`), the folders the user's own git clones are looked for in
//! (`[sessions] clone_roots`), and how the windows look (`[appearance]`: the theme, the density,
//! the text size, the code font and whether motion is reduced), and the order an item's
//! discussion reads in (`[discussion] order`), and whether the app looks for newer versions of itself
//! (`[updates] automatic`). Read at start, written by the
//! app when the user changes it; like every file of Gargouille's, it has a required `version`
//! (docs/configuration.md).

use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::config::toml_file::{TomlFile, VersionedFile, unknown_keys};

/// The version of `settings.toml` this build reads and writes: a new key keeps it, a new value of a
/// key bumps it ([`VersionedFile::VERSION`]).
pub const SETTINGS_VERSION: u32 = 1;

/// The text sizes `[appearance] text_size` takes, in pixels: the kit's, from
/// [`MIN_TEXT_SIZE`](gargouille_ui::theme::MIN_TEXT_SIZE) to
/// [`MAX_TEXT_SIZE`](gargouille_ui::theme::MAX_TEXT_SIZE).
pub const TEXT_SIZES: RangeInclusive<u8> = 12..=18;

/// The text size without `text_size`: the kit's [`base_font_size`](gargouille_ui::tokens::base_font_size).
pub const DEFAULT_TEXT_SIZE: u8 = 14;

/// Under the data directory, where new sessions' folders are made unless `settings.toml` says.
const SESSIONS: &str = "sessions";

/// What `settings.toml` says.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AppSettings {
    /// Where a session started with several items gets its new empty folder; `None`: the data
    /// directory's `sessions` ([`AppSettings::sessions_root`]).
    pub sessions_root: Option<PathBuf>,
    /// Where the user's own git clones are looked for, for a new session to work in; `None`: the
    /// home directory's usual folders ([`AppSettings::clone_roots`]).
    pub clone_roots: Option<Vec<PathBuf>>,
    /// How every window looks.
    pub appearance: Appearance,
    /// The order an item's discussion reads in, the comment editor on the side of the newest.
    pub discussion_order: DiscussionOrder,
    /// The app looks for newer versions of itself: `[updates] automatic`, on unless set. Without
    /// effect where it doesn't update itself.
    pub automatic_updates: AutomaticUpdates,
}

/// Whether the app looks for newer versions by itself: `[updates] automatic`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AutomaticUpdates(pub bool);

impl Default for AutomaticUpdates {
    fn default() -> Self {
        Self(true)
    }
}

/// The order an item's discussion reads in: `[discussion] order`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DiscussionOrder {
    /// The newest comment first, under the editor: as a forge's timeline reads now.
    #[default]
    NewestFirst,
    /// The oldest comment first, the editor under the newest.
    OldestFirst,
}

impl DiscussionOrder {
    /// As `settings.toml` writes it.
    fn as_str(self) -> &'static str {
        match self {
            Self::NewestFirst => "newest-first",
            Self::OldestFirst => "oldest-first",
        }
    }
}

/// How every window looks: `[appearance]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Appearance {
    /// Light or dark.
    pub theme: Theme,
    /// How tightly the interface is packed.
    pub density: Density,
    /// The size of body text, in pixels, one of [`TEXT_SIZES`]: every text, space and control
    /// scales with it.
    pub text_size: u8,
    /// The family code is drawn in (diffs, terminals, code blocks); `None`: the bundled
    /// [`MONO_FAMILY`](gargouille_ui::theme::MONO_FAMILY).
    pub code_font: Option<String>,
    /// Whether spinners and panels stop animating; `None`: as the system says, followed as it
    /// changes on Linux and read again as a window comes forward on macOS and Windows.
    pub reduce_motion: Option<bool>,
}

impl Default for Appearance {
    fn default() -> Self {
        Self {
            theme: Theme::default(),
            density: Density::default(),
            text_size: DEFAULT_TEXT_SIZE,
            code_font: None,
            reduce_motion: None,
        }
    }
}

/// The colours of every window.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Theme {
    /// The desktop's, light or dark, followed while Gargouille runs.
    #[default]
    System,
    /// Always light.
    Light,
    /// Always dark.
    Dark,
}

/// How tightly the interface is packed: the kit's density.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Density {
    /// As much on screen as stays readable, like an IDE.
    #[default]
    Compact,
    /// More room around everything.
    Comfortable,
}

impl Theme {
    /// As `settings.toml` writes it.
    fn as_str(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }
}

impl Density {
    /// As `settings.toml` writes it.
    fn as_str(self) -> &'static str {
        match self {
            Self::Compact => "compact",
            Self::Comfortable => "comfortable",
        }
    }
}

impl AppSettings {
    /// Where new sessions' folders are made: the root set, or `data`'s `sessions`.
    #[must_use]
    pub fn sessions_root(&self, data: &Path) -> PathBuf {
        self.sessions_root
            .clone()
            .unwrap_or_else(|| default_sessions_root(data))
    }

    /// Where the user's own git clones are looked for: the roots set, or `home`'s usual folders
    /// ([`gargouille_engine::default_clone_roots`]); none without a home.
    #[must_use]
    pub fn clone_roots(&self, home: Option<&Path>) -> Vec<PathBuf> {
        match (&self.clone_roots, home) {
            (Some(roots), _) => roots.clone(),
            (None, Some(home)) => gargouille_engine::default_clone_roots(home),
            (None, None) => Vec::new(),
        }
    }
}

/// Where new sessions' folders are made when `settings.toml` does not say: `data`'s `sessions`.
#[must_use]
pub fn default_sessions_root(data: &Path) -> PathBuf {
    data.join(SESSIONS)
}

/// `settings.toml` at its path ([`TomlFile`]).
pub type AppSettingsFile = TomlFile<AppSettings>;

/// The file as written.
#[derive(Deserialize)]
struct File {
    sessions: Option<Sessions>,
    appearance: Option<AppearanceTable>,
    discussion: Option<DiscussionTable>,
    updates: Option<UpdatesTable>,
    /// Anything else (`version` included, read first): a newer version's additions, or a typo.
    #[serde(flatten)]
    other: toml::Table,
}

/// Its `[sessions]` table.
#[derive(Deserialize)]
struct Sessions {
    root: Option<PathBuf>,
    clone_roots: Option<Vec<PathBuf>>,
    #[serde(flatten)]
    other: toml::Table,
}

/// Its `[discussion]` table.
#[derive(Deserialize)]
struct DiscussionTable {
    order: Option<DiscussionOrder>,
    #[serde(flatten)]
    other: toml::Table,
}

/// Its `[updates]` table.
#[derive(Deserialize)]
struct UpdatesTable {
    automatic: Option<bool>,
    #[serde(flatten)]
    other: toml::Table,
}

/// Its `[appearance]` table.
#[derive(Deserialize)]
struct AppearanceTable {
    theme: Option<Theme>,
    density: Option<Density>,
    text_size: Option<u8>,
    code_font: Option<String>,
    reduce_motion: Option<bool>,
    #[serde(flatten)]
    other: toml::Table,
}

impl VersionedFile for AppSettings {
    const FILE: &'static str = "settings.toml";
    const VERSION: u32 = SETTINGS_VERSION;

    /// A root or a clone root that is not an absolute path is refused with the file, as is a theme,
    /// a density or a text size there is none of, or a code font without a name.
    fn read(table: toml::Table) -> Result<(Self, Vec<String>), String> {
        let file: File = table.try_into().map_err(|error| format!("settings.toml: {error}"))?;
        let mut warnings = unknown_keys(Self::FILE, "", &file.other);
        let (root, clone_roots) = match file.sessions {
            Some(sessions) => {
                warnings.extend(unknown_keys(Self::FILE, "sessions.", &sessions.other));
                (sessions.root, sessions.clone_roots)
            }
            None => (None, None),
        };
        if let Some(root) = &root
            && !root.is_absolute()
        {
            return Err(format!(
                "settings.toml: `sessions.root` is not an absolute path: {}",
                root.display()
            ));
        }
        if let Some(relative) = clone_roots.iter().flatten().find(|root| !root.is_absolute()) {
            // The first thing written for a folder of the home directory.
            let home = if relative.starts_with("~") {
                " (`~` is not your home directory here: write the whole path)"
            } else {
                ""
            };
            return Err(format!(
                "settings.toml: `sessions.clone_roots` holds a path that is not absolute: {}{home}",
                relative.display()
            ));
        }
        let appearance = match file.appearance {
            Some(table) => {
                warnings.extend(unknown_keys(Self::FILE, "appearance.", &table.other));
                if let Some(size) = table.text_size
                    && !TEXT_SIZES.contains(&size)
                {
                    return Err(format!(
                        "settings.toml: `appearance.text_size` is {size}, not one of {} to {}",
                        TEXT_SIZES.start(),
                        TEXT_SIZES.end()
                    ));
                }
                if table
                    .code_font
                    .as_deref()
                    .is_some_and(|family| family.trim().is_empty())
                {
                    return Err("settings.toml: `appearance.code_font` names no font".to_owned());
                }
                let defaults = Appearance::default();
                Appearance {
                    theme: table.theme.unwrap_or(defaults.theme),
                    density: table.density.unwrap_or(defaults.density),
                    text_size: table.text_size.unwrap_or(defaults.text_size),
                    // The bundled family named is the default.
                    code_font: table
                        .code_font
                        .filter(|family| family != gargouille_ui::theme::MONO_FAMILY),
                    reduce_motion: table.reduce_motion,
                }
            }
            None => Appearance::default(),
        };
        let discussion_order = match file.discussion {
            Some(table) => {
                warnings.extend(unknown_keys(Self::FILE, "discussion.", &table.other));
                table.order.unwrap_or_default()
            }
            None => DiscussionOrder::default(),
        };
        let automatic_updates = match file.updates {
            Some(table) => {
                warnings.extend(unknown_keys(Self::FILE, "updates.", &table.other));
                table.automatic.map_or_default(AutomaticUpdates)
            }
            None => AutomaticUpdates::default(),
        };
        Ok((
            Self {
                sessions_root: root,
                clone_roots,
                appearance,
                discussion_order,
                automatic_updates,
            },
            warnings,
        ))
    }

    /// A root not set is no key, nor is any default of the appearance (motion following the
    /// system included); a table left empty goes.
    fn write(&self, document: &mut toml_edit::DocumentMut) {
        let (appearance, defaults) = (&self.appearance, Appearance::default());
        let theme = (appearance.theme != defaults.theme).then(|| appearance.theme.as_str());
        let density = (appearance.density != defaults.density).then(|| appearance.density.as_str());
        let text_size = (appearance.text_size != defaults.text_size).then(|| i64::from(appearance.text_size));
        set_or_remove(document, "appearance", "theme", theme.map(toml_edit::value));
        set_or_remove(document, "appearance", "density", density.map(toml_edit::value));
        set_or_remove(document, "appearance", "text_size", text_size.map(toml_edit::value));
        set_or_remove(
            document,
            "appearance",
            "code_font",
            appearance.code_font.as_deref().map(toml_edit::value),
        );
        set_or_remove(
            document,
            "appearance",
            "reduce_motion",
            appearance.reduce_motion.map(toml_edit::value),
        );
        let root = self
            .sessions_root
            .as_ref()
            .map(|root| toml_edit::value(root.display().to_string()));
        set_or_remove(document, "sessions", "root", root);
        let clone_roots = self.clone_roots.as_ref().map(|roots| {
            toml_edit::value(
                roots
                    .iter()
                    .map(|root| root.display().to_string())
                    .collect::<toml_edit::Array>(),
            )
        });
        set_or_remove(document, "sessions", "clone_roots", clone_roots);
        let order = (self.discussion_order != DiscussionOrder::default()).then(|| self.discussion_order.as_str());
        set_or_remove(document, "discussion", "order", order.map(toml_edit::value));
        let automatic = (self.automatic_updates != AutomaticUpdates::default()).then_some(self.automatic_updates.0);
        set_or_remove(document, "updates", "automatic", automatic.map(toml_edit::value));
    }
}

/// Sets `table`'s `key` to `value`, making the table if needed; `None` removes the key, and the
/// table once it is empty.
fn set_or_remove(document: &mut toml_edit::DocumentMut, table: &str, key: &str, value: Option<toml_edit::Item>) {
    match value {
        Some(value) => {
            if !document.contains_table(table) {
                document[table] = toml_edit::table();
            }
            document[table][key] = value;
        }
        None => {
            if let Some(held) = document.get_mut(table).and_then(toml_edit::Item::as_table_mut) {
                held.remove(key);
                if held.is_empty() {
                    document.remove(table);
                }
            }
        }
    }
}

/// The rules every versioned file follows are tested once, in [`crate::config::toml_file`]; these are
/// `settings.toml`'s keys.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::toml_file::Refused;

    /// An absolute path on every platform.
    fn absolute(name: &str) -> PathBuf {
        std::env::temp_dir().join(name)
    }

    #[test]
    fn the_clone_roots_are_the_homes_usual_folders_unless_set_and_must_be_absolute() {
        let home = absolute("home");
        let defaults = AppSettings::default().clone_roots(Some(&home));
        assert!(defaults.contains(&home.join("github")) && defaults.contains(&home.join("src")));
        assert_eq!(
            AppSettings::default().clone_roots(None),
            Vec::<PathBuf>::new(),
            "no home"
        );
        let mine = vec![absolute("work"), absolute("oss")];
        let toml = format!(
            "version = 1\n[sessions]\nclone_roots = [{}]\n",
            mine.iter()
                .map(|root| format!("{:?}", root.display().to_string()))
                .collect::<Vec<_>>()
                .join(", ")
        );
        let (set, warnings) = AppSettings::parse(&toml).unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(set.clone_roots(Some(&home)), mine);
        assert_eq!(
            AppSettings::parse(&set.to_toml()).unwrap().0,
            set,
            "what it writes it reads"
        );
        assert!(matches!(
            AppSettings::parse("version = 1\n[sessions]\nclone_roots = [\"relative\"]\n"),
            Err(Refused::Invalid(_))
        ));
        // `~` is not the home directory here: said so.
        match AppSettings::parse("version = 1\n[sessions]\nclone_roots = [\"~/src\"]\n") {
            Err(Refused::Invalid(why)) => assert!(why.contains("`~`"), "{why}"),
            _ => panic!("a path from `~` is refused"),
        }
        // None at all: the clones are not looked for.
        let (none, _) = AppSettings::parse("version = 1\n[sessions]\nclone_roots = []\n").unwrap();
        assert_eq!(none.clone_roots(Some(&home)), Vec::<PathBuf>::new());
    }

    #[test]
    fn the_sessions_root_is_under_the_data_directory_unless_set_and_must_be_absolute() {
        let data = absolute("data");
        assert_eq!(AppSettings::default().sessions_root(&data), data.join("sessions"));
        let mine = absolute("mine");
        let set = AppSettings {
            sessions_root: Some(mine.clone()),
            ..AppSettings::default()
        };
        assert_eq!(set.sessions_root(&data), mine);
        assert!(matches!(
            AppSettings::parse("version = 1\n[sessions]\nroot = \"relative/sessions\"\n"),
            Err(Refused::Invalid(_))
        ));
        assert!(matches!(
            AppSettings::parse("version = 1\nsessions = \"elsewhere\"\n"),
            Err(Refused::Invalid(_))
        ));
    }

    #[test]
    fn unknown_keys_are_warnings_and_what_it_writes_it_reads() {
        let (settings, warnings) =
            AppSettings::parse("version = 1\ntheme = \"dark\"\n[sessions]\nkeep = true\n").unwrap();
        assert_eq!(settings, AppSettings::default());
        assert_eq!(
            warnings,
            [
                "settings.toml: `theme` is unknown to this version, left out",
                "settings.toml: `sessions.keep` is unknown to this version, left out",
            ]
        );
        let changed = AppSettings {
            sessions_root: Some(absolute("sessions")),
            ..AppSettings::default()
        };
        let written = changed.to_toml();
        assert!(written.starts_with("version = 1\n"), "{written}");
        assert_eq!(AppSettings::parse(&written).unwrap().0, changed);
        assert_eq!(
            AppSettings::default().to_toml(),
            "version = 1\n",
            "the default is no key"
        );
    }

    #[test]
    fn the_appearance_round_trips_and_its_defaults_are_no_key() {
        let (settings, warnings) = AppSettings::parse(
            "version = 1\n[appearance]\ntheme = \"dark\"\ndensity = \"comfortable\"\nfont = \"big\"\n",
        )
        .unwrap();
        assert_eq!(
            settings.appearance,
            Appearance {
                theme: Theme::Dark,
                density: Density::Comfortable,
                ..Appearance::default()
            }
        );
        assert_eq!(
            warnings,
            ["settings.toml: `appearance.font` is unknown to this version, left out"]
        );
        for theme in [Theme::System, Theme::Light, Theme::Dark] {
            for density in [Density::Compact, Density::Comfortable] {
                let changed = AppSettings {
                    appearance: Appearance {
                        theme,
                        density,
                        ..Appearance::default()
                    },
                    ..AppSettings::default()
                };
                assert_eq!(AppSettings::parse(&changed.to_toml()).unwrap().0, changed);
            }
        }
        assert_eq!(Appearance::default().theme, Theme::System, "follows the desktop");
        assert_eq!(Appearance::default().density, Density::Compact, "the kit's default");
        let light = AppSettings {
            appearance: Appearance {
                theme: Theme::Light,
                density: Density::Compact,
                ..Appearance::default()
            },
            ..AppSettings::default()
        };
        assert_eq!(
            light.to_toml(),
            "version = 1\n\n[appearance]\ntheme = \"light\"\n",
            "the default density is no key"
        );
    }

    #[test]
    fn the_text_size_the_code_font_and_reduce_motion_round_trip_and_their_defaults_are_no_key() {
        let (settings, warnings) = AppSettings::parse(
            "version = 1\n[appearance]\ntext_size = 16\ncode_font = \"Red Hat Mono\"\nreduce_motion = true\n",
        )
        .unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(settings.appearance.text_size, 16);
        assert_eq!(settings.appearance.code_font.as_deref(), Some("Red Hat Mono"));
        assert_eq!(settings.appearance.reduce_motion, Some(true));
        assert_eq!(
            AppSettings::parse(&settings.to_toml()).unwrap().0,
            settings,
            "what it writes it reads"
        );
        for text_size in TEXT_SIZES {
            for reduce_motion in [None, Some(false), Some(true)] {
                let changed = AppSettings {
                    appearance: Appearance {
                        text_size,
                        reduce_motion,
                        ..Appearance::default()
                    },
                    ..AppSettings::default()
                };
                assert_eq!(AppSettings::parse(&changed.to_toml()).unwrap().0, changed);
            }
        }

        let defaults = Appearance::default();
        assert_eq!(defaults.text_size, DEFAULT_TEXT_SIZE);
        assert_eq!(defaults.code_font, None, "the bundled family");
        assert_eq!(defaults.reduce_motion, None, "follows the system");
        assert_eq!(
            AppSettings::default().to_toml(),
            "version = 1\n",
            "the defaults are no key"
        );
        // The bundled family named is the default.
        let (bundled, _) = AppSettings::parse(&format!(
            "version = 1\n[appearance]\ncode_font = {:?}\n",
            gargouille_ui::theme::MONO_FAMILY
        ))
        .unwrap();
        assert_eq!(bundled.appearance.code_font, None);
        // Allowed motion is a choice too, kept apart from following the system.
        let allowed = AppSettings {
            appearance: Appearance {
                reduce_motion: Some(false),
                ..Appearance::default()
            },
            ..AppSettings::default()
        };
        assert_eq!(
            allowed.to_toml(),
            "version = 1\n\n[appearance]\nreduce_motion = false\n"
        );
    }

    #[test]
    fn updates_are_automatic_unless_turned_off_and_the_default_is_no_key() {
        assert!(AppSettings::default().automatic_updates.0);
        let off = "version = 1\n\n[updates]\nautomatic = false\n";
        let (settings, warnings) = AppSettings::parse(off).unwrap();
        assert!(!settings.automatic_updates.0);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(settings.to_toml(), off);
        let (on, _) = AppSettings::parse("version = 1\n[updates]\nautomatic = true\n").unwrap();
        assert_eq!(on, AppSettings::default());
    }

    #[test]
    fn the_discussions_order_round_trips_and_newest_first_is_no_key() {
        let (settings, warnings) = AppSettings::parse("version = 1\n[discussion]\norder = \"oldest-first\"\n").unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(settings.discussion_order, DiscussionOrder::OldestFirst);
        assert_eq!(
            settings.to_toml(),
            "version = 1\n\n[discussion]\norder = \"oldest-first\"\n",
            "a new key: the version stays"
        );
        assert_eq!(AppSettings::parse(&settings.to_toml()).unwrap().0, settings);
        assert_eq!(
            AppSettings::default().discussion_order,
            DiscussionOrder::NewestFirst,
            "as a forge's timeline reads now"
        );
        let (newest, _) = AppSettings::parse("version = 1\n[discussion]\norder = \"newest-first\"\n").unwrap();
        assert_eq!(
            newest.to_toml(),
            "version = 1\n",
            "the default is no key, its table gone"
        );
        let (unknown, warnings) = AppSettings::parse("version = 1\n[discussion]\nfolded = true\n").unwrap();
        assert_eq!(unknown, AppSettings::default());
        assert_eq!(
            warnings,
            ["settings.toml: `discussion.folded` is unknown to this version, left out"]
        );
    }

    #[test]
    fn the_text_sizes_are_the_kits_and_the_default_is_its_base() {
        assert_eq!(
            f32::from(DEFAULT_TEXT_SIZE),
            f32::from(gargouille_ui::tokens::base_font_size())
        );
        assert_eq!(f32::from(*TEXT_SIZES.start()), gargouille_ui::theme::MIN_TEXT_SIZE);
        assert_eq!(f32::from(*TEXT_SIZES.end()), gargouille_ui::theme::MAX_TEXT_SIZE);
        assert!(TEXT_SIZES.contains(&DEFAULT_TEXT_SIZE));
    }

    #[test]
    fn an_appearance_value_there_is_none_of_is_refused() {
        for text in [
            "version = 1\n[appearance]\ntheme = \"sepia\"\n",
            "version = 1\n[appearance]\ndensity = \"roomy\"\n",
            "version = 1\n[appearance]\ntheme = 1\n",
            "version = 1\nappearance = \"dark\"\n",
            "version = 1\n[appearance]\ntext_size = 11\n",
            "version = 1\n[appearance]\ntext_size = 19\n",
            "version = 1\n[appearance]\ntext_size = 14.5\n",
            "version = 1\n[appearance]\ntext_size = \"big\"\n",
            "version = 1\n[appearance]\ncode_font = \"\"\n",
            "version = 1\n[appearance]\ncode_font = 1\n",
            "version = 1\n[appearance]\nreduce_motion = \"yes\"\n",
            "version = 1\n[discussion]\norder = \"by-votes\"\n",
            "version = 1\ndiscussion = \"oldest-first\"\n",
        ] {
            assert!(matches!(AppSettings::parse(text), Err(Refused::Invalid(_))), "{text}");
        }
    }

    #[test]
    fn back_to_the_default_appearance_removes_its_table_and_keeps_the_sessions_root() {
        let dir = std::env::temp_dir().join(format!("gargouille-settings-appearance-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.toml");
        let root = absolute("kept");
        std::fs::write(
            &path,
            format!("version = 1\n\n[sessions]\nroot = {:?}\n", root.display().to_string()),
        )
        .unwrap();
        let mut file = AppSettingsFile::load(path.clone());
        let dark = AppSettings {
            appearance: Appearance {
                theme: Theme::Dark,
                density: Density::Comfortable,
                ..Appearance::default()
            },
            ..file.settings().clone()
        };
        file.save(dark).unwrap();
        let written = std::fs::read_to_string(&path).unwrap();
        assert!(
            written.contains("[appearance]\ntheme = \"dark\"\ndensity = \"comfortable\""),
            "{written}"
        );
        let back = AppSettings {
            appearance: Appearance::default(),
            ..file.settings().clone()
        };
        file.save(back).unwrap();
        let written = std::fs::read_to_string(&path).unwrap();
        assert!(!written.contains("appearance"), "{written}");
        assert_eq!(AppSettingsFile::load(path).settings().sessions_root, Some(root));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn going_back_to_the_default_removes_the_key_and_keeps_the_rest() {
        let dir = std::env::temp_dir().join(format!("gargouille-settings-default-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.toml");
        std::fs::write(&path, "# Mine.\nversion = 1\n").unwrap();
        let mut file = AppSettingsFile::load(path.clone());
        file.save(AppSettings {
            sessions_root: Some(absolute("elsewhere")),
            ..AppSettings::default()
        })
        .unwrap();
        assert!(std::fs::read_to_string(&path).unwrap().contains("[sessions]"));
        file.save(AppSettings::default()).unwrap();
        let written = std::fs::read_to_string(&path).unwrap();
        assert!(written.starts_with("# Mine.\nversion = 1\n"), "{written}");
        assert!(!written.contains("sessions"), "{written}");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
