//! The rules every versioned settings file of the app's follows (docs/configuration.md), once:
//! a required `version`, checked first (a newer file's keys may have another shape); a file this
//! build refuses or cannot read is the defaults, logged, and never written over; a change edits
//! the file in place, the user's comments and the keys of newer versions staying; keys this
//! version does not know are warnings. Each file says only its own keys ([`VersionedFile`]):
//! `notifications.toml` ([`crate::config::notifications`]), `settings.toml` ([`crate::config::app_settings`]).

use std::path::{Path, PathBuf};

/// What one versioned settings file holds, and how its keys are read and written.
pub trait VersionedFile: Clone + Default + PartialEq + Sized {
    /// Its file name: `notifications.toml`.
    const FILE: &'static str;
    /// The version this build reads and writes. A new key keeps it: an older build warns about
    /// it and leaves it in the file. A new value of a key (a theme, a mode) or any other change
    /// bumps it, so that an older build says the file is a newer Gargouille's rather than one it
    /// cannot read (docs/configuration.md).
    const VERSION: u32;

    /// The settings in `table`, a file of a version this build reads (`version` included), and
    /// the keys it does not know, as warnings ([`unknown_keys`]).
    ///
    /// # Errors
    ///
    /// Why its keys are not of this version's shape.
    fn read(table: toml::Table) -> Result<(Self, Vec<String>), String>;

    /// Writes these settings' keys into `document`, leaving the rest of it as it is (`version`
    /// is written apart).
    fn write(&self, document: &mut toml_edit::DocumentMut);

    /// Parses the file's text; the warnings are keys this build does not know.
    ///
    /// # Errors
    ///
    /// When the text is not TOML, has no `version`, `version = 0` or one that is not a number,
    /// a newer one than this build reads (checked first), or keys of another shape.
    fn parse(text: &str) -> Result<(Self, Vec<String>), Refused> {
        let file = Self::FILE;
        let table: toml::Table = toml::from_str(text).map_err(|error| Refused::Invalid(format!("{file}: {error}")))?;
        match table.get("version").map(toml::Value::as_integer) {
            None => {
                return Err(Refused::Invalid(format!(
                    "{file} has no `version`: this build writes `version = {}`",
                    Self::VERSION
                )));
            }
            Some(Some(version)) if version > i64::from(Self::VERSION) => {
                return Err(Refused::Newer(format!(
                    "{file} is version {version}, written by a newer Gargouille; this one reads version {}",
                    Self::VERSION
                )));
            }
            Some(Some(version)) if version >= 1 => {}
            Some(_) => return Err(Refused::Invalid(format!("{file} has a `version` there is none of"))),
        }
        Self::read(table).map_err(Refused::Invalid)
    }

    /// The text of a new file for these settings.
    #[must_use]
    fn to_toml(&self) -> String {
        let mut document = toml_edit::DocumentMut::new();
        apply(self, &mut document);
        document.to_string()
    }
}

/// `settings`, with this build's `version`, into `document`.
fn apply<S: VersionedFile>(settings: &S, document: &mut toml_edit::DocumentMut) {
    document["version"] = toml_edit::value(i64::from(S::VERSION));
    settings.write(document);
}

/// The keys of `table` this version does not know (those left in it once read), as warnings:
/// `prefix` before each (`sessions.`, for a table's); `version` is known at the top.
#[must_use]
pub fn unknown_keys(file: &str, prefix: &str, table: &toml::Table) -> Vec<String> {
    table
        .keys()
        .filter(|key| !(prefix.is_empty() && *key == "version"))
        .map(|key| format!("{file}: `{prefix}{key}` is unknown to this version, left out"))
        .collect()
}

/// Why a file was not read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    /// Not TOML of this shape, without a `version`, or a version there is none of.
    Invalid(String),
    /// Written by a newer Gargouille: left as it is.
    Newer(String),
}

