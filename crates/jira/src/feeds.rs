//! The feeds: the tickets a JQL query or a saved filter returns, in its order.

use gargouille_model::{FeedEntry, Item, ItemKey, ItemState, ItemType, Label, Quota, Reason, Timestamp};
use gargouille_source::http::Request;
use gargouille_source::{Error, FeedConfig, FeedState, Poll, PollReport, Result};

use crate::{Api, JiraConnector, KIND, api, time};

/// A JQL query: `query = "project = OCPBUGS AND component = Console"`.
pub(crate) const JQL: &str = "jql";
/// A saved filter: `filter = 12345`.
pub(crate) const FILTER: &str = "filter";
/// A board: `board = 42`, its cards in the board's order, with their column.
pub(crate) const BOARD: &str = "board";

/// The fields a feed reads of each ticket.
const FIELDS: &str = "summary,status,issuetype,assignee,reporter,created,updated,labels";
const PER_PAGE: u64 = 100;
/// At most 1 000 tickets.
const MAX_PAGES: usize = 10;

pub(crate) async fn poll(
    connector: &JiraConnector,
    feed: &FeedConfig,
    state: &FeedState,
    report: &dyn PollReport,
) -> Result<Poll> {
    if feed.kind == crate::notifications::FEED {
        return crate::notifications::poll(connector, state, report).await;
    }
    let me = connector.me().await?;
    let board = feed.kind == BOARD;
    let entry = |position: usize, issue: api::Issue| entry(connector, me.as_deref(), board, position, issue);
    let (entries, quota) = if board {
        board_cards(
            connector,
            &option(feed, "board")
                .filter(|id| is_id(id))
                .ok_or_else(|| Error::Other(format!("feed {:?} needs a `board` id", feed.id)))?,
            report,
            entry,
        )
        .await?
    } else {
        search(connector, &query(feed)?, report, entry).await?
    };
    Ok(Poll {
        entries,
        unchanged: false,
        complete: true,
        state: state.clone(),
        next_poll_after: None,
        quota,
    })
}

/// The entry of `issue`, the feed's `position`th: on a board, with its column.
fn entry(connector: &JiraConnector, me: Option<&str>, board: bool, position: usize, issue: api::Issue) -> FeedEntry {
    let mine = me.is_some() && issue.fields.assignee.as_ref().and_then(api::User::id) == me;
    let status = issue.fields.status.as_ref();
    let (column, color) = if board {
        (
            status.map(|status| status.name.clone()),
            status
                .and_then(|status| status.status_category.as_ref())
                .and_then(|category| category.color_name.clone()),
        )
    } else {
        (None, None)
    };
    FeedEntry {
        item: item(connector, issue),
        thread: None,
        // Assigned to you, or listed by a feed you set up to follow.
        reason: Some(if mine { Reason::Assigned } else { Reason::Watching }),
        unread: false,
        position: u32::try_from(position).ok(),
        board_status: column,
        board_color: color,
        keep_stored_item: false,
    }
}

/// The entries of the tickets `page` holds, reported when another page follows: they show sooner,
/// and a page failing later keeps them.
async fn add_page(
    entries: &mut Vec<FeedEntry>,
    page: Vec<api::Issue>,
    more: bool,
    report: &dyn PollReport,
    entry: &impl Fn(usize, api::Issue) -> FeedEntry,
) {
    let from = entries.len();
    entries.extend(
        page.into_iter()
            .enumerate()
            .map(|(index, issue)| entry(from + index, issue)),
    );
    if more {
        report.entries(entries[from..].to_vec(), false).await;
    }
}

/// A feed option, a string or a number, as text.
fn option(feed: &FeedConfig, name: &str) -> Option<String> {
    feed.options.get(name).and_then(|value| match value {
        serde_json::Value::String(text) => Some(text.clone()),
        serde_json::Value::Number(number) => Some(number.to_string()),
        _ => None,
    })
}

fn is_id(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|c| c.is_ascii_digit())
}

