//! One item read by its key, for what names an item no feed brought: a linked item, a reference
//! in a text, a pasted link. The item is stored as any item (no feed lists it, so it is in no
//! inbox group) and the change published, so what shows it follows.
//!
//! Bounded so that a text being typed cannot send a storm of requests: a key read or being read
//! is not asked again, one not found (or failing) not again for [`MISS_FOR`], at most
//! [`AT_ONCE`] reads at a time, and none through a connection not connected, whose quota is spent
//! or that cannot be reached (another of the same host is asked instead; with none, the key is
//! asked again later, not cached as missing).
//!
//! A read the user asks for (a pasted link opened: [`item_asked`]) is not bounded so: it is
//! asked whatever was missed lately, and joins a read of the same key in flight.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use gargouille_model::{Item, ItemKey, Timestamp};
use gargouille_source::Lookup;

use crate::connections::Connection;
use crate::{Result, Shared};

/// How many items are read at a time, across connections.
pub(crate) const AT_ONCE: usize = 2;
/// How long a key not found, or whose read failed, is not asked again.
pub(crate) const MISS_FOR: Duration = Duration::from_mins(10);

/// What is being read, and what was not found lately.
pub(crate) struct Fetches {
    slots: tokio::sync::Semaphore,
    /// Each connection's turn for people searches: one at a time, apart from item reads' slots.
    people: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    state: Mutex<State>,
    /// Told each time a read ends: who waits for a key being read looks again.
    ended: tokio::sync::Notify,
}

#[derive(Default)]
struct State {
    reading: HashSet<ItemKey>,
    missed: HashMap<ItemKey, Instant>,
    /// Connections a lookup found rate limited or unreachable, passed by until then, and why: by
    /// what was asked, as a search's quota is its own.
    limited: HashMap<(String, Asking), (Instant, PassedBy)>,
}

/// What a lookup asks a connection. A source may limit its searches apart from its other reads
/// (GitHub's search quota is its own): a rate limit met by one passes by that one only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Asking {
    /// An item by its key.
    Item,
    /// A search (`Lookup::Search`).
    Search,
    /// People to mention (`Connector::people`): asked as the user types, its own limit (GitHub
    /// answers it through GraphQL, not its search's quota).
    People,
}

/// Why a lookup passes a connection by.
#[derive(Debug, Clone)]
enum PassedBy {
    /// Its source said it is rate limited, until when if it said.
    RateLimited(Option<Timestamp>),
    /// It could not be reached.
    Unreachable(String),
}

impl PassedBy {
    /// What a request through it would fail with.
    fn error(self) -> gargouille_source::Error {
        match self {
            Self::RateLimited(reset_at) => gargouille_source::Error::RateLimited { reset_at },
            Self::Unreachable(why) => gargouille_source::Error::Unreachable(why),
        }
    }
}

/// How long a connection a lookup found unreachable (or rate limited, its source not saying
/// until when) is passed by.
pub(crate) const PASS_BY: Duration = Duration::from_mins(1);
/// The longest a rate limit passes a connection by.
const PASS_BY_AT_MOST: Duration = Duration::from_hours(1);

impl Default for Fetches {
    fn default() -> Self {
        Self {
            slots: tokio::sync::Semaphore::new(AT_ONCE),
            people: Mutex::default(),
            state: Mutex::default(),
            ended: tokio::sync::Notify::new(),
        }
    }
}

impl Fetches {
    /// Whether `key` may be read now: not being read and, unless the user `asked` for it, not
    /// missed lately. When it may, it is being read until [`Fetches::end`].
    fn begin(&self, key: &ItemKey, asked: bool) -> Begin {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if state.reading.contains(key) {
            return Begin::Reading;
        }
        if !asked && state.missed.get(key).is_some_and(|at| at.elapsed() < MISS_FOR) {
            return Begin::Missed;
        }
        state.missed.remove(key);
        state.reading.insert(key.clone());
        Begin::Begun
    }