/// A versioned settings file at its path: what it says, what this run wants, and whether this
/// build may write it.
#[derive(Debug, Clone)]
pub struct TomlFile<S> {
    path: PathBuf,
    /// The file as read, edited in place: the user's comments and the keys of newer versions stay.
    document: toml_edit::DocumentMut,
    /// What is on disk.
    saved: S,
    /// What holds for this run: what is on disk, or a change not written yet.
    wanted: S,
    /// Why it was not read, when a newer Gargouille wrote it, it is not valid, or it could not be
    /// read: this one leaves the user's file as it is and goes on with the defaults.
    refused: Option<Refused>,
}

impl<S: VersionedFile> TomlFile<S> {
    /// Reads `path`. A missing file is the defaults. A file this build refuses or cannot read is
    /// the defaults too, logged, and never written over: it is the user's.
    #[must_use]
    pub fn load(path: PathBuf) -> Self {
        let refused = |why: Refused| {
            let (Refused::Invalid(said) | Refused::Newer(said)) = &why;
            tracing::warn!("{said}; Gargouille goes on with the defaults and leaves the file as it is");
            (S::default(), toml_edit::DocumentMut::new(), Some(why))
        };
        let (saved, document, refused) = match std::fs::read_to_string(&path) {
            Ok(text) => match (S::parse(&text), text.parse::<toml_edit::DocumentMut>()) {
                (Ok((settings, warnings)), Ok(document)) => {
                    for warning in warnings {
                        tracing::warn!("{warning}");
                    }
                    (settings, document, None)
                }
                (Err(why), _) => refused(why),
                (Ok(_), Err(error)) => refused(Refused::Invalid(format!("{}: {error}", S::FILE))),
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                (S::default(), toml_edit::DocumentMut::new(), None)
            }
            Err(error) => refused(Refused::Invalid(format!("cannot read {}: {error}", path.display()))),
        };
        Self {
            path,
            document,
            wanted: saved.clone(),
            saved,
            refused,
        }
    }

    /// What holds for this run.
    #[must_use]
    pub fn settings(&self) -> &S {
        &self.wanted
    }

    /// Holds `settings` for this run, and writes them when they differ from what is on disk,
    /// editing the file in place. They count as saved only once written: a failed write is tried
    /// again on the next save. A file this build may not write is left as it is, and that is the
    /// error.
    ///
    /// # Errors
    ///
    /// When the file cannot be written, or may not be.
    pub fn save(&mut self, settings: S) -> std::io::Result<()> {
        self.wanted = settings.clone();
        if settings == self.saved {
            return Ok(());
        }
        if self.refused.is_some() {
            return Err(std::io::Error::other(format!(
                "{} is not this version's to write",
                self.path.display()
            )));
        }
        let mut document = self.document.clone();
        apply(&settings, &mut document);
        crate::common::files::write(&self.path, &document.to_string())?;
        self.document = document;
        self.saved = settings;
        Ok(())
    }

    /// Whether this build may write it.
    #[must_use]
    pub fn writable(&self) -> bool {
        self.refused.is_none()
    }

    /// Why it was not read, and is not written: `None` when it was read, or is missing.
    #[must_use]
    pub fn refused(&self) -> Option<&Refused> {
        self.refused.as_ref()
    }

    /// Where the file is.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A file of one key, `color`, for the shared rules.
    #[derive(Debug, Clone, Default, PartialEq, Eq)]
    struct Colors {
        color: Option<String>,
    }

    impl VersionedFile for Colors {
        const FILE: &'static str = "colors.toml";
        const VERSION: u32 = 1;

        fn read(mut table: toml::Table) -> Result<(Self, Vec<String>), String> {
            let color = match table.remove("color") {
                Some(toml::Value::String(color)) => Some(color),
                Some(other) => return Err(format!("colors.toml: `color` is not text: {other}")),
                None => None,
            };
            Ok((Self { color }, unknown_keys(Self::FILE, "", &table)))
        }

        fn write(&self, document: &mut toml_edit::DocumentMut) {
            match &self.color {
                Some(color) => document["color"] = toml_edit::value(color.as_str()),
                None => {
                    document.remove("color");
                }
            }
        }
    }

    fn red() -> Colors {
        Colors {
            color: Some("red".into()),
        }
    }

