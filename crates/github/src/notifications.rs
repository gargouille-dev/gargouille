//! The notifications feed: `GET /notifications`, read and unread, over the last days, then each
//! changed thread's pull request or issue. The listing is stored first; the subjects update it in
//! batches.

use futures::StreamExt as _;
use gargouille_model::{FeedEntry, Item, ItemKey, ItemState, ItemType, Label, Reason, Timestamp};
use gargouille_source::http::{Request, Response};
use gargouille_source::{Error, FeedConfig, FeedState, Poll, PollReport, Quota, Result};

use crate::{GitHubConnector, KIND, api};

/// The feed's kind id.
pub(crate) const FEED: &str = "notifications";

/// How far back the feed reads, unless the feed sets `days`.
const DEFAULT_DAYS: u64 = 14;
const PER_PAGE: &str = "50";
/// At most 1 000 notifications.
const MAX_PAGES: usize = 20;
/// Pull requests and issues read at once.
const CONCURRENCY: usize = 8;
/// Pull requests and issues read between two reports to the engine.
const BATCH: usize = 50;
const DAY_MS: i64 = 86_400_000;

pub(crate) async fn poll(
    connector: &GitHubConnector,
    feed: &FeedConfig,
    state: &FeedState,
    report: &dyn PollReport,
) -> Result<Poll> {
    let days = feed
        .options
        .get("days")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(DEFAULT_DAYS);
    // Midnight UTC: the URL stays the same all day, so the ETag can match.
    let now = Timestamp::now().0;
    let since = Timestamp(
        now - now.rem_euclid(DAY_MS) - i64::try_from(days).unwrap_or(i64::MAX / DAY_MS).saturating_mul(DAY_MS),
    );
    let first = connector
        .read
        .send(
            Request::get("/notifications")
                .query("all", "true")
                .query("per_page", PER_PAGE)
                .query("since", since.to_rfc3339())
                .etag(state.etag.clone()),
        )
        .await?;
    let next_poll_after = first.poll_interval();
    let mut quota = first.quota();
    if first.not_modified() {
        return Ok(Poll {
            entries: Vec::new(),
            unchanged: true,
            complete: true,
            state: FeedState {
                etag: first.etag().map(str::to_owned).or_else(|| state.etag.clone()),
                ..state.clone()
            },
            next_poll_after,
            quota,
        });
    }
    let etag = first.etag().map(str::to_owned);

    let mut notifications: Vec<api::Notification> = first.json()?;
    let mut next = first.next_page();
    let mut pages = 1;
    while let Some(url) = next.take() {
        if pages == MAX_PAGES {
            tracing::warn!(
                connection = connector.connection,
                "more than {MAX_PAGES} pages of notifications; the oldest are left out"
            );
            break;
        }
        let page = connector.read.send(Request::get(url)).await?;
        quota = page.quota().or(quota);
        notifications.extend(page.json::<Vec<api::Notification>>()?);
        next = page.next_page();
        pages += 1;
    }

    // Every notification is stored at once with what it says itself (title, repository, reason),
    // without replacing a stored item: the rows show while the subjects are read.
    let mut entries = Vec::with_capacity(notifications.len());
    let mut to_read = Vec::new();
    for notification in notifications {
        let Some(entry) = listed(connector, &notification) else {
            tracing::debug!(
                kind = notification.subject.kind,
                "notification subject not supported yet; left out"
            );
            continue;
        };
        let notified_at = Timestamp::parse(&notification.updated_at);
        let current =
            notified_at.is_some_and(|at| state.known.get(&entry.item.key).is_some_and(|stored| *stored >= at));
        if !current && notification.subject.url.is_some() {
            to_read.push((entries.len(), notification));
        }
        entries.push(entry);
    }
    report.entries(entries.clone(), true).await;

    let failed = read_subjects(connector, &mut entries, to_read, report, &mut quota).await?;
    Ok(Poll {
        entries,
        unchanged: false,
        complete: true,
        // A subject left unread is read next round: no conditional request then.
        state: FeedState {
            etag: if failed == 0 { etag } else { None },
            ..state.clone()
        },
        next_poll_after,
        quota,
    })
}

