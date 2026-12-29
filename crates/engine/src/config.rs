use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use gargouille_source::{ConnectionConfig, FeedConfig, SourceKind};
use serde::Deserialize;

use crate::{Error, Result};

/// The version of `sources.toml` this build reads and writes. Additive changes keep it; a
/// breaking change bumps it.
pub const SOURCES_VERSION: u32 = 1;

/// `sources.toml`: the connections and the feeds read through them.
///
/// ```toml
/// version = 1
///
/// [[connection]]
/// id = "github"
/// kind = "github"
/// url = "https://github.com"
///
/// [[feed]]
/// id = "github-notifications"
/// connection = "github"
/// kind = "notifications"
/// ```
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SourcesConfig {
    /// The connections.
    pub connections: Vec<ConnectionConfig>,
    /// The feeds.
    pub feeds: Vec<FeedConfig>,
    /// What looks wrong but does not stop it from loading: keys this build does not know.
    pub warnings: Vec<String>,
}

/// The file as written.
#[derive(Deserialize)]
struct File {
    version: Option<u32>,
    #[serde(default, rename = "connection")]
    connections: Vec<ConnectionConfig>,
    #[serde(default, rename = "feed")]
    feeds: Vec<FeedConfig>,
    /// Anything else: a newer version's additions, or a typo.
    #[serde(flatten)]
    other: toml::Table,
}

impl SourcesConfig {
    /// Parses `sources.toml` text and checks it.
    ///
    /// # Errors
    ///
    /// When the text is not valid TOML of this shape, has no `version` or a newer one than this
    /// build reads, repeats an id, or has a feed on a connection that does not exist.
    pub fn parse(text: &str) -> Result<Self> {
        let file: File = toml::from_str(text).map_err(|error| Error::Config(error.to_string()))?;
        match file.version {
            None => {
                return Err(Error::Config(format!(
                    "sources.toml has no `version`: add `version = {SOURCES_VERSION}` at the top"
                )));
            }
            Some(version) if version > SOURCES_VERSION => {
                return Err(Error::Config(format!(
                    "sources.toml is version {version}, written by a newer Gargouille; this one reads \
                     version {SOURCES_VERSION}: update it"
                )));
            }
            Some(0) => {
                return Err(Error::Config(
                    "sources.toml has `version = 0`: there is none".to_owned(),
                ));
            }
            Some(_) => {}
        }
        let config = Self {
            warnings: file
                .other
                .keys()
                .map(|key| format!("sources.toml: `{key}` is unknown to this version, left out"))
                .collect(),
            connections: file.connections,
            feeds: file.feeds,
        };
        config.check()?;
        Ok(config)
    }

    /// What `kinds` say looks wrong: options a connection or a feed has that its kind does not
    /// know (typos, or a newer version's). A kind this build does not know is left to connecting,
    /// which fails with its own error.
    #[must_use]
    pub fn unknown_options(&self, kinds: &[Arc<dyn SourceKind>]) -> Vec<String> {
        let kind_of = |id: &str| kinds.iter().find(|kind| kind.id() == id);
        let mut warnings = Vec::new();
        for connection in &self.connections {
            let Some(kind) = kind_of(&connection.kind) else {
                continue;
            };
            let known = kind.connection_options();
            for option in connection
                .options
                .keys()
                .filter(|option| !known.contains(&option.as_str()))
            {
                warnings.push(format!(
                    "connection {:?}: `{option}` is unknown to {}, left out",
                    connection.id, connection.kind
                ));
            }
        }
        for feed in &self.feeds {
            let Some(connection) = self
                .connections
                .iter()
                .find(|connection| connection.id == feed.connection)
            else {
                continue;
            };
            let Some(kind) = kind_of(&connection.kind) else {
                continue;
            };
            let known = kind.feed_options(&feed.kind);
            for option in feed.options.keys().filter(|option| !known.contains(&option.as_str())) {
                warnings.push(format!(
                    "feed {:?}: `{option}` is unknown to a {} {} feed, left out",
                    feed.id, connection.kind, feed.kind
                ));
            }
        }
        warnings
    }

