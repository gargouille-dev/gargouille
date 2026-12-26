//! The board feed: a GitHub Project's items, in the board's order, with their status column.

use gargouille_model::{FeedEntry, Item, ItemKey, ItemState, ItemType, Label, Quota, Reason, Timestamp};
use gargouille_source::http::{Method, Request};
use gargouille_source::{Error, FeedConfig, FeedState, Poll, PollReport, Result};
use serde::Deserialize;

use crate::{GitHubConnector, KIND, notifications};

/// A Project (v2): `owner = "acme"`, `number = 7`, optionally `status_field = "Status"`.
pub(crate) const FEED: &str = "project";

/// The field whose value is a card's column, unless the feed names another.
const STATUS_FIELD: &str = "Status";
/// At most 1 000 cards.
const MAX_PAGES: usize = 10;

const QUERY: &str = "query($owner: String!, $number: Int!, $status: String!, $after: String) {
  viewer { login }
  repositoryOwner(login: $owner) {
    ... on ProjectV2Owner {
      projectV2(number: $number) {
        items(first: 100, after: $after) {
          pageInfo { hasNextPage endCursor }
          nodes {
            fieldValueByName(name: $status) {
              ... on ProjectV2ItemFieldSingleSelectValue { name color }
            }
            content {
              __typename
              ... on Issue { number title state stateReason url createdAt updatedAt author { login avatarUrl __typename }
                repository { nameWithOwner } labels(first: 20) { nodes { name color } }
                assignees(first: 10) { nodes { login } } }
              ... on PullRequest { number title state isDraft url createdAt updatedAt author { login avatarUrl __typename }
                repository { nameWithOwner } labels(first: 20) { nodes { name color } }
                assignees(first: 10) { nodes { login } } }
            }
          }
        }
      }
    }
  }
}";

#[derive(Debug, Deserialize)]
struct Answer {
    data: Option<Data>,
    #[serde(default)]
    errors: Vec<GraphQlError>,
}

