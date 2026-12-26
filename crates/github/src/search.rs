//! The issue search feed: `GET /search/issues` with the feed's query (`is:open assignee:@me`),
//! the most recently updated first.
//!
//! GitHub's search has a quota of its own, small (30 requests a minute with a token), so the
//! feed is paced: it asks to be polled at most every [`EVERY`], reads at most [`MAX_PAGES`]
//! pages, and stops paging when that quota is spent (what was read is kept, the rest is read
//! next time). Its first page is asked conditionally: unchanged, it costs nothing more. Each page
//! is reported as it is read. A search GitHub cut short (`incomplete_results`, a timeout on its
//! side) is not the whole feed: what it did not list stays stored, and it is read in full next time.

use std::time::Duration;

use gargouille_model::{FeedEntry, Item, ItemKey, ItemState, ItemType, Label, Reason, Timestamp};
use gargouille_source::http::{Request, Response};
use gargouille_source::{Error, FeedConfig, FeedState, Poll, PollReport, Result};
use serde::Deserialize;

use crate::{GitHubConnector, KIND, api, notifications};

/// The feed's kind id.
pub(crate) const FEED: &str = "issue_search";

/// The feed's option: the search query.
pub(crate) const QUERY: &str = "search";

/// The search's own quota is small: a feed is read at most this often.
pub(crate) const EVERY: Duration = Duration::from_secs(120);
const PER_PAGE: &str = "100";
/// At most 500 results (GitHub gives 1 000 at most).
const MAX_PAGES: u32 = 5;

#[derive(Debug, Deserialize)]
struct Found {
    total_count: u64,
    /// GitHub timed out searching: the hits are only part of what matches.
    #[serde(default)]
    incomplete_results: bool,
    #[serde(default)]
    items: Vec<Hit>,
}

/// An issue or a pull request, as the search lists it.
#[derive(Debug, Deserialize)]
struct Hit {
    number: u64,
    title: String,
    state: String,
    /// Why an issue was closed.
    state_reason: Option<String>,
    html_url: String,
    /// `https://api.github.com/repos/<owner>/<repo>`.
    repository_url: String,
    user: Option<api::User>,
    created_at: Option<String>,
    updated_at: String,
    #[serde(default, deserialize_with = "api::null_as_default")]
    labels: Vec<api::Label>,
    #[serde(default, deserialize_with = "api::null_as_default")]
    assignees: Vec<api::User>,
    #[serde(default)]
    draft: Option<bool>,
    /// Set for a pull request.
    pull_request: Option<PullMarker>,
}

#[derive(Debug, Deserialize)]
struct PullMarker {
    merged_at: Option<String>,
}

/// The query GitHub is asked: the feed's, an issue search unless it says otherwise (GitHub asks
/// every issue search to say which of issues and pull requests it is for).
pub(crate) fn query(said: &str) -> String {
    let said = said.trim();
    if says_which(said) {
        said.to_owned()
    } else {
        format!("is:issue {said}")
    }
}

/// Whether a search says which of issues and pull requests it is for.
fn says_which(said: &str) -> bool {
    said.split_whitespace().any(|word| {
        // `-is:pr`, `(is:issue OR is:pr)`: what it is for, whatever is around it.
        let word = word
            .trim_start_matches(['-', '('])
            .trim_end_matches(')')
            .to_ascii_lowercase();
        matches!(
            word.as_str(),
            "is:issue" | "is:pr" | "is:pull-request" | "type:issue" | "type:pr"
        )
    })
}

/// How many hits a search on demand reads: one page.
const LOOKUP_PER_PAGE: &str = "20";

/// A search on demand (`Lookup::Search`, the palette's "Search GitHub for …"): `said` in GitHub's
/// search syntax, one page, in GitHub's order (best match). A text naming neither issues nor pull
/// requests searches both in one request, ranked together: GitHub asks every issue search to say
/// which, and its advanced search (`advanced_search=true`) takes `(is:issue OR is:pr)`. Nothing is
/// asked for a blank text.
pub(crate) async fn lookup(connector: &GitHubConnector, said: &str) -> Result<Vec<Item>> {
    let said = said.trim();
    if said.is_empty() {
        return Ok(Vec::new());
    }
    let query = if says_which(said) {
        said.to_owned()
    } else {
        format!("(is:issue OR is:pr) {said}")
    };
    let found: Found = connector
        .read
        .send(
            Request::get("/search/issues")
                .query("q", query)
                .query("advanced_search", "true")
                .query("per_page", LOOKUP_PER_PAGE),
        )
        .await?
        .json()?;
    let mut items: Vec<Item> = Vec::with_capacity(found.items.len());
    for hit in found.items {
        let Some(path) = hit.repository_url.split("/repos/").nth(1).map(str::to_owned) else {
            continue;
        };
        let item = item(connector, &path, hit);
        if !items.iter().any(|kept| kept.key == item.key) {
            items.push(item);
        }
    }
    Ok(items)
}