    #[test]
    fn the_version_is_required_and_a_newer_one_refused_whatever_its_keys_say() {
        assert!(matches!(Colors::parse("color = \"red\"\n"), Err(Refused::Invalid(_))));
        assert!(matches!(Colors::parse("version = 0\n"), Err(Refused::Invalid(_))));
        assert!(matches!(Colors::parse("version = \"1\"\n"), Err(Refused::Invalid(_))));
        assert!(matches!(Colors::parse("version = 2\n"), Err(Refused::Newer(_))));
        assert!(matches!(
            Colors::parse("version = 2\ncolor = 3\n"),
            Err(Refused::Newer(_))
        ));
        assert!(matches!(
            Colors::parse("version = 1\ncolor = 3\n"),
            Err(Refused::Invalid(_))
        ));
        assert_eq!(Colors::parse("version = 1\n").unwrap(), (Colors::default(), Vec::new()));
    }

    #[test]
    fn unknown_keys_are_warnings_and_what_it_writes_it_reads() {
        let (colors, warnings) = Colors::parse("version = 1\ncolor = \"red\"\nsound = true\n").unwrap();
        assert_eq!(colors, red());
        assert_eq!(warnings, ["colors.toml: `sound` is unknown to this version, left out"]);
        let written = red().to_toml();
        assert!(written.starts_with("version = 1\n"), "{written}");
        assert_eq!(Colors::parse(&written).unwrap().0, red());
    }

    /// A file in its own directory, removed with it.
    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("gargouille-toml-file-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("colors.toml")
    }

    #[test]
    fn a_change_keeps_the_users_comments_and_the_keys_it_does_not_know() {
        let path = scratch("keep");
        std::fs::write(&path, "# Mine.\nversion = 1\nsound = true # a newer key\n").unwrap();
        let mut file = TomlFile::<Colors>::load(path.clone());
        file.save(red()).unwrap();
        let written = std::fs::read_to_string(&path).unwrap();
        assert!(written.starts_with("# Mine.\nversion = 1\n"), "{written}");
        assert!(written.contains("sound = true # a newer key"), "{written}");
        assert!(written.contains("color = \"red\""), "{written}");
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_failed_write_is_tried_again() {
        let path = scratch("retry").parent().unwrap().join("config").join("colors.toml");
        let mut file = TomlFile::<Colors>::load(path.clone());
        // Its directory cannot be made for now: a file is in the way.
        std::fs::write(path.parent().unwrap(), "").unwrap();
        assert!(file.save(red()).is_err());
        assert_eq!(file.settings(), &red(), "it holds for this run");
        std::fs::remove_file(path.parent().unwrap()).unwrap();
        file.save(red()).unwrap();
        assert!(std::fs::read_to_string(&path).unwrap().contains("color = \"red\""));
        std::fs::remove_dir_all(path.parent().unwrap().parent().unwrap()).unwrap();
    }

    #[test]
    fn why_a_file_is_refused_is_kept() {
        let path = scratch("why");
        assert_eq!(
            TomlFile::<Colors>::load(path.clone()).refused(),
            None,
            "missing: the defaults"
        );
        std::fs::write(&path, "version = 2\n").unwrap();
        assert!(matches!(
            TomlFile::<Colors>::load(path.clone()).refused(),
            Some(Refused::Newer(_))
        ));
        std::fs::write(&path, "version = 1\ncolor = 3\n").unwrap();
        let file = TomlFile::<Colors>::load(path.clone());
        assert!(
            matches!(file.refused(), Some(Refused::Invalid(why)) if why.contains("color")),
            "{:?}",
            file.refused()
        );
        assert!(!file.writable());
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_file_it_refuses_is_never_written_over() {
        let path = scratch("refused");
        std::fs::write(&path, "color = \"blue\"\n").unwrap();
        let mut file = TomlFile::<Colors>::load(path.clone());
        assert_eq!(file.settings(), &Colors::default());
        assert!(!file.writable());
        assert!(file.save(red()).is_err(), "not this version's to write");
        assert_eq!(file.settings(), &red(), "it holds for this run");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "color = \"blue\"\n");
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }
}
