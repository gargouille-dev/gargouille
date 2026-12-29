//! The configuration and what runs of it, as they are at one moment.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use gargouille_model::ItemKey;
use gargouille_source::{ConnectionConfig, Connector, DefaultView, FeedConfig, FeedKind, SourceHost, SourceKind};

use super::connection::{Connection, Feed};
use super::difference::Difference;
use crate::{Error, Result, SourcesConfig, connection_host};

/// The connections and their feeds at one moment. A function reads one, whatever it asks of it: a
/// change made meanwhile is in the next.
#[derive(Default)]
pub(crate) struct Snapshot {
    kinds: Vec<Arc<dyn SourceKind>>,
    /// As given, the connections' default views added to the feeds.
    pub(crate) config: SourcesConfig,
    /// The default views added, by their feed's id.
    default_views: HashMap<String, &'static DefaultView>,
    pub(super) connections: HashMap<String, Arc<Connection>>,
    pub(super) feeds: HashMap<String, Arc<Feed>>,
}

impl Snapshot {
    /// Of `kinds`, with nothing configured.
    pub(super) fn empty(kinds: Vec<Arc<dyn SourceKind>>) -> Self {
        Self {
            kinds,
            ..Self::default()
        }
    }

    /// The one after it: configured as `sources` say (as it is, if none), the connections `again`
    /// new ones. What does not change is the same in both.
    pub(super) fn next(&self, sources: Option<SourcesConfig>, again: &HashSet<String>) -> (Self, Difference) {
        let (config, default_views) = match sources {
            Some(mut sources) => {
                sources.warnings.extend(sources.unknown_options(&self.kinds));
                let default_views = sources.add_default_views(&self.kinds);
                (sources, default_views)
            }
            None => (self.config.clone(), self.default_views.clone()),
        };
        let difference = Difference::between(&self.config, &config, again);
        let begun: HashSet<&String> = difference.connections.begun().collect();
        let connections: HashMap<String, Arc<Connection>> = config
            .connections
            .iter()
            .map(|config| {
                let connection = match self.connections.get(&config.id) {
                    Some(kept) if !begun.contains(&config.id) => Arc::clone(kept),
                    _ => Arc::new(Connection::new(config.clone())),
                };
                (config.id.clone(), connection)
            })
            .collect();
        let begun: HashSet<&String> = difference.feeds.begun().collect();
        let feeds = config
            .feeds
            .iter()
            .filter_map(|config| {
                let feed = match self.feeds.get(&config.id) {
                    Some(kept) if !begun.contains(&config.id) => Arc::clone(kept),
                    _ => {
                        let connection = Arc::clone(connections.get(&config.connection)?);
                        Arc::new(Feed::new(config.clone(), connection))
                    }
                };
                Some((config.id.clone(), feed))
            })
            .collect();
        let next = Self {
            kinds: self.kinds.clone(),
            config,
            default_views,
            connections,
            feeds,
        };
        (next, difference)
    }

    /// What `sources.toml` says of connection `id`.
    pub(crate) fn configured(&self, id: &str) -> Option<&ConnectionConfig> {
        self.config.connections.iter().find(|connection| connection.id == id)
    }

    /// The kind of source `connection` is of, when this build knows it.
    pub(crate) fn kind_of(&self, connection: &ConnectionConfig) -> Option<&Arc<dyn SourceKind>> {
        self.kinds.iter().find(|kind| kind.id() == connection.kind)
    }

    /// Connection `id`, connected or not.
    pub(crate) fn connection(&self, id: &str) -> Result<&Arc<Connection>> {
        self.connections
            .get(id)
            .ok_or_else(|| Error::NotConnected(id.to_owned()))
    }

    /// What reads connection `id`, when it is connected.
    pub(crate) fn connector(&self, id: &str) -> Result<Arc<dyn Connector>> {
        self.connection(id)?.connector()
    }