    /// Passes `connection` by for `asking` until `until`, for `why`.
    fn limit(&self, connection: &str, asking: Asking, until: Instant, why: PassedBy) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.limited.insert((connection.to_owned(), asking), (until, why));
    }

    /// Why `connection` is passed by for `asking` now, if it is.
    fn passed_by(&self, connection: &str, asking: Asking) -> Option<PassedBy> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let now = Instant::now();
        state.limited.retain(|_, (until, _)| *until > now);
        state
            .limited
            .get(&(connection.to_owned(), asking))
            .map(|(_, why)| why.clone())
    }

    /// The configuration changed, `connections` having ended: they are not passed by any more, and
    /// what no connection found may be found now.
    pub(crate) fn forget(&self, connections: &[String]) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.missed.clear();
        state
            .limited
            .retain(|(connection, _), _| !connections.contains(connection));
    }

    /// Whether `key` is cached as missing.
    #[cfg(test)]
    pub(crate) fn missed(&self, key: &ItemKey) -> bool {
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.missed.get(key).is_some_and(|at| at.elapsed() < MISS_FOR)
    }

    /// One of the slots reads take, held while it reads.
    /// `connection`'s turn for a people search, once the one before is over: they go one at a
    /// time per connection, never taking an item read's slot.
    pub(crate) async fn people_turn(&self, connection: &str) -> tokio::sync::OwnedMutexGuard<()> {
        let turn = Arc::clone(
            self.people
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .entry(connection.to_owned())
                .or_default(),
        );
        turn.lock_owned().await
    }

    pub(crate) async fn slot(&self) -> Result<tokio::sync::SemaphorePermit<'_>> {
        self.slots.acquire().await.map_err(|_| crate::Error::Stopped)
    }

    /// `key` was read; `missed` when it is still not stored.
    fn end(&self, key: &ItemKey, missed: bool) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.reading.remove(key);
        if missed {
            let now = Instant::now();
            state.missed.retain(|_, at| now.duration_since(*at) < MISS_FOR);
            state.missed.insert(key.clone(), now);
        }
        drop(state);
        self.ended.notify_waiters();
    }
}

/// Whether a read of a key begins ([`Fetches::begin`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Begin {
    /// It does: being read until [`Fetches::end`].
    Begun,
    /// Another read of it is in flight.
    Reading,
    /// Not found lately, or its read failed.
    Missed,
}

/// How a read ended.
enum Read {
    /// Read and stored, under its own key (an issue number may be a pull request's).
    Stored(Box<Item>),
    /// Not there, not readable by any connection, or failed: not asked again for a while.
    Missed,
    /// Not asked, or asked and rate limited or cut off: no connection of its host may be asked
    /// now (not connected, its quota spent, unreachable). Asked again later.
    Skipped,
}

/// Item `key`: stored, or read from its source and stored. `None` when no connection reads it,
/// its source does not have it, or it is not read now (being read, missed lately, the connection
/// limited); what is read later is published.
pub(crate) async fn item(shared: &Shared, key: ItemKey) -> Result<Option<Item>> {
    let lookup = key.clone();
    if let Some(item) = shared.store(move |store| store.read(|r| r.item(&lookup))).await? {
        return Ok(Some(item));
    }
    if shared.fetches.begin(&key, false) != Begin::Begun {
        return Ok(None);
    }
    read_begun(shared, key).await
}

/// Item `key`, as the user asked for it (a pasted link opened): stored, or read from its source
/// and stored, whatever was missed lately; while it is being read, once that read ends. `None`
/// when no connection reads it, its source does not have it, or its connection is limited now.
pub(crate) async fn item_asked(shared: &Shared, key: ItemKey) -> Result<Option<Item>> {
    loop {
        let ended = shared.fetches.ended.notified();
        let mut ended = std::pin::pin!(ended);
        // Told of every read ending from here on, before looking.
        ended.as_mut().enable();
        let lookup = key.clone();
        if let Some(item) = shared.store(move |store| store.read(|r| r.item(&lookup))).await? {
            return Ok(Some(item));
        }
        if shared.fetches.begin(&key, true) == Begin::Begun {
            return read_begun(shared, key).await;
        }
        ended.await;
    }
}

