use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use futures::future::BoxFuture;
use gargouille_model::{FeedEntry, Timestamp};
use gargouille_source::{Error as SourceError, FeedConfig, FeedState, Poll, PollReport, Quota};
use gargouille_store::{FeedCursor, StillFailing, Tier};

use crate::connections::{Feed, Snapshot, failing};
use crate::{Notification, Shared, briefs, details, inbox};

/// The longest wait after repeated failures.
const MAX_BACKOFF: Duration = Duration::from_mins(30);

/// Starts reading every feed, each in its own task ([`run_feed`]), once: later calls do nothing.
pub(crate) fn in_background(shared: &Arc<Shared>) {
    if shared.background.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    shared.connections.read_feeds();
    tokio::spawn(run_details(Arc::clone(shared)));
    tokio::spawn(briefs::in_background(Arc::clone(shared)));
}

/// Reads the details of what needs the user after each feed read, and at least every poll
/// interval: what is read again without changing (checks still running, a read that failed) and
/// the logins not known yet come due on their own.
async fn run_details(shared: Arc<Shared>) {
    loop {
        tokio::select! {
            () = shared.details_wake.notified() => {}
            () = tokio::time::sleep(shared.poll_interval) => {}
        }
        details::round(&shared, Instant::now()).await;
        // Briefed in their own task: a model's answer never holds the next round of details.
        briefs::inbox_changed(&shared);
    }
}

/// Reads every feed once, all at the same time.
pub(crate) async fn once(shared: &Arc<Shared>) {
    let now = shared.connections.now();
    futures::future::join_all(now.feeds().map(|feed| {
        feed.run(async {
            if let Some(connector) = connector(shared, feed) {
                poll_once(shared, connector.as_ref(), feed, &mut 0).await;
            }
        })
    }))
    .await;
    details::round(shared, Instant::now()).await;
    briefs::round(shared).await;
}

fn connector(shared: &Shared, feed: &Feed) -> Option<Arc<dyn gargouille_source::Connector>> {
    match feed.connection.connector() {
        Ok(connector) => Some(connector),
        Err(error) => {
            shared.status.send_modify(|status| {
                status.feeds.entry(feed.config.id.clone()).or_default().error = Some(error.to_string());
            });
            None
        }
    }
}

/// Polls `feed`, its connection tried, until it ends: store what it returns, tell the frontends,
/// wait, again.
pub(crate) async fn run_feed(shared: &Shared, feed: &Feed) {
    let Some(connector) = connector(shared, feed) else {
        return;
    };
    let mut failures = 0u32;
    let mut wake = shared.wake.subscribe();
    wake.mark_unchanged();
    // Started again (Gargouille, or its connection), it is not read before its next read is due; a
    // sync asked for reads it at once.
    if let Some(wait) = not_due(shared, &feed.config).await {
        tokio::select! {
            () = tokio::time::sleep(wait) => {}
            _ = wake.changed() => {}
        }
    }
    loop {
        // What arrives from now on wakes the next wait; an earlier request is served by this poll.
        wake.mark_unchanged();
        let wait = poll_once(shared, connector.as_ref(), feed, &mut failures).await;
        tokio::select! {
            () = tokio::time::sleep(wait) => {}
            _ = wake.changed() => {}
        }
    }
}

/// How long until `feed`'s next read is due, as its last read left it stored; `None` when it is
/// due now, was never read, or its last read failed: what it failed on may be what changed (a token
/// corrected). The status says when.
async fn not_due(shared: &Shared, feed: &FeedConfig) -> Option<Duration> {
    let id = feed.id.clone();
    let last = shared
        .store(move |store| store.read(|r| r.feed_cursor(&id)))
        .await
        .ok()
        .flatten()
        .filter(|last| last.last_error.is_none())?;
    let next = last.next_poll_at?;
    let wait = Duration::from_millis(u64::try_from(next.0.checked_sub(Timestamp::now().0)?).ok()?);
    if wait.is_zero() {
        return None;
    }
    shared.status.send_modify(|status| {
        let entry = status.feeds.entry(feed.id.clone()).or_default();
        entry.name = feed.name.clone().unwrap_or_else(|| feed.id.clone());
        entry.next_poll_at = Some(next);
    });
    Some(wait)
}