/// The feed's JQL.
fn query(feed: &FeedConfig) -> Result<String> {
    match feed.kind.as_str() {
        JQL => option(feed, "query").ok_or_else(|| Error::Other(format!("feed {:?} needs a `query`", feed.id))),
        FILTER => option(feed, "filter")
            .filter(|id| is_id(id))
            .map(|id| format!("filter = {id}"))
            .ok_or_else(|| Error::Other(format!("feed {:?} needs a `filter` id", feed.id))),
        other => Err(Error::Other(format!("Jira has no {other:?} feed"))),
    }
}

/// The entries of every page of a search, at most [`MAX_PAGES`]: Cloud pages with a token, Server
/// with an offset.
async fn search(
    connector: &JiraConnector,
    jql: &str,
    report: &dyn PollReport,
    entry: impl Fn(usize, api::Issue) -> FeedEntry,
) -> Result<(Vec<FeedEntry>, Option<Quota>)> {
    let mut issues = Vec::new();
    let mut quota = None;
    let mut token: Option<String> = None;
    for _ in 0..MAX_PAGES {
        let request = search_page(connector, jql, PER_PAGE, token.as_deref(), issues.len());
        let response = connector.read.send(request).await?;
        quota = response.quota().or(quota);
        let page: api::Search = response.json()?;
        let read = page.issues.len();
        let more = match connector.api {
            Api::Cloud => {
                token = page.next_page_token;
                token.is_some()
            }
            Api::Server => page.total.is_some_and(|total| page.start_at + (read as u64) < total) && read > 0,
        };
        add_page(&mut issues, page.issues, more, report, &entry).await;
        if !more {
            return Ok((issues, quota));
        }
    }
    tracing::warn!(
        connection = connector.connection,
        "more than {MAX_PAGES} pages of tickets; the rest are left out"
    );
    Ok((issues, quota))
}

/// The request for a page of `jql`'s tickets, `per_page` at most: Cloud's after page `token`
/// (the first without), Server's from ticket `start`.
fn search_page(connector: &JiraConnector, jql: &str, per_page: u64, token: Option<&str>, start: usize) -> Request {
    match connector.api {
        Api::Cloud => {
            let request = Request::get("/search/jql")
                .query("jql", jql)
                .query("fields", FIELDS)
                .query("maxResults", per_page.to_string());
            match token {
                Some(token) => request.query("nextPageToken", token),
                None => request,
            }
        }
        Api::Server => Request::get("/search")
            .query("jql", jql)
            .query("fields", FIELDS)
            .query("maxResults", per_page.to_string())
            .query("startAt", start.to_string()),
    }
}

/// How many tickets a search on demand reads: one page.
const FOUND_PER_PAGE: u64 = 20;

/// A search on demand (`Lookup::Search`, the palette's "Search Jira for …"), one page: JQL as
/// written when `said` is JQL (it holds an operator, `=`, `~`, `<`, `>`, or an `ORDER BY`; a text
/// pasted with one, `a -> b`, is then sent as JQL and Jira says what is wrong with it), else its
/// words in the tickets' text (`text ~ "…"`), the latest updated first. Nothing is asked for a
/// blank text.
pub(crate) async fn found(connector: &JiraConnector, said: &str) -> Result<Vec<Item>> {
    let said = said.trim();
    if said.is_empty() {
        return Ok(Vec::new());
    }
    let jql = if is_jql(said) {
        said.to_owned()
    } else {
        format!("text ~ \"{}\" ORDER BY updated DESC", text_query(said))
    };
    let page: api::Search = connector
        .read
        .send(search_page(connector, &jql, FOUND_PER_PAGE, None, 0))
        .await?
        .json()?;
    Ok(page.issues.into_iter().map(|issue| item(connector, issue)).collect())
}

/// Whether `said` is JQL rather than words: it holds one of JQL's operators or an `ORDER BY`.
fn is_jql(said: &str) -> bool {
    said.contains(['=', '~', '<', '>']) || said.to_ascii_lowercase().contains("order by")
}

