//! Details read in the background (#298): the open items of the inbox that need the user (an
//! event feed's, #418) have their details
//! (state, changes, mergeability, reviews, checks) read on each sync round they changed, when
//! their kind asks for it ([`Connector::reads_in_background`]), so that the attention rules and
//! briefs see them as they are. An unchanged item is read again only while its checks run, every
//! [`CHECKS_EVERY`] until they end (#797), and after a failed read, later and later; an open page
//! reads its running checks live ([`crate::live`]).
//!
//! Each read gives the source the stored validator: an unchanged answer costs no quota where the
//! source has conditional requests, and writes nothing. A round reads at most
//! [`MAX_PER_ROUND`] items of a connection, the newest first, one after another (the
//! connections at the same time); it leaves a connection whose quota runs low alone, stops at
//! one whose quota is spent (until it resets) or which cannot be reached, and keeps what is
//! stored.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use gargouille_model::{Care, Item, ItemKey, Timestamp};
use gargouille_source::{Connector, Error as SourceError, Fetched, Quota, Validator};

use crate::{Error, Result, Shared, inbox, items, stacks, sync};

/// Items of one connection read in a round, at most.
pub(crate) const MAX_PER_ROUND: usize = 20;

/// How often an item whose checks still ran when it was last read is read again in the
/// background, until they have ended (#797): the rules and its brief say how they ended (checks
/// failed, ready to merge). Nothing else is read again without changing.
pub(crate) const CHECKS_EVERY: Duration = Duration::from_mins(10);

/// How long a connection whose quota is spent waits when the source does not say when it resets.
const SPENT_WAIT: Duration = Duration::from_mins(15);

/// What the engine remembers of its background reads, in memory: after a start, each item is
/// read once again (with its stored validator, so at no cost where nothing changed).
#[derive(Debug, Default)]
pub(crate) struct Schedule {
    /// Each item's last read: the version it was read at, and when.
    reads: Mutex<HashMap<ItemKey, Read>>,
    /// Connections whose quota is spent, until it resets.
    paused: Mutex<HashMap<String, Instant>>,
    /// Connections whose last round stopped, refused or unreachable, until one of their reads
    /// succeeds.
    stopped: Mutex<HashSet<String>>,
    /// Held by a round: rounds started together (a feed read waking the background one while
    /// `sync_once` runs its own) run one after the other, so no item is read twice.
    round: tokio::sync::Mutex<()>,
}

#[derive(Debug, Clone, Copy)]
struct Read {
    version: Timestamp,
    at: Instant,
    /// How long after `at` it is read again though it did not change: while its checks run
    /// ([`CHECKS_EVERY`]), or after a failure (backing off); never otherwise.
    again_after: Option<Duration>,
    /// How many reads of this version failed in a row: nothing was stored.
    failures: u32,
}

impl Schedule {
    /// `item` was read at `at` (opened, or in a round); `running`: its checks had not all ended.
    pub(crate) fn read(&self, item: &Item, at: Instant, running: bool) {
        self.record(item, at, running.then_some(CHECKS_EVERY), 0);
        self.stopped
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&item.connection);
    }

    /// Reading `item` at `at` failed: read again when it changes, or later and later, as a feed
    /// is (`poll` its interval, [`sync::doubling`]).
    fn failed(&self, item: &Item, at: Instant, poll: Duration) {
        let failures = self
            .reads
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&item.key)
            .filter(|read| read.version == item.updated_at)
            .map_or(0, |read| read.failures)
            .saturating_add(1);
        self.record(item, at, Some(sync::doubling(poll, failures)), failures);
    }

    fn record(&self, item: &Item, at: Instant, again_after: Option<Duration>, failures: u32) {
        self.reads.lock().unwrap_or_else(PoisonError::into_inner).insert(
            item.key.clone(),
            Read {
                version: item.updated_at,
                at,
                again_after,
                failures,
            },
        );
    }

    /// `connection`'s background reads stopped (refused, unreachable) until one succeeds.
    fn stop(&self, connection: &str) {
        self.stopped
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(connection.to_owned());
    }

    /// Whether reading `item` as it is now failed, or its connection's reads stopped.
    fn refused(&self, item: &Item) -> bool {
        self.stopped
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(&item.connection)
            || self
                .reads
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .get(&item.key)
                .is_some_and(|read| read.failures > 0 && read.version == item.updated_at)
    }

    /// Whether `item` is to be read at `now`: never read, changed since its last read, or its
    /// time to be read again came (its checks ran, or its read failed).
    fn due(&self, item: &Item, now: Instant) -> bool {
        self.reads
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&item.key)
            .is_none_or(|read| {
                read.version != item.updated_at
                    || read
                        .again_after
                        .is_some_and(|wait| now.saturating_duration_since(read.at) >= wait)
            })
    }

    /// Forgets the items not in `kept`: they left "needs me", closed or were marked done.
    fn keep(&self, kept: &HashSet<ItemKey>) {
        self.reads
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|key, _| kept.contains(key));
    }

    /// Whether `connection`'s quota is spent at `now`.
    fn paused(&self, connection: &str, now: Instant) -> bool {
        let mut paused = self.paused.lock().unwrap_or_else(PoisonError::into_inner);
        match paused.get(connection) {
            Some(until) if *until > now => true,
            Some(_) => {
                paused.remove(connection);
                false
            }
            None => false,
        }
    }

    fn pause(&self, connection: &str, until: Instant) {
        self.paused
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(connection.to_owned(), until);
    }
}