/// Which item a text names, of its `candidates` (a number may be an issue's or a pull request's):
/// the stored one, or the first its source has, read and stored. One being read (a chip shows it,
/// say) is waited for, not read twice; one missed lately is not asked again. `None` when none is
/// found, or can be read now.
pub(crate) async fn named(shared: &Shared, candidates: &[ItemKey]) -> Result<Option<ItemKey>> {
    for candidate in candidates {
        loop {
            let ended = shared.fetches.ended.notified();
            let mut ended = std::pin::pin!(ended);
            // Told of every read ending from here on, before looking.
            ended.as_mut().enable();
            let begin = shared.fetches.begin(candidate, false);
            // Looked for once the read may begin: one that ended just before stored it, maybe
            // under another candidate's key.
            let stored = {
                let candidates = candidates.to_vec();
                shared.store(move |store| store.read(|r| stored(r, &candidates))).await
            };
            match (stored, begin) {
                (Ok(None), Begin::Begun) => match read_begun(shared, candidate.clone()).await? {
                    Some(item) => return Ok(Some(item.key)),
                    None => break,
                },
                (Ok(None), Begin::Reading) => ended.await,
                (Ok(None), Begin::Missed) => break,
                (stored, begin) => {
                    if begin == Begin::Begun {
                        shared.fetches.end(candidate, false);
                    }
                    return stored;
                }
            }
        }
    }
    Ok(None)
}

/// The first of `candidates` that is stored.
pub(crate) fn stored(
    r: &gargouille_store::Reader<'_>,
    candidates: &[ItemKey],
) -> gargouille_store::Result<Option<ItemKey>> {
    for candidate in candidates {
        if r.item(candidate)?.is_some() {
            return Ok(Some(candidate.clone()));
        }
    }
    Ok(None)
}

/// Reads `key`, whose read [`Fetches::begin`] let begin, and ends it.
async fn read_begun(shared: &Shared, key: ItemKey) -> Result<Option<Item>> {
    let read = read(shared, &key).await;
    let missed = match &read {
        Ok(Read::Stored(item)) => item.key != key,
        Ok(Read::Skipped) => false,
        Ok(Read::Missed) | Err(_) => true,
    };
    shared.fetches.end(&key, missed);
    match read? {
        Read::Stored(item) => Ok(Some(*item)),
        Read::Missed | Read::Skipped => Ok(None),
    }
}

async fn read(shared: &Shared, key: &ItemKey) -> Result<Read> {
    let connection = match connection_of(shared, key).await {
        Reader::Connection(connection) => connection,
        Reader::NoneNow => return Ok(Read::Skipped),
        Reader::None => return Ok(Read::Missed),
    };
    let connector = connection.connector()?;
    let _slot = shared.fetches.slot().await?;
    let looked_up = connection.run(async {
        connector
            .lookup(&Lookup::Reference(key.clone()))
            .await
            .map_err(|error| (pass_by(shared, connection.id(), Asking::Item, &error), error))
    });
    let connection = connection.id();
    let items = match looked_up.await {
        Some(Ok(items)) => items,
        Some(Err((_, gargouille_source::Error::Unsupported | gargouille_source::Error::NotFound))) => {
            return Ok(Read::Missed);
        }
        Some(Err((true, error))) => {
            tracing::debug!(connection, "reading an item by its key: {error}");
            return Ok(Read::Skipped);
        }
        Some(Err((false, error))) => {
            tracing::warn!(connection, "cannot read an item by its key: {error}");
            return Err(error.into());
        }
        // It ended meanwhile: asked again through what took its place.
        None => return Ok(Read::Skipped),
    };
    let Some(item) = items.into_iter().next() else {
        return Ok(Read::Missed);
    };
    let stored = item.clone();
    shared.write(move |w| w.put_item(&stored)).await?;
    Ok(Read::Stored(Box::new(item)))
}

/// Which connection reads an item.
enum Reader {
    /// This one: connected, its quota not spent, reachable.
    Connection(Arc<Connection>),
    /// Some are configured for its kind and host, none may be asked now.
    NoneNow,
    /// None is configured for its kind and host.
    None,
}