/// Reads the subject of each notification in `to_read` (with its entry's index), in batches; each
/// batch updates its entries and is reported as it completes. A subject that cannot be read stays
/// as its notification says; how many could not. The quota spent or the network gone stops the
/// reads: the error.
async fn read_subjects(
    connector: &GitHubConnector,
    entries: &mut [FeedEntry],
    to_read: Vec<(usize, api::Notification)>,
    report: &dyn PollReport,
    quota: &mut Option<Quota>,
) -> Result<u32> {
    let total = u32::try_from(to_read.len()).unwrap_or(u32::MAX);
    let (mut done, mut failed) = (0u32, 0u32);
    let mut first_failure = None;
    if total > 0 {
        report.progress(0, total);
    }
    let mut to_read = to_read.into_iter();
    loop {
        let batch: Vec<_> = to_read.by_ref().take(BATCH).collect();
        if batch.is_empty() {
            break;
        }
        let mut reads = futures::stream::iter(batch)
            .map(|(index, notification)| async move {
                let url = notification.subject.url.as_deref().unwrap_or_default();
                let read = read_subject(connector, url).await;
                (index, notification, read)
            })
            .buffered(CONCURRENCY);
        let mut updated = Vec::new();
        let mut stopped = None;
        while let Some((index, notification, read)) = reads.next().await {
            if matches!(read, Err(Error::RateLimited { .. } | Error::Unreachable(_))) {
                // The quota is spent, or the network gone: no more reads this round (each would
                // wait for its timeout); what is stored stays, and the poll fails so that the
                // engine backs off and says why.
                stopped = read.err();
                break;
            }
            done += 1;
            match read {
                Ok((subject, response)) => {
                    *quota = response.quota().or(*quota);
                    let entry = &mut entries[index];
                    entry.item = item(
                        connector,
                        entry.item.key.clone(),
                        entry.item.item_type,
                        &notification,
                        Some(&subject),
                    );
                    entry.keep_stored_item = false;
                    updated.push(entry.clone());
                }
                // Gone, or no longer visible to the token: stays as the notification says.
                Err(Error::NotFound) => {}
                // Stays as the notification says; read again next round. A subject the token may
                // not see (a SAML-protected organisation) is one subject: the others are read.
                Err(error) => {
                    failed += 1;
                    first_failure.get_or_insert(error);
                }
            }
        }
        drop(reads);
        if !updated.is_empty() {
            report.entries(updated, false).await;
        }
        report.progress(done, total);
        if let Some(error) = stopped {
            return Err(error);
        }
    }
    if let Some(error) = first_failure {
        tracing::warn!(
            connection = connector.connection,
            failed,
            of = total,
            "cannot read some notifications' subjects; listed as the notifications say: {error}"
        );
    }
    Ok(failed)
}

/// The entry of a notification as listed, before its subject is read: what the notification says,
/// standing in only when nothing is stored. `None` for a subject not supported yet.
fn listed(connector: &GitHubConnector, notification: &api::Notification) -> Option<FeedEntry> {
    let (item_type, key) = key(connector, notification)?;
    Some(FeedEntry {
        item: item(connector, key, item_type, notification, None),
        thread: Some(notification.id.clone()),
        reason: Some(reason(&notification.reason)),
        unread: notification.unread,
        position: None,
        board_status: None,
        board_color: None,
        keep_stored_item: true,
    })
}

async fn read_subject(connector: &GitHubConnector, url: &str) -> Result<(api::Issue, Response)> {
    let response = connector.read.send(Request::get(url)).await?;
    Ok((response.json()?, response))
}

fn key(connector: &GitHubConnector, notification: &api::Notification) -> Option<(ItemType, ItemKey)> {
    let number = notification.subject.url.as_deref()?.rsplit('/').next()?.parse().ok()?;
    let path = &notification.repository.full_name;
    match notification.subject.kind.as_str() {
        "PullRequest" => Some((
            ItemType::PullRequest,
            ItemKey::change(KIND, &connector.host, path, number),
        )),
        "Issue" => Some((ItemType::Issue, ItemKey::issue(KIND, &connector.host, path, number))),
        _ => None,
    }
}