/// Who the user is on each connection, asked once (in memory only: an account name is never
/// written down), and the connections that cannot say (no account).
#[derive(Debug, Default)]
pub(crate) struct Logins {
    known: Mutex<HashMap<String, String>>,
    none: Mutex<HashSet<String>>,
}

impl Logins {
    /// Remembers `connection`'s login; whether it is new.
    pub(crate) fn learn(&self, connection: &str, login: &str) -> bool {
        let mut known = self.known.lock().unwrap_or_else(PoisonError::into_inner);
        if known.get(connection).is_some_and(|known| known == login) {
            return false;
        }
        known.insert(connection.to_owned(), login.to_owned());
        true
    }

    /// Every login known, by connection.
    pub(crate) fn all(&self) -> HashMap<String, String> {
        self.known.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// The connections whose login is still to ask.
    fn unknown(&self, connections: impl IntoIterator<Item = String>) -> Vec<String> {
        let known = self.known.lock().unwrap_or_else(PoisonError::into_inner);
        let none = self.none.lock().unwrap_or_else(PoisonError::into_inner);
        connections
            .into_iter()
            .filter(|connection| !known.contains_key(connection) && !none.contains(connection))
            .collect()
    }

    fn has_none(&self, connection: &str) {
        self.none
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(connection.to_owned());
    }
}

/// Asks the connections whose login is not known yet who the user is on them (once each, the
/// connections at the same time); a connection without an account is not asked again.
async fn learn_logins(shared: &Shared) {
    let connected: Vec<String> = shared
        .connectors
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .keys()
        .cloned()
        .collect();
    let unknown = shared.logins.unknown(connected);
    futures::future::join_all(unknown.into_iter().map(|connection| async move {
        let Ok(connector) = shared.connector(&connection) else {
            return;
        };
        match connector.login().await {
            Ok(login) => shared.learned_login(&connection, &login).await,
            Err(SourceError::Unauthorized(_) | SourceError::Unsupported | SourceError::NotFound) => {
                shared.logins.has_none(&connection);
            }
            // Asked again on the next round.
            Err(error) => tracing::info!(connection, "cannot ask who the user is: {error}"),
        }
    }))
    .await;
}

/// Pauses `connection`'s reads of details (the background's, the live ones) until its quota
/// resets at `reset_at`, said or not.
pub(crate) fn pause_until_reset(shared: &Shared, connection: &str, reset_at: Option<Timestamp>, now: Instant) {
    // A reset said to be past (clocks differ) still waits a poll interval, as feeds do.
    let wait = reset_at
        .map_or(SPENT_WAIT, |reset_at| {
            Duration::from_millis(u64::try_from(reset_at.0.saturating_sub(Timestamp::now().0)).unwrap_or(0))
        })
        .max(shared.poll_interval);
    shared.details.pause(connection, now + wait);
}

/// Whether `connection`'s details may be read at `now` beyond what the user opens: its quota
/// is not spent, nor under a tenth.
pub(crate) fn may_read(shared: &Shared, connection: &str, now: Instant) -> bool {
    let quota = shared
        .status
        .borrow()
        .connections
        .get(connection)
        .and_then(|status| status.quota);
    !shared.details.paused(connection, now) && !low(quota)
}

/// Whether `item`'s details are to come from the background reads at `now`: its connection's
/// reads run (its quota is neither spent nor low, they were not refused, it was reachable) and
/// reading it as it is now did not fail. A brief waits for them only then (#583).
pub(crate) fn coming(shared: &Shared, item: &Item, now: Instant) -> bool {
    may_read(shared, &item.connection, now) && !shared.details.refused(item)
}

/// Whether the quota left is the user's: under a tenth of it, background reads stop.
fn low(quota: Option<Quota>) -> bool {
    quota.is_some_and(|quota| quota.limit > 0 && quota.remaining.saturating_mul(10) < quota.limit)
}

/// One round of background reads, at `now`.
pub(crate) async fn round(shared: &Shared, now: Instant) {
    let _round = shared.details.round.lock().await;
    learn_logins(shared).await;
    let due = match due(shared, now).await {
        Ok(due) => due,
        Err(error) => {
            tracing::error!("cannot list the details to read: {error}");
            return;
        }
    };
    futures::future::join_all(
        due.into_iter()
            .map(|(connector, items)| read_connection(shared, connector, items, now)),
    )
    .await;
}

/// Whether `row` is one whose details the background reads: it needs the user, is not done, may
/// still be open ([`gargouille_model::ItemState::may_be_open`]), and `connector` reads its kind in
/// the background ([`Connector::reads_in_background`]). The one rule rounds schedule by and a
/// brief waits on ([`coming`]), so a brief never waits for a read no round makes (#630, #798).
pub(crate) fn in_background(connector: &dyn Connector, row: &inbox::InboxRow) -> bool {
    row.care == Care::NeedsMe
        && !row.done
        && row.item.state.may_be_open()
        && connector.reads_in_background(&row.item, Some(Care::NeedsMe))
}

/// The items to read, by connection, the newest first, [`MAX_PER_ROUND`] at most each.
async fn due(shared: &Shared, now: Instant) -> Result<Vec<(Arc<dyn Connector>, Vec<Item>)>> {
    let (entries, known) = inbox::event_entries(shared).await?;
    let mut open: Vec<inbox::InboxRow> = inbox::merge(entries, &known)
        .into_iter()
        .filter(|row| row.care == Care::NeedsMe && !row.done && row.item.state.may_be_open())
        .collect();
    shared
        .details
        .keep(&open.iter().map(|row| row.item.key.clone()).collect());
    open.sort_by_key(|row| std::cmp::Reverse(row.item.updated_at));
    let quotas: HashMap<String, Option<Quota>> = shared
        .status
        .borrow()
        .connections
        .iter()
        .map(|(id, status)| (id.clone(), status.quota))
        .collect();
    let mut by_connection: Vec<(String, Arc<dyn Connector>, Vec<Item>)> = Vec::new();
    for row in open {
        let item = &row.item;
        let at = if let Some(at) = by_connection.iter().position(|(id, ..)| *id == item.connection) {
            at
        } else {
            if shared.details.paused(&item.connection, now) || low(quotas.get(&item.connection).copied().flatten()) {
                continue;
            }
            let Ok(connector) = shared.connector(&item.connection) else {
                continue;
            };
            by_connection.push((item.connection.clone(), connector, Vec::new()));
            by_connection.len() - 1
        };
        let (_, connector, items) = &mut by_connection[at];
        if items.len() < MAX_PER_ROUND && in_background(connector.as_ref(), &row) && shared.details.due(item, now) {
            items.push(row.item);
        }
    }
    Ok(by_connection
        .into_iter()
        .filter(|(_, _, items)| !items.is_empty())
        .map(|(_, connector, items)| (connector, items))
        .collect())
}

/// Reads `items` of one connection one after another; stops when the source cannot answer.
async fn read_connection(shared: &Shared, connector: Arc<dyn Connector>, items: Vec<Item>, now: Instant) {
    for item in items {
        match read(shared, connector.as_ref(), &item).await {
            Ok(running) => shared.details.read(&item, now, running),
            Err(Error::Source(SourceError::RateLimited { reset_at })) => {
                tracing::info!(connection = item.connection, "quota spent: background details wait");
                pause_until_reset(shared, &item.connection, reset_at, now);
                return;
            }
            Err(Error::Source(SourceError::Unreachable(_))) => {
                tracing::info!(connection = item.connection, "unreachable: background details stop");
                shared.details.stop(&item.connection);
                return;
            }
            Err(Error::Source(SourceError::Unauthorized(_))) => {
                // Every other read would be refused too; the next round tries again.
                tracing::warn!(connection = item.connection, "token refused: background details stop");
                shared.details.stop(&item.connection);
                return;
            }
            Err(error) => {
                // Read again when it changes, or later and later; not on every round.
                tracing::warn!(connection = item.connection, "cannot read an item's details: {error}");
                shared.details.failed(&item, now, shared.poll_interval);
            }
        }
    }
}

/// The details reads in flight, by item: who asks for an item's details while they are read at
/// its version (or a newer one) joins that read and is told how it ended (#926). An item is read
/// once whoever asks: its tab opened, its panel shown, its watcher, the window coming forward, a
/// background round.
#[derive(Debug, Default)]
pub(crate) struct Reads {
    in_flight: Mutex<HashMap<ItemKey, InFlight>>,
    /// The next read's id: a read ends its own entry only, never a newer read's.
    next: std::sync::atomic::AtomicU64,
}

#[derive(Debug)]
struct InFlight {
    /// The item's version it reads at.
    version: Timestamp,
    id: u64,
    /// Tells who joined it how it ended.
    ended: tokio::sync::watch::Sender<Ending>,
}

/// Where a read in flight is, for who joined it.
#[derive(Debug, Clone)]
enum Ending {
    Reading,
    /// It read: whether the checks run, or what the source answered.
    Read(std::result::Result<bool, SourceError>),
    /// It failed other than at the source (the store), or was dropped: who joined reads.
    Failed,
}

/// What one asking for an item's details does.
enum Turn<'a> {
    /// Reads them; ends the read in flight when dropped.
    Lead(Leading<'a>),
    /// Joins the read in flight, at the item's version or a newer one.
    Join(tokio::sync::watch::Receiver<Ending>),
    /// Waits for the read in flight, at an older version, to end; then asks again.
    Wait(tokio::sync::watch::Receiver<Ending>),
}

/// The read in flight one leads, told to who joined it as it is dropped.
struct Leading<'a> {
    reads: &'a Reads,
    key: ItemKey,
    id: u64,
    ending: Ending,
}