    /// Adds each connection's default views ([`SourceKind::default_views`], #420): for each
    /// connection with an account, the list feed of each view it did not hide (`hidden_views`),
    /// id `<connection>/<view>`, before the feeds configured. A view whose id a configured feed
    /// takes is left out (that feed stays the user's); a connection without an account has none
    /// (no one is "me"). The feeds added, by id, with their view.
    pub fn add_default_views(
        &mut self,
        kinds: &[Arc<dyn SourceKind>],
    ) -> HashMap<String, &'static gargouille_source::DefaultView> {
        let taken: HashSet<String> = self.feeds.iter().map(|feed| feed.id.clone()).collect();
        let mut added = HashMap::new();
        let mut defaults: Vec<FeedConfig> = Vec::new();
        for connection in &self.connections {
            if connection.auth == gargouille_source::Auth::None {
                continue;
            }
            let Some(kind) = kinds.iter().find(|kind| kind.id() == connection.kind) else {
                continue;
            };
            for view in kind.default_views() {
                let feed = view.feed_config(&connection.id);
                if connection.hidden_views.iter().any(|hidden| hidden == view.id) || taken.contains(&feed.id) {
                    continue;
                }
                added.insert(feed.id.clone(), view);
                defaults.push(feed);
            }
        }
        defaults.append(&mut self.feeds);
        self.feeds = defaults;
        added
    }

    /// Reads `sources.toml` at `path`; a missing file is an empty configuration.
    ///
    /// # Errors
    ///
    /// When the file cannot be read or is invalid.
    pub fn load(path: &Path) -> Result<Self> {
        match std::fs::read_to_string(path) {
            Ok(text) => Self::parse(&text),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(Error::Config(format!("{}: {error}", path.display()))),
        }
    }

    /// Fails on an id repeated, or a feed on a connection that does not exist.
    pub(crate) fn check(&self) -> Result<()> {
        let mut connections = HashSet::new();
        for connection in &self.connections {
            if !connections.insert(connection.id.as_str()) {
                return Err(Error::Config(format!(
                    "connection {:?} is declared twice",
                    connection.id
                )));
            }
        }
        let mut feeds = HashSet::new();
        for feed in &self.feeds {
            if !feeds.insert(feed.id.as_str()) {
                return Err(Error::Config(format!("feed {:?} is declared twice", feed.id)));
            }
            if !connections.contains(feed.connection.as_str()) {
                return Err(Error::Config(format!(
                    "feed {:?} reads through connection {:?}, which is not declared",
                    feed.id, feed.connection
                )));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connections_and_feeds_are_read() {
        let config = SourcesConfig::parse(
            r#"
            version = 1

            [[connection]]
            id = "github"
            kind = "github"
            url = "https://github.com"

            [[connection]]
            id = "openshift-jira"
            kind = "jira"
            url = "https://issues.redhat.com"
            auth = "none"

            [[feed]]
            id = "ocp-bugs"
            connection = "openshift-jira"
            kind = "jql"
            name = "OpenShift bugs"
            query = "project = OCPBUGS"
            "#,
        )
        .unwrap();
        assert_eq!(config.connections.len(), 2);
        assert_eq!(config.feeds[0].options["query"], "project = OCPBUGS");
    }

    #[test]
    fn a_feed_on_an_unknown_connection_is_refused() {
        let error = SourcesConfig::parse(
            r#"
            version = 1

            [[feed]]
            id = "notifications"
            connection = "nowhere"
            kind = "notifications"
            "#,
        )
        .unwrap_err();
        assert!(error.to_string().contains("nowhere"), "{error}");
    }

    #[test]
    fn a_repeated_id_is_refused() {
        let connection = "[[connection]]\nid = \"github\"\nkind = \"github\"\nurl = \"https://github.com\"\n";
        assert!(SourcesConfig::parse(&format!("version = 1\n{connection}{connection}")).is_err());
    }

    #[test]
    fn the_version_is_required_and_a_newer_one_refused() {
        let missing =
            SourcesConfig::parse("[[connection]]\nid = \"a\"\nkind = \"github\"\nurl = \"https://github.com\"\n")
                .unwrap_err();
        assert!(missing.to_string().contains("add `version = 1`"), "{missing}");
        let newer = SourcesConfig::parse("version = 2\n").unwrap_err();
        assert!(newer.to_string().contains("written by a newer Gargouille"), "{newer}");
        assert!(SourcesConfig::parse("version = 0\n").is_err());
        assert_eq!(SourcesConfig::parse("version = 1\n").unwrap().connections, []);
    }

    #[test]
    fn unknown_top_level_keys_are_warnings() {
        let config = SourcesConfig::parse("version = 1\nworkspaces = []\n").unwrap();
        assert_eq!(
            config.warnings,
            ["sources.toml: `workspaces` is unknown to this version, left out"]
        );
    }

    struct Kind;

    impl SourceKind for Kind {
        fn identity(&self) -> gargouille_model::SourceIdentity {
            gargouille_model::SourceIdentity {
                id: "fake",
                name: "Fake",
                mark: b"<svg/>",
                color_light: 0,
                color_dark: 0,
                reactions: &[],
            }
        }

        fn id(&self) -> &'static str {
            "fake"
        }

        fn feed_kinds(&self) -> &'static [gargouille_source::FeedKind] {
            &[]
        }

        fn connect(
            &self,
            _: &ConnectionConfig,
            _: &dyn gargouille_source::Secrets,
        ) -> gargouille_source::Result<Arc<dyn gargouille_source::Connector>> {
            Err(gargouille_source::Error::Unsupported)
        }

        fn connection_options(&self) -> &'static [&'static str] {
            &["email"]
        }

        fn feed_options(&self, feed: &str) -> &'static [&'static str] {
            match feed {
                "jql" => &["query"],
                _ => &[],
            }
        }
    }

    #[test]
    fn options_a_kind_does_not_know_are_warnings() {
        let config = SourcesConfig::parse(
            r#"
            version = 1

            [[connection]]
            id = "work"
            kind = "fake"
            url = "https://example.com"
            email = "me@example.com"
            mail = "typo"

            [[connection]]
            id = "other"
            kind = "unknown-kind"
            url = "https://example.com"
            anything = 1

            [[feed]]
            id = "bugs"
            connection = "work"
            kind = "jql"
            jql_query = "project = X"
            "#,
        )
        .unwrap();
        let kinds: Vec<Arc<dyn SourceKind>> = vec![Arc::new(Kind)];
        assert_eq!(
            config.unknown_options(&kinds),
            [
                "connection \"work\": `mail` is unknown to fake, left out",
                "feed \"bugs\": `jql_query` is unknown to a fake jql feed, left out",
            ]
        );
    }

    #[test]
    fn a_missing_file_is_an_empty_configuration() {
        let config = SourcesConfig::load(Path::new("/nonexistent/gargouille/sources.toml")).unwrap();
        assert_eq!(config, SourcesConfig::default());
    }
}