    /// The connections connected, in `sources.toml`'s order.
    pub(crate) fn connected(&self) -> impl Iterator<Item = &Arc<Connection>> {
        self.config
            .connections
            .iter()
            .filter_map(|config| self.connections.get(&config.id))
            .filter(|connection| connection.connector().is_ok())
    }

    /// The feeds read, in the configuration's order.
    pub(crate) fn feeds(&self) -> impl Iterator<Item = &Arc<Feed>> {
        self.config.feeds.iter().filter_map(|config| self.feeds.get(&config.id))
    }

    /// Who the user is on the connections that said it, by connection.
    pub(crate) fn logins(&self) -> HashMap<String, String> {
        self.connections
            .iter()
            .filter_map(|(id, connection)| Some((id.clone(), connection.login()?)))
            .collect()
    }

    /// What kind of feed `feed` is, as its connection's kind declares it; `None` when its
    /// connection or the kind is not known.
    pub(crate) fn feed_kind(&self, feed: &FeedConfig) -> Option<&'static FeedKind> {
        let kind = self.kind_of(self.configured(&feed.connection)?)?;
        kind.feed_kinds().iter().find(|known| known.id == feed.kind)
    }

    /// The default view `feed` reads, when the engine created it for its connection
    /// ([`SourcesConfig::add_default_views`]).
    pub(crate) fn default_view(&self, feed: &FeedConfig) -> Option<&'static DefaultView> {
        self.default_views.get(&feed.id).copied()
    }

    /// The ids of the event feeds ([`FeedKind::event`]): those whose items reach the inbox, the
    /// tray, notifications and briefs.
    pub(crate) fn event_feeds(&self) -> HashSet<String> {
        self.config
            .feeds
            .iter()
            .filter(|feed| self.feed_kind(feed).is_some_and(|kind| kind.event))
            .map(|feed| feed.id.clone())
            .collect()
    }

    /// Each connection's kind and host, by id.
    pub(crate) fn hosts(&self) -> HashMap<String, SourceHost> {
        self.each_host().collect()
    }

    /// The connections' hosts, by kind, in `sources.toml`'s order: where a text's references may
    /// point.
    pub(crate) fn source_hosts(&self) -> Vec<SourceHost> {
        self.each_host().map(|(_, host)| host).collect()
    }

    fn each_host(&self) -> impl Iterator<Item = (String, SourceHost)> {
        self.config.connections.iter().filter_map(|connection| {
            let host = SourceHost {
                kind: connection.kind.clone(),
                host: connection_host(&connection.url)?,
            };
            Some((connection.id.clone(), host))
        })
    }

    /// The connections of `key`'s kind and host, connected or not, in `sources.toml`'s order.
    pub(crate) fn of(&self, key: &ItemKey) -> impl Iterator<Item = &Arc<Connection>> {
        self.config
            .connections
            .iter()
            .filter(|connection| is_of(connection, key))
            .filter_map(|connection| self.connections.get(&connection.id))
    }

    /// The connections connected, those of `home`'s kind and host first, in `sources.toml`'s
    /// order: the first whose attachment an image is reads it ([`crate::Engine::image`]).
    pub(crate) fn attachment_connectors(&self, home: Option<&ItemKey>) -> Vec<(String, Arc<dyn Connector>)> {
        let (first, rest): (Vec<_>, Vec<_>) = self
            .config
            .connections
            .iter()
            .partition(|connection| home.is_some_and(|home| is_of(connection, home)));
        first
            .into_iter()
            .chain(rest)
            .filter_map(|connection| Some((connection.id.clone(), self.connector(&connection.id).ok()?)))
            .collect()
    }
}

/// Whether `connection` is of `key`'s kind and host.
fn is_of(connection: &ConnectionConfig, key: &ItemKey) -> bool {
    connection.kind == key.kind() && connection_host(&connection.url).as_deref() == Some(key.host())
}