/// Reads `feed` once and stores the outcome; returns how long to wait before the next read.
/// In a `sync.feed` span (at `debug`): the entries listed, whether they were unchanged, the items
/// changed in the store and the quota left; its requests are counted under it
/// (`gargouille::diagnostics`), and it says how long the round took as it closes.
pub(crate) async fn poll_once(
    shared: &Shared,
    connector: &dyn gargouille_source::Connector,
    feed: &Feed,
    failures: &mut u32,
) -> Duration {
    use tracing::Instrument as _;

    let span = tracing::debug_span!(
        "sync.feed",
        feed = feed.config.id.as_str(),
        connection = feed.config.connection.as_str(),
        entries = tracing::field::Empty,
        unchanged = tracing::field::Empty,
        changed = tracing::field::Empty,
        remaining = tracing::field::Empty,
    );
    poll_once_in(shared, connector, feed, failures).instrument(span).await
}

async fn poll_once_in(
    shared: &Shared,
    connector: &dyn gargouille_source::Connector,
    feed: &Feed,
    failures: &mut u32,
) -> Duration {
    let started = Instant::now();
    shared.status.send_modify(|status| {
        let entry = status.feeds.entry(feed.config.id.clone()).or_default();
        entry.name = feed.config.name.clone().unwrap_or_else(|| feed.config.id.clone());
        entry.syncing = true;
        entry.progress = None;
    });
    let id = feed.config.id.clone();
    let (previous, known) = shared
        .store(move |store| {
            Ok((
                store.read(|r| r.feed_cursor(&id))?,
                store.read(|r| r.feed_versions(&id))?,
            ))
        })
        .await
        .map_or_else(
            |_| Default::default(),
            |(cursor, known)| (cursor.unwrap_or_default(), known),
        );
    let state = FeedState {
        cursor: previous.cursor.clone(),
        etag: previous.etag.clone(),
        last_poll_at: previous.last_poll_at,
        known,
    };
    let now = Timestamp::now();
    let report = Report {
        shared,
        feed,
        stored: AtomicBool::new(false),
        changed: AtomicUsize::new(0),
        progress: Mutex::new(None),
    };
    let outcome = connector.poll(&feed.config, &state, &report).await;
    let elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let (read, of) = report
        .progress
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .unwrap_or_default();
    let (wait, stored) = match outcome {
        Ok(poll) => {
            *failures = 0;
            tracing::info!(
                feed = feed.config.id,
                entries = poll.entries.len(),
                unchanged = poll.unchanged,
                read,
                of,
                elapsed_ms,
                "feed read"
            );
            // A connection's default view is read politely: not sooner than every ten minutes.
            let interval = if shared.connections.now().default_view(&feed.config).is_some() {
                shared.poll_interval.max(DEFAULT_VIEWS_EVERY)
            } else {
                shared.poll_interval
            };
            let wait = pace(interval, poll.next_poll_after, poll.quota);
            let span = tracing::Span::current();
            span.record("entries", poll.entries.len());
            span.record("unchanged", poll.unchanged);
            if let Some(quota) = poll.quota {
                span.record("remaining", quota.remaining);
            }
            match store_poll(shared, feed, &previous, poll, now, wait).await {
                Ok(changed) => {
                    report.changed.fetch_add(changed, Ordering::Relaxed);
                }
                Err(error) => tracing::error!(feed = feed.config.id, "cannot store a poll: {error}"),
            }
            span.record("changed", report.changed.load(Ordering::Relaxed));
            (wait, true)
        }
        Err(error) => {
            *failures = failures.saturating_add(1);
            tracing::info!(feed = feed.config.id, read, of, elapsed_ms, "feed read stopped");
            let wait = backoff(shared.poll_interval, *failures, &error);
            record_failure(shared, feed, previous, &error, now, wait).await;
            // What it reported before failing is stored: it is told about and read on too.
            (wait, report.stored.load(Ordering::Relaxed))
        }
    };
    // The read ended: what it listed before reading its items is no longer being read
    // (`briefs::being_read`), so its details and briefs come next, whether it ended well or not.
    shared.status.send_modify(|status| {
        let entry = status.feeds.entry(feed.config.id.clone()).or_default();
        entry.syncing = false;
        entry.progress = None;
        entry.polls += 1;
        entry.next_poll_at = Some(later(now, wait));
    });
    if stored {
        notify_new(shared, feed.held()).await;
        shared.details_wake.notify_one();
    }
    wait
}