/// `said` inside a JQL string searched by `text ~`: each of Lucene's special characters, a
/// backslash and a quote escaped for Lucene (`\[`, `\\`, `\"`), then each backslash and quote of
/// that escaped for JQL (`\\[`, `\\\\`, `\\\"`): the string always ends where it should, and
/// Lucene reads no phrase or operator the user did not type.
fn text_query(said: &str) -> String {
    let mut escaped = String::with_capacity(said.len());
    for c in said.chars() {
        match c {
            '+' | '-' | '&' | '|' | '!' | '(' | ')' | '{' | '}' | '[' | ']' | '^' | '~' | '*' | '?' | ':' | '/' => {
                escaped.push_str(r"\\");
                escaped.push(c);
            }
            '\\' => escaped.push_str(r"\\\\"),
            '"' => escaped.push_str(r#"\\\""#),
            c => escaped.push(c),
        }
    }
    escaped
}

/// The entries of every card of board `id`, in the board's order, at most [`MAX_PAGES`] pages.
/// The agile API lives next to the REST one, on the same site.
async fn board_cards(
    connector: &JiraConnector,
    id: &str,
    report: &dyn PollReport,
    entry: impl Fn(usize, api::Issue) -> FeedEntry,
) -> Result<(Vec<FeedEntry>, Option<Quota>)> {
    let url = format!("https://{}/rest/agile/1.0/board/{id}/issue", connector.site);
    let mut issues = Vec::new();
    let mut quota = None;
    for _ in 0..MAX_PAGES {
        let request = Request::get(url.clone())
            .query("fields", FIELDS)
            .query("maxResults", PER_PAGE.to_string())
            .query("startAt", issues.len().to_string());
        let response = connector.read.send(request).await?;
        quota = response.quota().or(quota);
        let page: api::Search = response.json()?;
        let read = page.issues.len();
        let last = read == 0 || page.total.is_none_or(|total| page.start_at + (read as u64) >= total);
        add_page(&mut issues, page.issues, !last, report, &entry).await;
        if last {
            return Ok((issues, quota));
        }
    }
    tracing::warn!(
        connection = connector.connection,
        "more than {MAX_PAGES} pages of cards; the rest are left out"
    );
    Ok((issues, quota))
}

/// Ticket `key` (`OCPBUGS-7`), read with the fields a feed reads; `None` when it is not there.
pub(crate) async fn ticket(connector: &JiraConnector, key: &str) -> Result<Option<Item>> {
    Ok(issue(connector, key).await?.map(|issue| item(connector, issue)))
}

/// Ticket `key` as Jira gives it, with the fields a feed reads; `None` when it is not there.
pub(crate) async fn issue(connector: &JiraConnector, key: &str) -> Result<Option<api::Issue>> {
    let request = Request::get(format!("/issue/{key}")).query("fields", FIELDS);
    match connector.read.send(request).await {
        Ok(response) => Ok(Some(response.json()?)),
        Err(Error::NotFound) => Ok(None),
        Err(error) => Err(error),
    }
}

pub(crate) fn item(connector: &JiraConnector, issue: api::Issue) -> Item {
    let fields = issue.fields;
    let state = match fields
        .status
        .as_ref()
        .and_then(|status| status.status_category.as_ref())
    {
        Some(category) if category.key == "done" => ItemState::Done,
        Some(_) => ItemState::Open,
        None => ItemState::Unknown,
    };
    Item {
        url: format!("https://{}/browse/{}", connector.site, issue.key),
        key: ItemKey::ticket(KIND, &connector.host, &issue.key),
        connection: connector.connection.clone(),
        item_type: ItemType::Ticket,
        title: fields.summary,
        state,
        author_avatar: fields.reporter.as_ref().and_then(api::User::avatar),
        author: fields.reporter.map(|reporter| reporter.display_name),
        author_is_bot: false,
        created_at: fields.created.as_deref().and_then(time),
        updated_at: fields.updated.as_deref().and_then(time).unwrap_or(Timestamp(0)),
        labels: fields
            .labels
            .into_iter()
            .map(|name| Label { name, color: None })
            .collect(),
        stack: None,
        ext: None,
    }
}
