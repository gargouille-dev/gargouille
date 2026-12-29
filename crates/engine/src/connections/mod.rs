//! The connections and their feeds while the engine runs: what `sources.toml` says, what connects
//! each, the reading of each feed, and the end of both. A configuration given, or a token written, is
//! compared with what runs ([`difference`]): only what differs ends and begins, the rest goes on.
//!
//! - **One moment at a time:** [`Connections::now`] is a [`Snapshot`], never changed: a change puts
//!   another in its place.
//! - **An end is an end:** what is read through a connection, or for a feed, runs in its life
//!   ([`connection`]). A change takes the old one's place first, waits for what it was doing to be
//!   dropped and its calls to the store to be done, has what was learned through it forgotten, then
//!   begins the new one.
//! - **Each on its own:** connections are tried at the same time, a feed read once its own is
//!   connected: one that does not answer holds no other, nor the next change.
//!
//! They know neither the inbox nor what a feed's read does: the engine gives them that as
//! [`Hooks`]. They tell the engine's [`Status`] what connected; what the reads find is told by the
//! reads.

mod connection;
mod difference;
mod snapshot;
#[cfg(test)]
mod tests;

use std::collections::HashSet;
use std::sync::{Arc, Mutex, PoisonError, RwLock};

use futures::future::{BoxFuture, join_all};
use gargouille_model::Timestamp;
use gargouille_source::{FeedConfig, SourceKind};
use tokio::sync::{SetOnce, watch};
use tokio::task::JoinHandle;

pub(crate) use self::connection::{Connection, Feed, held};
use self::difference::Difference;
pub(crate) use self::snapshot::Snapshot;
use crate::{Result, SourcesConfig, Status, TokenStore};

/// What the connections ask of the engine. None may wait for a change to be made or told
/// ([`Connections::settle`]): a change waits for them.
pub(crate) struct Hooks {
    /// Reads a feed, again and again: dropped when the feed ends.
    pub(crate) read_feed: Box<dyn Fn(Arc<Feed>) -> BoxFuture<'static, ()> + Send + Sync>,
    /// The configuration changed, the connections of these ids having ended: what was learned
    /// through them is to be forgotten, before what takes their place begins. Called while the
    /// change is being made.
    pub(crate) changed: Box<dyn Fn(Vec<String>) -> BoxFuture<'static, ()> + Send + Sync>,
    /// The connection of this id was tried: connected, or not.
    pub(crate) tried: Box<dyn Fn(String) -> BoxFuture<'static, ()> + Send + Sync>,
}

/// The connections of an engine.
pub(crate) struct Connections {
    /// Where the tokens are.
    tokens: Arc<dyn TokenStore>,
    /// Where each one's state is told, and forgotten at its end.
    status: watch::Sender<Status>,
    hooks: Hooks,
    now: RwLock<Arc<Snapshot>>,
    /// What was asked and is not begun yet.
    wanted: Mutex<Option<Wanted>>,
    /// Held from the end of what a change ends to the beginning of what it begins, what was learned
    /// being forgotten in between: one change at a time. Not while connecting.
    changing: tokio::sync::Mutex<()>,
    /// Whether the feeds are read.
    reading: watch::Sender<bool>,
}

/// The changes asked since the last one begun, as one.
#[derive(Default)]
struct Wanted {
    /// The last configuration given, if one was.
    sources: Option<SourcesConfig>,
    /// The connections whose token was written.
    again: HashSet<String>,
    settled: Settled,
}

/// Set once a change is made and told, and what it begins was tried.
type Settled = Arc<SetOnce<()>>;

/// A change made, what it begins not tried yet.
struct Begun {
    /// Each connection begun being tried.
    connecting: Vec<JoinHandle<()>>,
    settled: Settled,
}

impl Connections {
    /// The connections `sources` say, of `kinds`: none is connected before [`start`](Self::start).
    pub(crate) fn new(
        sources: SourcesConfig,
        kinds: Vec<Arc<dyn SourceKind>>,
        tokens: Arc<dyn TokenStore>,
        status: watch::Sender<Status>,
        hooks: Hooks,
    ) -> Self {
        let (now, _) = Snapshot::empty(kinds).next(Some(sources), &HashSet::new());
        Self {
            tokens,
            status,
            hooks,
            now: RwLock::new(Arc::new(now)),
            wanted: Mutex::default(),
            changing: tokio::sync::Mutex::default(),
            reading: watch::channel(false).0,
        }
    }