/// Where a poll of `feed` reports as it goes: its entries stored at once, its progress in the
/// status.
struct Report<'a> {
    shared: &'a Shared,
    feed: &'a Feed,
    /// Some entries were stored.
    stored: AtomicBool,
    /// How many items the entries stored changed.
    changed: AtomicUsize,
    /// The last progress told, for the log.
    progress: Mutex<Option<(u32, u32)>>,
}

impl PollReport for Report<'_> {
    fn entries(&self, entries: Vec<FeedEntry>, complete: bool) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            // Nothing to add: no write. (An empty complete part still empties the feed.)
            if entries.is_empty() && !complete {
                return;
            }
            let (feed_id, connection) = (self.feed.config.id.clone(), self.feed.config.connection.clone());
            let stored = self
                .shared
                .commit(self.feed.held(), move |w| {
                    w.put_feed(&feed_id, &connection, &entries, complete)
                })
                .await;
            match stored {
                Ok(((), commit)) => {
                    self.stored.store(true, Ordering::Relaxed);
                    self.changed.fetch_add(items_changed(&commit), Ordering::Relaxed);
                }
                Err(error) => tracing::error!(feed = self.feed.config.id, "cannot store a poll's entries: {error}"),
            }
        })
    }

    fn progress(&self, done: u32, total: u32) {
        *self.progress.lock().unwrap_or_else(PoisonError::into_inner) = Some((done, total));
        self.shared.status.send_modify(|status| {
            status.feeds.entry(self.feed.config.id.clone()).or_default().progress = Some((done, total));
        });
    }
}

async fn store_poll(
    shared: &Shared,
    feed: &Feed,
    previous: &FeedCursor,
    poll: Poll,
    now: Timestamp,
    wait: Duration,
) -> crate::Result<usize> {
    let cursor = FeedCursor {
        cursor: poll.state.cursor.clone(),
        // An incomplete read keeps the previous ETag: the next poll then reads everything again.
        etag: if poll.complete {
            poll.state.etag.clone()
        } else {
            previous.etag.clone()
        },
        next_poll_at: Some(later(now, wait)),
        last_poll_at: Some(now),
        last_error: None,
    };
    let (feed_id, connection) = (feed.config.id.clone(), feed.config.connection.clone());
    let quota = poll.quota;
    // Another feed of the connection may still fail: what it says stays (#57). Nothing else
    // changes the connection's state until this is stored and told.
    let _connection = feed.connection.state.lock().await;
    let still = still_failing(&shared.status.borrow(), &shared.connections.now(), &feed.config);
    #[cfg(test)]
    hold(shared).await;
    let ((), commit) = shared
        .commit(feed.held(), move |w| {
            if !poll.unchanged {
                w.put_feed(&feed_id, &connection, &poll.entries, poll.complete)?;
            }
            w.put_feed_cursor(&feed_id, &connection, &cursor)?;
            let still = still.as_ref().map(|(error, offline_since)| StillFailing {
                error,
                offline_since: *offline_since,
            });
            w.connection_reached(&connection, quota, still)
        })
        .await?;
    shared.status.send_modify(|status| {
        let feed_status = status.feeds.entry(feed.config.id.clone()).or_default();
        feed_status.last_poll_at = Some(now);
        feed_status.error = None;
        feed_status.offline_since = None;
        let (error, offline_since) = still_failing(status, &shared.connections.now(), &feed.config).unzip();
        let connection_status = status.connections.entry(feed.config.connection.clone()).or_default();
        connection_status.error = error;
        connection_status.offline_since = offline_since.flatten();
        if quota.is_some() {
            connection_status.quota = quota;
        }
    });
    Ok(items_changed(&commit))
}