/// The item of a notification, from its subject when it was read.
fn item(
    connector: &GitHubConnector,
    key: ItemKey,
    item_type: ItemType,
    notification: &api::Notification,
    subject: Option<&api::Issue>,
) -> Item {
    let notified_at = Timestamp::parse(&notification.updated_at).unwrap_or(Timestamp(0));
    let Some(subject) = subject else {
        let segment = if item_type == ItemType::PullRequest {
            "pull"
        } else {
            "issues"
        };
        let number = match key.item() {
            gargouille_model::ItemRef::Change(number) | gargouille_model::ItemRef::Issue(number) => *number,
            gargouille_model::ItemRef::Ticket(_) | gargouille_model::ItemRef::Stack(_) => 0,
        };
        return Item {
            url: format!("{}/{segment}/{number}", notification.repository.html_url),
            key,
            connection: connector.connection.clone(),
            item_type,
            title: notification.subject.title.clone(),
            state: ItemState::Unknown,
            author: None,
            author_is_bot: false,
            created_at: None,
            updated_at: notified_at,
            labels: Vec::new(),
            stack: None,
            ext: None,
            author_avatar: None,
        };
    };
    subject_item(connector, key, item_type, subject, notified_at)
}

/// The item of `subject`, read from its own endpoint; its update time is never before
/// `notified_at`.
pub(crate) fn subject_item(
    connector: &GitHubConnector,
    key: ItemKey,
    item_type: ItemType,
    subject: &api::Issue,
    notified_at: Timestamp,
) -> Item {
    let state = if subject.merged_at.is_some() {
        ItemState::Merged
    } else if subject.state == "closed" {
        closed(item_type, subject.state_reason.as_deref())
    } else if subject.draft {
        ItemState::Draft
    } else {
        ItemState::Open
    };
    Item {
        key,
        connection: connector.connection.clone(),
        item_type,
        title: subject.title.clone(),
        state,
        url: subject.html_url.clone(),
        author: subject.user.as_ref().map(|user| user.login.clone()),
        author_is_bot: subject.user.as_ref().is_some_and(api::User::is_bot),
        author_avatar: subject.user.as_ref().and_then(|user| user.avatar_url.clone()),
        created_at: subject.created_at.as_deref().and_then(Timestamp::parse),
        // The later of the two: a new comment moves the notification, an edit the subject.
        updated_at: Timestamp::parse(&subject.updated_at).map_or(notified_at, |at| at.max(notified_at)),
        labels: subject
            .labels
            .iter()
            .map(|label| Label {
                name: label.name.clone(),
                color: label.color.clone(),
            })
            .collect(),
        stack: None,
        ext: None,
    }
}

/// The state of a closed item: a pull request here was not merged; an issue is done, unless
/// `reason` says it was closed without being done. The REST API writes the reason in lower case,
/// GraphQL in upper case. An issue without one, closed before GitHub kept it, is done, as GitHub
/// draws it.
pub(crate) fn closed(item_type: ItemType, reason: Option<&str>) -> ItemState {
    let not_done = reason
        .is_some_and(|reason| reason.eq_ignore_ascii_case("not_planned") || reason.eq_ignore_ascii_case("duplicate"));
    if item_type == ItemType::Issue && !not_done {
        ItemState::Done
    } else {
        ItemState::Closed
    }
}

/// GitHub's notification reasons.
pub(crate) fn reason(reason: &str) -> Reason {
    match reason {
        "review_requested" => Reason::ReviewRequested,
        "mention" => Reason::Mention,
        "team_mention" => Reason::TeamMention,
        "assign" => Reason::Assigned,
        "author" => Reason::Author,
        "comment" => Reason::Comment,
        "state_change" => Reason::StateChange,
        "ci_activity" => Reason::CiFailed,
        "security_alert" => Reason::SecurityAlert,
        "approval_requested" => Reason::ApprovalRequired,
        "subscribed" | "manual" => Reason::Subscribed,
        _ => Reason::Other,
    }
}