    /// The connections as they are now.
    pub(crate) fn now(&self) -> Arc<Snapshot> {
        Arc::clone(&self.now.read().unwrap_or_else(PoisonError::into_inner))
    }

    /// Begins those it was made with, once, before any change; resolves once each was tried. Within
    /// the engine's runtime.
    pub(crate) fn start(self: &Arc<Self>) -> impl Future<Output = ()> + Send + use<> {
        let now = self.now();
        let connecting = self.begin(&now, now.connections.keys(), now.feeds.keys());
        async move {
            join_all(connecting).await;
        }
    }

    /// Reads the feeds from now on, each once its connection is connected.
    pub(crate) fn read_feeds(&self) {
        self.reading.send_replace(true);
    }

    /// Connection `id`, once connected, waited for while it is being tried.
    ///
    /// # Errors
    ///
    /// [`Error::NotConnected`](crate::Error::NotConnected) when there is none, or it could not
    /// connect.
    pub(crate) async fn connected(&self, id: &str) -> Result<Arc<Connection>> {
        loop {
            let connection = Arc::clone(self.now().connection(id)?);
            // Ended first: the one that took its place is there already.
            if connection.tried().await {
                return connection.connector().map(|_| connection);
            }
        }
    }

    /// Waits until every connection was tried.
    pub(crate) async fn ready(&self) {
        loop {
            let now = self.now();
            let tried = join_all(now.connections.values().map(|connection| connection.tried())).await;
            if tried.into_iter().all(|tried| tried) {
                return;
            }
        }
    }

    /// `sources` are the configuration from now on; what is given back is for
    /// [`settle`](Self::settle). In the caller's order: of two given in a row, the last one stays.
    ///
    /// # Errors
    ///
    /// When they repeat an id, or have a feed on a connection that does not exist: nothing changes.
    pub(crate) fn set_sources(&self, sources: SourcesConfig) -> Result<Settled> {
        sources.check()?;
        Ok(self.want(|wanted| wanted.sources = Some(sources)))
    }

    /// A token of connection `id` was written or removed: it is to connect again with what the
    /// keychain holds. As [`set_sources`](Self::set_sources).
    pub(crate) fn token_changed(&self, id: String) -> Settled {
        self.want(|wanted| {
            wanted.again.insert(id);
        })
    }

    fn want(&self, change: impl FnOnce(&mut Wanted)) -> Settled {
        let mut wanted = self.wanted.lock().unwrap_or_else(PoisonError::into_inner);
        let wanted = wanted.get_or_insert_default();
        change(wanted);
        Arc::clone(&wanted.settled)
    }

    /// Makes the changes asked and not made yet, then waits for `settled`, the one its caller asked:
    /// made here, or by another's call.
    pub(crate) async fn settle(self: &Arc<Self>, settled: Settled) {
        if let Some(begun) = self.change().await {
            join_all(begun.connecting).await;
            // Its only setter: it was taken with the change.
            let _ = begun.settled.set(());
        }
        settled.wait().await;
    }

    /// Ends what the changes asked end, has it forgotten, and begins what they begin.
    async fn change(self: &Arc<Self>) -> Option<Begun> {
        let _changing = self.changing.lock().await;
        let Wanted {
            sources,
            again,
            settled,
        } = self.wanted.lock().unwrap_or_else(PoisonError::into_inner).take()?;
        let before = self.now();
        let (next, difference) = before.next(sources, &again);
        let next = Arc::new(next);
        // First: who waited for one that ends finds the one that takes its place.
        *self.now.write().unwrap_or_else(PoisonError::into_inner) = Arc::clone(&next);
        end(&before, &difference).await;
        self.status
            .send_modify(|status| forget(status, &before, &next, &difference));
        (self.hooks.changed)(difference.connections.ended().cloned().collect()).await;
        Some(Begun {
            connecting: self.begin(&next, difference.connections.begun(), difference.feeds.begun()),
            settled,
        })
    }