impl Drop for Leading<'_> {
    fn drop(&mut self) {
        let mut in_flight = self.reads.in_flight.lock().unwrap_or_else(PoisonError::into_inner);
        if in_flight.get(&self.key).is_some_and(|read| read.id == self.id)
            && let Some(read) = in_flight.remove(&self.key)
        {
            read.ended
                .send_replace(std::mem::replace(&mut self.ending, Ending::Failed));
        }
    }
}

impl Reads {
    /// What one asking for `item`'s details at its version does now.
    fn turn(&self, item: &Item) -> Turn<'_> {
        let mut in_flight = self.in_flight.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(read) = in_flight.get(&item.key) {
            let ended = read.ended.subscribe();
            return if read.version >= item.updated_at {
                Turn::Join(ended)
            } else {
                Turn::Wait(ended)
            };
        }
        let id = self.next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let (ended, _) = tokio::sync::watch::channel(Ending::Reading);
        in_flight.insert(
            item.key.clone(),
            InFlight {
                version: item.updated_at,
                id,
                ended,
            },
        );
        Turn::Lead(Leading {
            reads: self,
            key: item.key.clone(),
            id,
            ending: Ending::Failed,
        })
    }

    /// How many wait for the read of `key`'s details in flight.
    #[cfg(test)]
    pub(crate) fn joining(&self, key: &ItemKey) -> usize {
        self.in_flight
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(key)
            .map_or(0, |read| read.ended.receiver_count())
    }
}