/// The first connection of `key`'s kind and host that may be asked now, those being tried waited for.
async fn connection_of(shared: &Shared, key: &ItemKey) -> Reader {
    let now = shared.connections.now();
    let mut some = false;
    for connection in now.of(key) {
        some = true;
        if let Ok(connection) = shared.connections.connected(connection.id()).await
            && refusal(shared, connection.id(), Asking::Item).is_none()
        {
            return Reader::Connection(connection);
        }
    }
    if some { Reader::NoneNow } else { Reader::None }
}

/// The first connection of `key`'s kind and host that may be asked `asking` now (people to
/// mention on it, say); when none may, what asking the first would fail with.
pub(crate) async fn asked_about(shared: &Shared, key: &ItemKey, asking: Asking) -> Result<Arc<Connection>> {
    let now = shared.connections.now();
    let mut why = None;
    for connection in now.of(key) {
        match may_ask(shared, connection.id(), asking).await {
            Ok(connection) => return Ok(connection),
            Err(error) => why = why.or(Some(error)),
        }
    }
    Err(why.unwrap_or_else(|| crate::Error::NotConnected(format!("{}:{}", key.kind(), key.host()))))
}

/// `connection`, waited for while it is being tried, when it may be asked `asking` now, by a lookup
/// made on demand (a search at its source): it is connected, can be reached and is not passed by for
/// it; else what asking would fail with.
pub(crate) async fn may_ask(shared: &Shared, connection: &str, asking: Asking) -> Result<Arc<Connection>> {
    let connected = shared.connections.connected(connection).await?;
    refusal(shared, connection, asking).map_or(Ok(connected), |error| Err(error.into()))
}

/// What asking `connection` `asking` would fail with now, by what the status says (it cannot be
/// reached; for an item, the connection's quota spent until it resets: a search's quota is not
/// the one feeds report) and what lookups met (a rate limit for the same asking, no answer);
/// `None` when it may be asked.
fn refusal(shared: &Shared, connection: &str, asking: Asking) -> Option<gargouille_source::Error> {
    if let Some(state) = shared.status.borrow().connections.get(connection) {
        if asking == Asking::Item
            && let Some(quota) = state.quota
            && quota.remaining == 0
            && quota.reset_at.is_none_or(|reset_at| reset_at > Timestamp::now())
        {
            return Some(gargouille_source::Error::RateLimited {
                reset_at: quota.reset_at,
            });
        }
        if state.offline_since.is_some() {
            return Some(gargouille_source::Error::Unreachable(
                state.error.clone().unwrap_or_else(|| "offline".to_owned()),
            ));
        }
    }
    shared.fetches.passed_by(connection, asking).map(PassedBy::error)
}

/// Passes `connection` by when a lookup through it met `error`: a rate limit (until it resets,
/// [`PASS_BY_AT_MOST`] at most) for what was asked only, no answer ([`PASS_BY`]) for anything;
/// whether it did.
pub(crate) fn pass_by(shared: &Shared, connection: &str, asking: Asking, error: &gargouille_source::Error) -> bool {
    match error {
        gargouille_source::Error::RateLimited { reset_at } => {
            let wait = reset_at.map_or(PASS_BY, |reset_at| {
                let left = u64::try_from(reset_at.0.saturating_sub(Timestamp::now().0)).unwrap_or(0);
                Duration::from_millis(left).clamp(Duration::from_secs(1), PASS_BY_AT_MOST)
            });
            shared.fetches.limit(
                connection,
                asking,
                Instant::now() + wait,
                PassedBy::RateLimited(*reset_at),
            );
        }
        gargouille_source::Error::Unreachable(why) => {
            for asking in [Asking::Item, Asking::Search, Asking::People] {
                shared.fetches.limit(
                    connection,
                    asking,
                    Instant::now() + PASS_BY,
                    PassedBy::Unreachable(why.clone()),
                );
            }
        }
        _ => return false,
    }
    true
}