#[derive(Debug, Deserialize)]
struct GraphQlError {
    message: String,
    #[serde(rename = "type")]
    kind: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Data {
    viewer: Viewer,
    repository_owner: Option<Owner>,
}

#[derive(Debug, Deserialize)]
struct Viewer {
    login: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Owner {
    project_v2: Option<Project>,
}

#[derive(Debug, Deserialize)]
struct Project {
    items: Items,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Items {
    page_info: PageInfo,
    nodes: Vec<Card>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PageInfo {
    has_next_page: bool,
    end_cursor: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Card {
    field_value_by_name: Option<Column>,
    content: Option<Content>,
}

#[derive(Debug, Deserialize)]
struct Column {
    name: Option<String>,
    color: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Content {
    #[serde(rename = "__typename")]
    typename: String,
    number: Option<u64>,
    title: Option<String>,
    state: Option<String>,
    /// Why an issue was closed.
    state_reason: Option<String>,
    #[serde(default)]
    is_draft: bool,
    url: Option<String>,
    created_at: Option<String>,
    updated_at: Option<String>,
    author: Option<Author>,
    repository: Option<Repository>,
    labels: Option<Nodes<GraphLabel>>,
    assignees: Option<Nodes<Login>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Author {
    login: String,
    #[serde(default)]
    avatar_url: Option<String>,
    #[serde(rename = "__typename")]
    typename: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Repository {
    name_with_owner: String,
}

#[derive(Debug, Deserialize)]
struct Nodes<T> {
    nodes: Vec<T>,
}

#[derive(Debug, Deserialize)]
struct GraphLabel {
    name: String,
    color: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Login {
    login: String,
}

pub(crate) async fn poll(
    connector: &GitHubConnector,
    feed: &FeedConfig,
    state: &FeedState,
    report: &dyn PollReport,
) -> Result<Poll> {
    let owner = feed
        .options
        .get("owner")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| Error::Other(format!("feed {:?} needs the project's `owner`", feed.id)))?;
    let number = feed
        .options
        .get("number")
        .and_then(serde_json::Value::as_u64)
        .ok_or_else(|| Error::Other(format!("feed {:?} needs the project's `number`", feed.id)))?;
    let status = feed
        .options
        .get("status_field")
        .and_then(serde_json::Value::as_str)
        .unwrap_or(STATUS_FIELD);

    let mut entries = Vec::new();
    let mut quota: Option<Quota> = None;
    let mut after: Option<String> = None;
    for page in 0..MAX_PAGES {
        let request = Request::new(Method::Post, connector.graphql()).json(serde_json::json!({
            "query": QUERY,
            "variables": { "owner": owner, "number": number, "status": status, "after": after },
        }));
        let response = connector.read.send(request).await?;
        quota = response.quota().or(quota);
        let answer: Answer = response.json()?;
        if let Some(error) = answer.errors.first() {
            return Err(match error.kind.as_deref() {
                Some("NOT_FOUND") => Error::NotFound,
                _ => Error::Other(format!("GitHub: {}", error.message)),
            });
        }
        let data = answer
            .data
            .ok_or_else(|| Error::Other("GitHub answered without data".to_owned()))?;
        let items = data
            .repository_owner
            .and_then(|owner| owner.project_v2)
            .ok_or(Error::NotFound)?
            .items;
        let from = entries.len();
        for card in items.nodes {
            let position = u32::try_from(entries.len()).ok();
            entries.extend(entry(connector, &data.viewer.login, card, position));
        }
        if !items.page_info.has_next_page {
            break;
        }
        // This page's cards show while the next is read, and stay if it fails.
        report.entries(entries[from..].to_vec(), false).await;
        if page + 1 == MAX_PAGES {
            tracing::warn!(
                connection = connector.connection,
                "more than {MAX_PAGES} pages of cards; the rest are left out"
            );
        }
        after = items.page_info.end_cursor;
    }
    Ok(Poll {
        entries,
        unchanged: false,
        complete: true,
        state: state.clone(),
        next_poll_after: None,
        quota,
    })
}

/// A card's entry; `None` for a draft card (it has no issue or pull request behind it yet).
fn entry(connector: &GitHubConnector, me: &str, card: Card, position: Option<u32>) -> Option<FeedEntry> {
    let content = card.content?;
    let (number, path) = (content.number?, content.repository?.name_with_owner);
    let (item_type, key) = match content.typename.as_str() {
        "PullRequest" => (
            ItemType::PullRequest,
            ItemKey::change(KIND, &connector.host, &path, number),
        ),
        "Issue" => (ItemType::Issue, ItemKey::issue(KIND, &connector.host, &path, number)),
        _ => return None,
    };
    let state = match content.state.as_deref() {
        Some("MERGED") => ItemState::Merged,
        Some("CLOSED") => notifications::closed(item_type, content.state_reason.as_deref()),
        Some("OPEN") if content.is_draft => ItemState::Draft,
        Some("OPEN") => ItemState::Open,
        _ => ItemState::Unknown,
    };
    let mine = content
        .assignees
        .as_ref()
        .is_some_and(|assignees| assignees.nodes.iter().any(|assignee| assignee.login == me));
    let column = card.field_value_by_name;
    Some(FeedEntry {
        item: Item {
            key,
            connection: connector.connection.clone(),
            item_type,
            title: content.title.unwrap_or_default(),
            state,
            url: content.url.unwrap_or_default(),
            author_is_bot: content.author.as_ref().is_some_and(|author| author.typename == "Bot"),
            author_avatar: content.author.as_ref().and_then(|author| author.avatar_url.clone()),
            author: content.author.map(|author| author.login),
            created_at: content.created_at.as_deref().and_then(Timestamp::parse),
            updated_at: content
                .updated_at
                .as_deref()
                .and_then(Timestamp::parse)
                .unwrap_or(Timestamp(0)),
            labels: content
                .labels
                .map_or_default(|labels| labels.nodes)
                .into_iter()
                .map(|label| Label {
                    name: label.name,
                    color: label.color,
                })
                .collect(),
            stack: None,
            ext: None,
        },
        thread: None,
        // Assigned to you, or on a board you set up to follow.
        reason: Some(if mine { Reason::Assigned } else { Reason::Watching }),
        unread: false,
        position,
        board_status: column.as_ref().and_then(|column| column.name.clone()),
        board_color: column
            .and_then(|column| column.color)
            .map(|color| color.to_ascii_lowercase()),
        keep_stored_item: false,
    })
}