/// How the read `ended` ended, once it has; `None` when it failed other than at the source, or
/// was dropped.
async fn ended(mut ended: tokio::sync::watch::Receiver<Ending>) -> Option<std::result::Result<bool, SourceError>> {
    match ended.wait_for(|ending| !matches!(ending, Ending::Reading)).await {
        Ok(ending) => match &*ending {
            Ending::Read(read) => Some(read.clone()),
            Ending::Reading | Ending::Failed => None,
        },
        Err(_) => None,
    }
}

/// Reads `item`'s details with the stored validator and stores them when they changed, with the
/// item's version they were read at (the rules read its reviews for that version only); the
/// change is published. Says whether its checks, as stored now, still run. A read of them in
/// flight at the item's version is joined: its ending is this one's ([`Reads`]). In a
/// `details.read` span (at `debug`): the item's key, whether the source said they were
/// unchanged, how many sections it sent; it says how long the read took as it closes.
pub(crate) async fn read(shared: &Shared, connector: &dyn Connector, item: &Item) -> Result<bool> {
    loop {
        match shared.details_reads.turn(item) {
            Turn::Lead(mut leading) => {
                let read = read_traced(shared, connector, item).await;
                leading.ending = match &read {
                    Ok(running) => Ending::Read(Ok(*running)),
                    Err(Error::Source(error)) => Ending::Read(Err(error.clone())),
                    Err(_) => Ending::Failed,
                };
                return read;
            }
            Turn::Join(read) => {
                if let Some(read) = ended(read).await {
                    return read.map_err(Error::Source);
                }
            }
            Turn::Wait(read) => {
                ended(read).await;
            }
        }
    }
}