/// How many items `commit` changed.
fn items_changed(commit: &gargouille_store::Commit) -> usize {
    commit
        .changes
        .iter()
        .filter(|change| change.entity == gargouille_store::Entity::Item)
        .count()
}

/// Tests only: what stops a feed read fine before it stores ([`Shared`]'s `hold_store_poll`):
/// told once it is there, then waiting to be let go on.
#[cfg(test)]
pub(crate) type Hold = (
    futures::channel::oneshot::Sender<()>,
    futures::channel::oneshot::Receiver<()>,
);

#[cfg(test)]
async fn hold(shared: &Shared) {
    let held = shared
        .hold_store_poll
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take();
    if let Some((there, go_on)) = held {
        let _ = there.send(());
        let _ = go_on.await;
    }
}

/// What the other feeds of `feed`'s connection still fail on, if one does: one's error, and since
/// when one cannot reach the connection (the earliest), if one cannot.
fn still_failing(status: &crate::Status, now: &Snapshot, feed: &FeedConfig) -> Option<(String, Option<Timestamp>)> {
    let others = now.config.feeds.iter();
    failing(
        status,
        others.filter(|other| other.connection == feed.connection && other.id != feed.id),
    )
}

async fn record_failure(
    shared: &Shared,
    feed: &Feed,
    previous: FeedCursor,
    error: &SourceError,
    now: Timestamp,
    wait: Duration,
) {
    tracing::warn!(feed = feed.config.id, "poll failed: {error}");
    let message = error.to_string();
    let offline = matches!(error, SourceError::Unreachable(_));
    let cursor = FeedCursor {
        last_error: Some(message.clone()),
        next_poll_at: Some(later(now, wait)),
        ..previous
    };
    // Nothing else changes the connection's state until this is stored and told (#57).
    let _connection = feed.connection.state.lock().await;
    // Offline since its first failure to reach it, while it cannot; the connection, while one of
    // its feeds cannot.
    let (feed_offline, offline_since) = {
        let status = shared.status.borrow();
        let feed_offline = offline.then(|| {
            status
                .feeds
                .get(&feed.config.id)
                .and_then(|feed| feed.offline_since)
                .unwrap_or(now)
        });
        let others = still_failing(&status, &shared.connections.now(), &feed.config).and_then(|(_, since)| since);
        (feed_offline, feed_offline.into_iter().chain(others).min())
    };
    let (feed_id, connection, stored_error) = (feed.config.id.clone(), feed.config.connection.clone(), message.clone());
    let stored = shared
        .commit(feed.held(), move |w| {
            w.put_feed_cursor(&feed_id, &connection, &cursor)?;
            w.connection_failed(&connection, &stored_error, offline_since)
        })
        .await;
    if let Err(error) = stored {
        tracing::error!(feed = feed.config.id, "cannot store a failed poll: {error}");
    }
    shared.status.send_modify(|status| {
        let feed_status = status.feeds.entry(feed.config.id.clone()).or_default();
        feed_status.error = Some(message.clone());
        feed_status.offline_since = feed_offline;
        let connection_status = status.connections.entry(feed.config.connection.clone()).or_default();
        connection_status.error = Some(message);
        connection_status.offline_since = offline_since;
    });
}

/// How often a connection's default view (#420) is read, at most: what it lists changes
/// slowly, and nobody asked for it.
pub(crate) const DEFAULT_VIEWS_EVERY: Duration = Duration::from_mins(10);