    /// Tries `connections` of `now`, and reads its `feeds` once they may be: the tries, to wait for.
    fn begin<'a>(
        self: &Arc<Self>,
        now: &Arc<Snapshot>,
        connections: impl Iterator<Item = &'a String>,
        feeds: impl Iterator<Item = &'a String>,
    ) -> Vec<JoinHandle<()>> {
        for feed in feeds.filter_map(|id| now.feeds.get(id)) {
            let (this, feed) = (Arc::clone(self), Arc::clone(feed));
            tokio::spawn(async move {
                let read = async {
                    feed.connection.tried().await;
                    // Never fails: the sender is `this`'s.
                    let _ = this.reading.subscribe().wait_for(|reading| *reading).await;
                    (this.hooks.read_feed)(Arc::clone(&feed)).await;
                };
                feed.run(read).await;
            });
        }
        connections
            .filter_map(|id| now.connections.get(id))
            .map(|connection| {
                let (this, now, connection) = (Arc::clone(self), Arc::clone(now), Arc::clone(connection));
                tokio::spawn(async move {
                    connection.run(this.try_out(&now, &connection)).await;
                })
            })
            .collect()
    }

    /// Connects `connection` of `now`, or says why it cannot.
    async fn try_out(&self, now: &Snapshot, connection: &Connection) {
        let kind = now.configured(connection.id()).and_then(|config| now.kind_of(config));
        let outcome = connection.connect(kind, self.tokens.as_ref()).await;
        let error = outcome.as_ref().err().cloned();
        if let Some(error) = &error {
            tracing::warn!(connection = connection.id(), "cannot connect: {error}");
        }
        // Said before its feeds are read, whose reads say more.
        self.status.send_modify(|status| {
            let entry = status.connections.entry(connection.id().to_owned()).or_default();
            entry.connected = error.is_none();
            entry.error = error;
        });
        connection.set(outcome);
        (self.hooks.tried)(connection.id().to_owned()).await;
    }
}

/// Ends what `difference` ends of `before`: once this resolves, none of it stores nor tells
/// anything.
async fn end(before: &Snapshot, difference: &Difference) {
    let feeds = difference.feeds.ended().filter_map(|id| before.feeds.get(id));
    let connections = difference
        .connections
        .ended()
        .filter_map(|id| before.connections.get(id));
    let lives = feeds
        .map(|feed| &feed.life)
        .chain(connections.map(|connection| &connection.life));
    join_all(lives.map(connection::Life::end)).await;
}

/// Takes what `difference` ended out of `status`. A connection that goes on with fewer feeds fails
/// on those left only.
fn forget(status: &mut Status, before: &Snapshot, next: &Snapshot, difference: &Difference) {
    for id in difference.connections.ended() {
        status.connections.remove(id);
    }
    for feed in difference.feeds.ended().filter_map(|id| before.feeds.get(id)) {
        status.feeds.remove(&feed.config.id);
        let connection = &feed.config.connection;
        let left = failing(
            status,
            next.config.feeds.iter().filter(|left| left.connection == *connection),
        );
        // One that is not connected says why itself.
        if let Some(entry) = status.connections.get_mut(connection).filter(|entry| entry.connected) {
            (entry.error, entry.offline_since) = match left {
                Some((error, offline_since)) => (Some(error), offline_since),
                None => (None, None),
            };
        }
    }
}

/// What `feeds` of one connection fail on, if one does: one's error, and since when one cannot reach
/// the connection (the earliest), if one cannot.
pub(crate) fn failing<'a>(
    status: &Status,
    feeds: impl Iterator<Item = &'a FeedConfig>,
) -> Option<(String, Option<Timestamp>)> {
    let failing: Vec<&crate::FeedStatus> = feeds
        .filter_map(|feed| status.feeds.get(&feed.id))
        .filter(|feed| feed.error.is_some())
        .collect();
    let error = failing.first()?.error.clone()?;
    Some((error, failing.iter().filter_map(|feed| feed.offline_since).min()))
}
