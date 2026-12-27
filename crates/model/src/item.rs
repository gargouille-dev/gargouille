use serde::{Deserialize, Serialize};

use crate::{ItemKey, Timestamp};

/// An item as a source reports it: an issue, a pull or merge request, a ticket…
///
/// Generic on purpose: the app never matches on a source. What only one kind understands goes in
/// `ext`, which only that kind reads.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Item {
    /// What the item is.
    pub key: ItemKey,
    /// The connection (from `sources.toml`) that last read it: its tokens read and write it.
    pub connection: String,
    /// Its type.
    pub item_type: ItemType,
    /// Its title, as written by its author (untrusted); a stack has none, its source says what it
    /// is instead ("Stack of 3 pull requests").
    pub title: String,
    /// Its state.
    pub state: ItemState,
    /// Where it is on the web.
    pub url: String,
    /// Who opened it.
    pub author: Option<String>,
    /// Whether that author is a bot.
    pub author_is_bot: bool,
    /// That author's picture, where the source keeps it (a URL).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author_avatar: Option<String>,
    /// When it was created.
    pub created_at: Option<Timestamp>,
    /// When the source last changed it: briefs are redone and done items come back after it.
    pub updated_at: Timestamp,
    /// Its labels.
    pub labels: Vec<Label>,
    /// How far it is, for a stack.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stack: Option<StackProgress>,
    /// What only its kind reads.
    pub ext: Option<serde_json::Value>,
}

/// How far a stack of changes is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct StackProgress {
    /// How many changes it holds.
    pub changes: u32,
    /// How many of them are merged.
    pub merged: u32,
}

/// The type of an item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemType {
    /// An issue.
    Issue,
    /// A GitHub pull request.
    PullRequest,
    /// A GitLab merge request.
    MergeRequest,
    /// A ticket (Jira).
    Ticket,
    /// A discussion.
    Discussion,
    /// A security advisory.
    Advisory,
    /// A release.
    Release,
    /// A milestone.
    Milestone,
    /// A commit (and its statuses).
    Commit,
    /// A stack of changes, each made on the one before.
    Stack,
}

/// The state of an item, as far as every kind agrees.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemState {
    /// Open.
    Open,
    /// A change not ready for review yet.
    Draft,
    /// A change merged.
    Merged,
    /// Closed without being done (or a change closed without merging).
    Closed,
    /// A ticket or issue completed.
    Done,
    /// The source did not say.
    Unknown,
}

/// Whether an item needs the user, as the rules, the brief or the user decided.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Care {
    /// Needs the user now.
    NeedsMe,
    /// Worth a look, not now.
    Later,
    /// Not for the user.
    Dismissed,
}

/// A label on an item.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Label {
    /// Its name.
    pub name: String,
    /// Its colour as the source gives it (`d73a4a`), when it has one.
    pub color: Option<String>,
}

impl ItemType {
    /// The name the store uses.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Issue => "issue",
            Self::PullRequest => "pull_request",
            Self::MergeRequest => "merge_request",
            Self::Ticket => "ticket",
            Self::Discussion => "discussion",
            Self::Advisory => "advisory",
            Self::Release => "release",
            Self::Milestone => "milestone",
            Self::Commit => "commit",
            Self::Stack => "stack",
        }
    }
}

impl ItemState {
    /// Whether an item in this state may still be open: open, a draft, or not known yet (listed
    /// before its own read, or a state its source does not say). The one test the rules, the
    /// briefs, the background reads, the views and the actions offered share (#798).
    #[must_use]
    pub fn may_be_open(self) -> bool {
        matches!(self, Self::Open | Self::Draft | Self::Unknown)
    }

    /// The name the store uses.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Draft => "draft",
            Self::Merged => "merged",
            Self::Closed => "closed",
            Self::Done => "done",
            Self::Unknown => "unknown",
        }
    }
}

impl Care {
    /// The name the store uses.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NeedsMe => "needs_me",
            Self::Later => "later",
            Self::Dismissed => "dismissed",
        }
    }
}

macro_rules! from_str_via_serde {
    ($($type:ty),*) => {$(
        impl std::str::FromStr for $type {
            type Err = serde_json::Error;

            fn from_str(text: &str) -> Result<Self, Self::Err> {
                serde_json::from_value(serde_json::Value::String(text.to_owned()))
            }
        }
    )*};
}
from_str_via_serde!(ItemType, ItemState, Care);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_item_stored_before_avatars_still_reads_without_one() {
        let item: Item = serde_json::from_str(
            r#"{"key":"github:github.com/a/b#1","connection":"c","item_type":"issue","title":"t","state":"open",
                "url":"https://github.com/a/b/issues/1","author":"octocat","author_is_bot":false,
                "created_at":null,"updated_at":1,"labels":[],"ext":null}"#,
        )
        .unwrap();
        assert_eq!(item.author_avatar, None);
    }

    #[test]
    fn names_match_serde_and_parse_back() {
        for item_type in [
            ItemType::Issue,
            ItemType::PullRequest,
            ItemType::MergeRequest,
            ItemType::Commit,
            ItemType::Stack,
        ] {
            assert_eq!(serde_json::to_value(item_type).unwrap(), item_type.as_str());
            assert_eq!(item_type.as_str().parse::<ItemType>().unwrap(), item_type);
        }
        for state in [ItemState::Open, ItemState::Draft, ItemState::Merged, ItemState::Unknown] {
            assert_eq!(state.as_str().parse::<ItemState>().unwrap(), state);
        }
        for care in [Care::NeedsMe, Care::Later, Care::Dismissed] {
            assert_eq!(care.as_str().parse::<Care>().unwrap(), care);
        }
        assert!("nope".parse::<Care>().is_err());
    }

    #[test]
    fn what_may_still_be_open() {
        let open: Vec<ItemState> = [
            ItemState::Open,
            ItemState::Draft,
            ItemState::Merged,
            ItemState::Closed,
            ItemState::Done,
            ItemState::Unknown,
        ]
        .into_iter()
        .filter(|state| state.may_be_open())
        .collect();
        assert_eq!(open, [ItemState::Open, ItemState::Draft, ItemState::Unknown]);
    }
}