/// Tells the user once about each new item of the inbox's Needs you (an event feed's, updated
/// after the engine started), once it is placed there as it is now: by its brief when briefs are
/// on (#583), by the rules otherwise. `held` is let go of once they are told, or nothing is to be:
/// both are done where it is recorded, so that a caller dropped meanwhile leaves none recorded and
/// not told.
pub(crate) async fn notify_new(shared: &Shared, held: impl Send + 'static) {
    let started_at = shared.started_at;
    let now = shared.connections.now();
    let logins = now.logins();
    let events = now.event_feeds();
    let sorting = briefs::Sorting::read(shared, &now).await;
    let notifications = shared.notifications.clone();
    let told = shared
        .store(move |store| {
            // Until this ends, whatever ends it.
            let _held = held;
            let (entries, known) = inbox::Known::read(store, logins)?;
            let placed: Vec<gargouille_model::Item> = inbox::merge(inbox::events_only(entries, &events), &known)
                .into_iter()
                .filter(|row| {
                    row.item.updated_at >= started_at && sorting.needs_you(row) && sorting.placed(row, &known)
                })
                .map(|row| row.item)
                .collect();
            if placed.is_empty() {
                return Ok(());
            }
            // Checked and recorded in one transaction: two feeds finishing together tell once.
            let (fresh, _) = store.write(|w| {
                let now = Timestamp::now();
                let mut fresh = Vec::new();
                for item in placed {
                    if w.record_notified(&item.key, item.updated_at, Tier::Interrupt, now)? {
                        fresh.push(item);
                    }
                }
                Ok(fresh)
            })?;
            for item in fresh {
                let _ = notifications.send(Notification {
                    key: item.key,
                    title: item.title,
                    url: item.url,
                });
            }
            Ok(())
        })
        .await;
    if let Err(error) = told {
        tracing::error!("cannot compute notifications: {error}");
    }
}

/// How long to wait before the next poll: the configured interval, or longer when the source asks
/// for it; four times longer when the quota runs low.
pub(crate) fn pace(interval: Duration, server: Option<Duration>, quota: Option<Quota>) -> Duration {
    let base = server.map_or(interval, |server| server.max(interval));
    let low = quota.is_some_and(|quota| quota.limit > 0 && quota.remaining.saturating_mul(4) < quota.limit);
    if low { base.saturating_mul(4) } else { base }
}

/// How long to wait after `failures` failures in a row: until the quota resets when it is spent,
/// otherwise doubling up to [`MAX_BACKOFF`].
pub(crate) fn backoff(interval: Duration, failures: u32, error: &SourceError) -> Duration {
    if let SourceError::RateLimited {
        reset_at: Some(reset_at),
    } = error
    {
        let until_reset = u64::try_from(reset_at.0.saturating_sub(Timestamp::now().0)).unwrap_or(0);
        return Duration::from_millis(until_reset).max(interval);
    }
    doubling(interval, failures)
}

/// How long to wait after `failures` failures in a row that say nothing of when to try again: the
/// interval, doubling with each failure, up to [`MAX_BACKOFF`].
pub(crate) fn doubling(interval: Duration, failures: u32) -> Duration {
    let factor = 2u32.saturating_pow(failures.saturating_sub(1).min(16));
    interval.saturating_mul(factor).min(MAX_BACKOFF)
}

fn later(now: Timestamp, wait: Duration) -> Timestamp {
    Timestamp(
        now.0
            .saturating_add(i64::try_from(wait.as_millis()).unwrap_or(i64::MAX)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINUTE: Duration = Duration::from_secs(60);

    #[test]
    fn the_server_may_ask_for_longer_never_shorter() {
        assert_eq!(
            pace(MINUTE, Some(Duration::from_secs(120)), None),
            Duration::from_secs(120)
        );
        assert_eq!(pace(MINUTE, Some(Duration::from_secs(10)), None), MINUTE);
    }

    #[test]
    fn a_low_quota_slows_polling_down() {
        let quota = |remaining| {
            Some(Quota {
                remaining,
                limit: 5000,
                reset_at: None,
            })
        };
        assert_eq!(pace(MINUTE, None, quota(4000)), MINUTE);
        assert_eq!(pace(MINUTE, None, quota(1000)), MINUTE * 4);
    }

    #[test]
    fn failures_back_off_up_to_a_ceiling() {
        let offline = SourceError::Unreachable("vpn".into());
        assert_eq!(backoff(MINUTE, 1, &offline), MINUTE);
        assert_eq!(backoff(MINUTE, 3, &offline), MINUTE * 4);
        assert_eq!(backoff(MINUTE, 30, &offline), MAX_BACKOFF);
    }
}