pub(crate) async fn poll(
    connector: &GitHubConnector,
    feed: &FeedConfig,
    state: &FeedState,
    report: &dyn PollReport,
) -> Result<Poll> {
    let said = feed
        .options
        .get(QUERY)
        .and_then(serde_json::Value::as_str)
        .filter(|said| !said.trim().is_empty())
        .ok_or_else(|| Error::Other(format!("feed {:?} has no search query", feed.id)))?;
    let first = connector
        .read
        .send(
            Request::get("/search/issues")
                .query("q", query(said))
                .query("sort", "updated")
                .query("order", "desc")
                .query("per_page", PER_PAGE)
                .etag(state.etag.clone()),
        )
        .await?;
    if first.not_modified() {
        return Ok(Poll {
            entries: Vec::new(),
            unchanged: true,
            complete: true,
            state: FeedState {
                etag: first.etag().map(str::to_owned).or_else(|| state.etag.clone()),
                ..state.clone()
            },
            next_poll_after: Some(EVERY),
            quota: None,
        });
    }
    let etag = first.etag().map(str::to_owned);
    // Who the user is says why each hit is here; without an account, it is followed.
    let me = connector.me().await.ok().map(|me| me.login.clone());

    let found: Found = first.json()?;
    let per_page: u64 = PER_PAGE.parse().unwrap_or(100);
    let pages = u32::try_from(found.total_count.div_ceil(per_page))
        .unwrap_or(u32::MAX)
        .clamp(1, MAX_PAGES);
    report.progress(1, pages);
    // Only part of what matches: what is stored and not listed stays, read in full next time.
    let mut incomplete = found.incomplete_results;
    let mut entries = entries(connector, me.as_deref(), found.items);
    let mut response = first;
    let mut read = 1;
    let mut reported = 0;
    let mut complete = true;
    while let Some(next) = response.next_page() {
        if read == MAX_PAGES {
            tracing::warn!(
                connection = connector.connection,
                feed = feed.id,
                "more than {MAX_PAGES} pages of search results; the oldest are left out"
            );
            break;
        }
        if spent(&response) {
            // The search's quota is spent: what was read stays, the rest is read next time.
            complete = false;
            break;
        }
        // Each page shows as it is read.
        report.entries(entries[reported..].to_vec(), false).await;
        reported = entries.len();
        response = connector.read.send(Request::get(next)).await?;
        let found: Found = response.json()?;
        incomplete |= found.incomplete_results;
        entries.extend(self::entries(connector, me.as_deref(), found.items));
        read += 1;
        report.progress(read, pages.max(read));
    }
    let complete = complete && !incomplete;
    Ok(Poll {
        entries,
        unchanged: false,
        complete,
        state: FeedState {
            etag: if complete { etag } else { None },
            ..state.clone()
        },
        next_poll_after: Some(EVERY),
        // The search's quota is its own, not the connection's: it is not reported as the
        // connection's.
        quota: None,
    })
}

/// Whether `response` says the search's quota is spent until it resets.
fn spent(response: &Response) -> bool {
    response.quota().is_some_and(|quota| quota.remaining == 0)
}

fn entries(connector: &GitHubConnector, me: Option<&str>, hits: Vec<Hit>) -> Vec<FeedEntry> {
    hits.into_iter()
        .filter_map(|hit| {
            let path = hit.repository_url.split("/repos/").nth(1)?.to_owned();
            let mine = |user: &api::User| me.is_some_and(|me| me.eq_ignore_ascii_case(&user.login));
            let reason = if hit.assignees.iter().any(mine) {
                Reason::Assigned
            } else if hit.user.as_ref().is_some_and(mine) {
                Reason::Author
            } else {
                // Listed by a search the user set up to follow.
                Reason::Watching
            };
            Some(FeedEntry {
                item: item(connector, &path, hit),
                thread: None,
                reason: Some(reason),
                unread: false,
                position: None,
                board_status: None,
                board_color: None,
                keep_stored_item: false,
            })
        })
        .collect()
}

fn item(connector: &GitHubConnector, path: &str, hit: Hit) -> Item {
    let (item_type, key) = match hit.pull_request {
        Some(_) => (
            ItemType::PullRequest,
            ItemKey::change(KIND, &connector.host, path, hit.number),
        ),
        None => (ItemType::Issue, ItemKey::issue(KIND, &connector.host, path, hit.number)),
    };
    let merged = hit.pull_request.as_ref().is_some_and(|pull| pull.merged_at.is_some());
    let state = if merged {
        ItemState::Merged
    } else if hit.state == "closed" {
        notifications::closed(item_type, hit.state_reason.as_deref())
    } else if hit.draft.unwrap_or(false) {
        ItemState::Draft
    } else {
        ItemState::Open
    };
    Item {
        key,
        connection: connector.connection.clone(),
        item_type,
        title: hit.title,
        state,
        url: hit.html_url,
        author: hit.user.as_ref().map(|user| user.login.clone()),
        author_is_bot: hit.user.as_ref().is_some_and(api::User::is_bot),
        author_avatar: hit.user.as_ref().and_then(|user| user.avatar_url.clone()),
        created_at: hit.created_at.as_deref().and_then(Timestamp::parse),
        updated_at: Timestamp::parse(&hit.updated_at).unwrap_or(Timestamp(0)),
        labels: hit
            .labels
            .into_iter()
            .map(|label| Label {
                name: label.name,
                color: label.color,
            })
            .collect(),
        stack: None,
        ext: None,
    }
}