async fn read_traced(shared: &Shared, connector: &dyn Connector, item: &Item) -> Result<bool> {
    use tracing::Instrument as _;

    let span = tracing::debug_span!(
        "details.read",
        item = %item.key,
        unchanged = tracing::field::Empty,
        sections = tracing::field::Empty,
    );
    read_in(shared, connector, item).instrument(span).await
}

async fn read_in(shared: &Shared, connector: &dyn Connector, item: &Item) -> Result<bool> {
    let lookup = item.key.clone();
    let cached = shared.store(move |store| store.read(|r| r.details(&lookup))).await?;
    let (validator, cached) = cached.map_or((None, None), |cached| (cached.validator, Some(cached.sections)));
    let validator = validator.map(Validator);
    let fetched = connector.details(&item.key, validator.as_ref()).await?;
    let span = tracing::Span::current();
    match &fetched {
        Fetched::Fresh { value, .. } => {
            span.record("unchanged", false);
            span.record("sections", value.len());
        }
        Fetched::Unchanged => {
            span.record("unchanged", true);
        }
    }
    let said = match &fetched {
        Fetched::Fresh { value, .. } => value,
        Fetched::Unchanged => cached.as_deref().unwrap_or_default(),
    };
    let running = checks_running(said);
    // Its item first: the details are then stored at the version it has, not stale at once.
    let version = if stacks::moved(item, said) {
        items::read(shared, connector, &item.key, None)
            .await
            .unwrap_or_else(|error| {
                tracing::info!(item = %item.key, "cannot read a stack that moved again: {error}");
                None
            })
            .unwrap_or(item.updated_at)
    } else {
        item.updated_at
    };
    let (key, now) = (item.key.clone(), Timestamp::now());
    let ((), commit) = shared
        .store(move |store| {
            store.write(|w| match fetched {
                Fetched::Fresh { value, validator } => {
                    w.put_details(&key, &value, validator.as_ref().map(|v| v.0.as_str()), version, now)
                }
                Fetched::Unchanged => w.details_confirmed(&key, version, now),
            })
        })
        .await?;
    shared.publish(commit);
    Ok(running)
}

/// Whether some of `sections`' checks have not ended.
fn checks_running(sections: &[gargouille_model::Section]) -> bool {
    sections.iter().any(|section| {
        matches!(section, gargouille_model::Section::Checks(checks)
            if checks.iter().any(|check| check.status != gargouille_model::CheckStatus::Completed))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(version: i64) -> Item {
        Item {
            key: ItemKey::change("fake", "example.com", "acme/widget", 1),
            connection: "fake".into(),
            item_type: gargouille_model::ItemType::PullRequest,
            title: "Change".into(),
            state: gargouille_model::ItemState::Open,
            url: "https://example.com/acme/widget/pull/1".into(),
            author: None,
            author_is_bot: false,
            created_at: None,
            updated_at: Timestamp(version),
            labels: Vec::new(),
            stack: None,
            ext: None,
            author_avatar: None,
        }
    }

    /// With the app's minute between polls, a read that keeps failing waits 1, 2, 4, 8, 16, then
    /// 30 minutes between tries, as a feed does (`sync::backoff`), not a minute each time.
    #[test]
    fn a_read_that_keeps_failing_waits_longer_each_time() {
        let schedule = Schedule::default();
        let poll = Duration::from_mins(1);
        let item = item(100);
        let mut at = Instant::now();
        let mut waits = Vec::new();
        for _ in 0..7 {
            schedule.failed(&item, at, poll);
            let wait = (1..=60)
                .map(Duration::from_mins)
                .find(|wait| schedule.due(&item, at + *wait))
                .expect("tried again within the hour");
            waits.push(wait.as_secs() / 60);
            at += wait;
        }
        assert_eq!(waits, [1, 2, 4, 8, 16, 30, 30]);
        // Changed: read at once.
        assert!(schedule.due(&super::tests::item(200), at));
    }
}
